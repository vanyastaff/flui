//! The fragment programs an application registers with a context, whose
//! pipelines its warm-up builds ahead of the frames and the device keeps
//! through a memory trim (ADR-0456 §1, ADR-0513 §5).

use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::{BlendMode, FragmentProgram};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};

use crate::{
    device::{
        built_once::BuiltOnce, pipeline_device::PipelineDevice, pipeline_table::PipelineLayout,
        shader::Shader,
    },
    error::{Error, Result},
    pipelines::fragment_program::{
        FillOutput, ProgramGeometry, ProgramModule, ProgramPipelineKey, ProgramUse,
        create_program_pipeline, program_shader,
    },
    shaders::keys::ShaderGeometryKind,
};

/// A fragment program and the draws of it a context builds pipelines for
/// ahead of the frames: the blend modes it is drawn under, whether it
/// fills a rectangle, a path, the stroke of one, a vertex mesh, or any combination,
/// and which uses (`Paint`, `Filter`, `Mask`) it serves (ADR-0456 §1,
/// ADR-0467 §3, ADR-0481 §4).
///
/// The context builds one pipeline for each blend mode a draw of the program uses, but for the
/// modes that share one: a draw under an advanced mode, which reads what is under it, is a layer of its
/// own drawn under `SrcOver`, and every mode whose coverage does not fold into the alpha
/// is drawn with the two kept apart. A rectangle and a mask under `SrcOver` have a second one, for
/// where nothing but a scissor cuts them (ADR-0510 §6).
#[derive(Clone, Debug)]
pub struct ProgramDraws {
    program: FragmentProgram,
    blend_modes: SmallVec<[BlendMode; 2]>,
    quad: bool,
    mesh: bool,
    stroked_mesh: bool,
    vertex_mesh: bool,
    paint: bool,
    filter: bool,
    mask: bool,
}

impl ProgramDraws {
    /// `program` drawn as a paint under `SrcOver` over a rectangle, the draw of a
    /// `Shader::fragment` paint.
    #[must_use]
    pub fn new(program: FragmentProgram) -> Self {
        Self {
            program,
            blend_modes: smallvec![BlendMode::SrcOver],
            quad: true,
            mesh: false,
            stroked_mesh: false,
            vertex_mesh: false,
            paint: true,
            filter: false,
            mask: false,
        }
    }

    /// The blend modes the program is drawn under, in place of `SrcOver`.
    #[must_use]
    pub fn blend_modes(mut self, modes: impl IntoIterator<Item = BlendMode>) -> Self {
        self.blend_modes.clear();
        for mode in modes {
            if !self.blend_modes.contains(&mode) {
                self.blend_modes.push(mode);
            }
        }
        self
    }

    /// Whether the program fills a rectangle (a `draw_rect`, a rounded rect
    /// or a path's bounds); `true` unless set.
    #[must_use]
    pub fn quad(mut self, quad: bool) -> Self {
        self.quad = quad;
        self
    }

    /// Whether the program fills a path, drawn as tiles or, where they refuse it, as triangles;
    /// `false` unless set.
    #[must_use]
    pub fn mesh(mut self, mesh: bool) -> Self {
        self.mesh = mesh;
        self
    }

    /// Whether the program strokes a path, drawn as tiles or, where they refuse it, as triangles
    /// with single-coverage depth testing (ADR-0481 §4); `false` unless set.
    #[must_use]
    pub fn stroked_mesh(mut self, stroked: bool) -> Self {
        self.stroked_mesh = stroked;
        self
    }

    /// Whether the program fills a vertex mesh (`Canvas::draw_vertices`), which is drawn from a
    /// module of its own; `false` unless set.
    #[must_use]
    pub fn vertex_mesh(mut self, vertex_mesh: bool) -> Self {
        self.vertex_mesh = vertex_mesh;
        self
    }

    /// Whether the program is drawn as a paint fill (`Shader::Fragment`);
    /// `true` unless set.
    #[must_use]
    pub fn paint(mut self, paint: bool) -> Self {
        self.paint = paint;
        self
    }

    /// Whether the program is drawn as an image filter (`ImageFilter::Program`);
    /// `false` unless set.
    #[must_use]
    pub fn filter(mut self, filter: bool) -> Self {
        self.filter = filter;
        self
    }

    /// Whether the program is drawn as a shader mask (`ShaderMask` with
    /// `Shader::Fragment`); `false` unless set.
    #[must_use]
    pub fn mask(mut self, mask: bool) -> Self {
        self.mask = mask;
        self
    }

    /// The program uses to precompile, replacing the default (`[ProgramUse::Paint]`).
    #[must_use]
    pub fn uses(mut self, uses: impl IntoIterator<Item = ProgramUse>) -> Self {
        self.paint = false;
        self.filter = false;
        self.mask = false;
        for program_use in uses {
            match program_use {
                ProgramUse::Paint => self.paint = true,
                ProgramUse::Filter => self.filter = true,
                ProgramUse::Mask => self.mask = true,
            }
        }
        self
    }
    /// The program whose draws these are.
    #[must_use]
    pub fn program(&self) -> &FragmentProgram {
        &self.program
    }

    /// Every pipeline the draws ask for: what a frame leaves of each blend mode, under each
    /// geometry and use, without repeats.
    pub(crate) fn pipelines(&self) -> SmallVec<[(FillOutput, ProgramGeometry, ProgramUse); 4]> {
        let geometries = [
            (self.quad, ProgramGeometry::Quad),
            (self.mesh || self.stroked_mesh, ProgramGeometry::Tiles),
            (self.mesh, ProgramGeometry::Mesh),
            (self.stroked_mesh, ProgramGeometry::StrokedMesh),
            (self.vertex_mesh, ProgramGeometry::VertexMesh),
        ];
        let mut keys = SmallVec::new();
        let mut add = |outputs: SmallVec<[FillOutput; 2]>, geometry, program_use| {
            for output in outputs {
                let key = (output, geometry, program_use);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        };
        // As `FramePainter::mix_apart` records them.
        let modes = self.blend_modes.iter().map(|mode| match mode {
            mode if mode.is_advanced() => BlendMode::SrcOver,
            mode => *mode,
        });
        if self.paint {
            for mode in modes.clone() {
                for (wanted, geometry) in geometries {
                    if wanted {
                        add(
                            FillOutput::all_of(mode, geometry.kind()),
                            geometry,
                            ProgramUse::Paint,
                        );
                    }
                }
            }
        }
        if self.filter {
            let replaced = smallvec![FillOutput::Folded(BlendMode::Src)];
            add(replaced, ProgramGeometry::Quad, ProgramUse::Filter);
        }
        if self.mask {
            for mode in modes {
                // The layer a mask lies in cuts it, so it covers whole pixels.
                let mut outputs: SmallVec<_> =
                    FillOutput::unclipped(mode, ShaderGeometryKind::Quad)
                        .into_iter()
                        .collect();
                outputs.push(FillOutput::of_whole_pixels(mode));
                add(outputs, ProgramGeometry::Quad, ProgramUse::Mask);
            }
        }
        keys
    }
}

/// The most programs a context keeps registered. A registered program's
/// pipelines stay through every memory trim across its declared geometries
/// (quad, path, stroked path, vertex mesh) and uses (`Paint`, `Filter`, `Mask`)
/// in each format a context draws to, so the list is bounded where the cache
/// of unregistered programs is bounded by its eviction (ADR-0456 §1,
/// ADR-0467 §3, ADR-0481 §4).
pub const MAX_REGISTERED_PROGRAMS: usize = 32;

/// The programs a context registered, and what one device has built of them (ADR-0513 §5).
///
/// The context, the sets of its painter and the threads of its warm-up hold one table, so a
/// registration reaches all of them at once. A pipeline is found by the format of its target and
/// its [`ProgramPipelineKey`], and is there only while the list asks for it: it outlives a memory
/// trim and the painter, and goes with the registration or the device.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProgramTable(Arc<SharedPrograms>);

#[derive(Debug, Default)]
struct SharedPrograms {
    /// Moves with each change of the list. A set reads it before it uses a pipeline it took
    /// from here, so a warm frame takes no lock.
    version: AtomicU64,
    /// ADR-0323 §2's `handle`: the raster thread and the threads of the warm-up meet here. Held
    /// for a lookup and never while a shader is compiled or a pipeline is built.
    state: CrossThreadMutex<RegisteredPrograms>,
}

#[derive(Debug, Default)]
struct RegisteredPrograms {
    list: Programs,
    /// Every pipeline `list` asks for.
    wanted: Arc<FxHashSet<ProgramPipelineKey>>,
    pipelines: FxHashMap<(wgpu::TextureFormat, ProgramPipelineKey), PipelinePlace>,
    /// By the program's id and the module: one shader serves every pipeline of that module.
    shaders: FxHashMap<(u64, ProgramModule), Shader>,
}

type PipelinePlace = Arc<BuiltOnce<wgpu::RenderPipeline>>;

impl ProgramTable {
    /// Lists `draws` in place of earlier draws of the same program, whose pipelines `draws`
    /// does not ask for go. It builds nothing.
    ///
    /// # Errors
    /// [`Error::RegisteredProgramLimit`] when the list holds
    /// [`MAX_REGISTERED_PROGRAMS`] other programs.
    pub(crate) fn register(&self, draws: ProgramDraws) -> Result<()> {
        let list = self.0.state.lock().list.with(draws)?;
        self.replace(list);
        Ok(())
    }

    /// Takes the program `id` names off the list; its pipelines go.
    pub(crate) fn unregister(&self, id: NonZeroU64) {
        let list = self.0.state.lock().list.without(id);
        self.replace(list);
    }

    fn replace(&self, list: Programs) {
        let wanted = Arc::new(list.pipeline_keys());
        let drawn: FxHashSet<(u64, ProgramModule)> = wanted
            .iter()
            .map(|(id, _, geometry, _)| (*id, geometry.module()))
            .collect();
        let mut state = self.0.state.lock();
        // A place a thread is building for goes too: what it builds has no owner then, and is
        // dropped by that thread.
        let gone = (
            state
                .pipelines
                .extract_if(|(_, key), _| !wanted.contains(key))
                .collect::<Vec<_>>(),
            state
                .shaders
                .extract_if(|shader, _| !drawn.contains(shader))
                .collect::<Vec<_>>(),
        );
        state.list = list;
        state.wanted = wanted;
        self.0.version.fetch_add(1, Ordering::Release);
        drop(state);
        drop(gone);
    }

    /// The same list for another device, with nothing built.
    pub(crate) fn on_a_new_device(&self) -> Self {
        let state = self.0.state.lock();
        Self(Arc::new(SharedPrograms {
            version: AtomicU64::new(0),
            state: CrossThreadMutex::new(RegisteredPrograms {
                list: state.list.clone(),
                wanted: Arc::clone(&state.wanted),
                ..RegisteredPrograms::default()
            }),
        }))
    }

    /// Forgets what is built, for a device that may have refused some of it
    /// without saying which.
    pub(crate) fn forget_built(&self) {
        let mut state = self.0.state.lock();
        let gone = (
            std::mem::take(&mut state.pipelines),
            std::mem::take(&mut state.shaders),
        );
        self.0.version.fetch_add(1, Ordering::Release);
        drop(state);
        drop(gone);
    }

    /// Lets go of what naga read of the programs, as `PipelineSource::forget_parsed` does of the
    /// engine's own shaders.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn forget_parsed(&self) {
        for shader in self.shaders() {
            shader.forget_parsed();
        }
    }

    /// The shader of each listed program something was built of.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn shaders(&self) -> Vec<Shader> {
        self.0.state.lock().shaders.values().cloned().collect()
    }

    /// Every pipeline the listed programs ask for, in the order of their registration.
    pub(crate) fn pipeline_keys(&self) -> Vec<ProgramPipelineKey> {
        let list = self.0.state.lock().list.clone();
        list.keys().collect()
    }

    /// Which list this is: another answer means that the list has changed.
    pub(crate) fn version(&self) -> u64 {
        self.0.version.load(Ordering::Acquire)
    }

    /// The version of the list and the pipelines it asks for.
    pub(super) fn wanted(&self) -> (u64, Arc<FxHashSet<ProgramPipelineKey>>) {
        let state = self.0.state.lock();
        (self.version(), Arc::clone(&state.wanted))
    }

    /// Takes `pipeline`, built for `key` before its program was registered, unless the table
    /// has one or a thread is building it.
    pub(super) fn offer(
        &self,
        format: wgpu::TextureFormat,
        key: ProgramPipelineKey,
        pipeline: wgpu::RenderPipeline,
    ) {
        if let Some((_, place)) = self.places(format, key) {
            place.offer(pipeline);
        }
    }

    /// The pipeline of `key` over an attachment of `format`, built on `gpu` with `layout` the
    /// first time any thread asks for it; `None` where the list does not ask for it.
    pub(super) fn find(
        &self,
        gpu: PipelineDevice<'_>,
        format: wgpu::TextureFormat,
        layout: &PipelineLayout,
        key: ProgramPipelineKey,
    ) -> Option<wgpu::RenderPipeline> {
        let ((program, shader), place) = self.places(format, key)?;
        let request = gpu.request(program.label());
        let (pipeline, found) = place.get_or_build(|| {
            create_program_pipeline(&request, &program, &shader, layout, format, key)
        });
        request.answered(found);
        Some(pipeline)
    }

    /// The program of `key`, its shader and the place of its pipeline over
    /// `format`; `None` where the list does not ask for it.
    fn places(
        &self,
        format: wgpu::TextureFormat,
        key: ProgramPipelineKey,
    ) -> Option<((FragmentProgram, Shader), PipelinePlace)> {
        let mut state = self.0.state.lock();
        if !state.wanted.contains(&key) {
            return None;
        }
        let program = state
            .list
            .0
            .iter()
            .map(ProgramDraws::program)
            .find(|program| program.id().get() == key.0)?
            .clone();
        let shader = state
            .shaders
            .entry((key.0, key.2.module()))
            .or_insert_with(|| program_shader(&program, key.2.module()))
            .clone();
        let pipeline = Arc::clone(state.pipelines.entry((format, key)).or_default());
        drop(state);
        Some(((program, shader), pipeline))
    }

    /// The registered pipelines built over `format`, by key.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn built(
        &self,
        format: wgpu::TextureFormat,
    ) -> FxHashMap<ProgramPipelineKey, wgpu::RenderPipeline> {
        self.0
            .state
            .lock()
            .pipelines
            .iter()
            .filter(|((of, _), _)| *of == format)
            .filter_map(|((_, key), place)| Some((*key, place.get()?)))
            .collect()
    }
}

/// The programs a context registered, each once and at most
/// [`MAX_REGISTERED_PROGRAMS`] of them.
#[derive(Clone, Debug, Default)]
struct Programs(Arc<[ProgramDraws]>);

impl Programs {
    /// The list with `draws` in it, in place of earlier draws of the same
    /// program.
    ///
    /// # Errors
    /// [`Error::RegisteredProgramLimit`] when the list holds
    /// [`MAX_REGISTERED_PROGRAMS`] other programs.
    fn with(&self, draws: ProgramDraws) -> Result<Self> {
        let id = draws.program.id();
        let others = self.0.iter().filter(|held| held.program.id() != id);
        if others.clone().count() >= MAX_REGISTERED_PROGRAMS {
            return Err(Error::RegisteredProgramLimit {
                limit: MAX_REGISTERED_PROGRAMS,
            });
        }
        let list: Arc<[ProgramDraws]> = others.cloned().chain(std::iter::once(draws)).collect();
        Ok(Self(list))
    }

    /// The list without the program `id` names.
    fn without(&self, id: NonZeroU64) -> Self {
        let list: Arc<[ProgramDraws]> = self
            .0
            .iter()
            .filter(|held| held.program.id() != id)
            .cloned()
            .collect();
        Self(list)
    }

    /// Every pipeline the listed draws ask for.
    fn keys(&self) -> impl Iterator<Item = ProgramPipelineKey> {
        self.0.iter().flat_map(|draws| {
            let id = draws.program.id().get();
            draws
                .pipelines()
                .into_iter()
                .map(move |(mode, geometry, program_use)| (id, mode, geometry, program_use))
        })
    }

    fn pipeline_keys(&self) -> FxHashSet<ProgramPipelineKey> {
        self.keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::{MAX_REGISTERED_PROGRAMS, ProgramDraws, Programs};
    use crate::{
        error::Error,
        pipelines::fragment_program::{FillOutput, ProgramGeometry, ProgramUse},
    };

    fn program(label: &str) -> flui_painting::paint::FragmentProgram {
        flui_painting::paint::FragmentProgram::try_new(
            label,
            "fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            0,
        )
        .expect("the program is valid")
    }

    /// The draws ask for one pipeline per output a frame draws their modes with, under each
    /// geometry they name: an advanced mode goes by `SrcOver` into a layer, so it adds none of
    /// its own beside that mode, and the modes whose coverage does not fold share one.
    ///
    /// Red-check: ignore `blend_modes`, swap the geometries or drop the
    /// dedup in `ProgramDraws::pipelines` and the keys differ.
    /// ```diff
    /// src/pipelines/registered.rs
    ///  if self.paint {
    /// -            for mode in modes.clone() {
    /// +            for mode in [BlendMode::SrcOver] {
    /// ```
    /// ```diff
    /// src/pipelines/registered.rs
    /// -            (self.mesh || self.stroked_mesh, ProgramGeometry::Tiles),
    /// -            (self.mesh, ProgramGeometry::Mesh),
    /// +            (self.mesh, ProgramGeometry::Mesh),
    /// +            (self.mesh || self.stroked_mesh, ProgramGeometry::Tiles),
    /// ```
    /// ```diff
    /// src/pipelines/registered.rs
    /// -                if !keys.contains(&key) {
    /// +                if true {
    /// ```
    #[test]
    fn draws_ask_for_one_pipeline_per_output_and_geometry() {
        let draws = ProgramDraws::new(program("draws"))
            .blend_modes([
                BlendMode::Xor,
                BlendMode::Plus,
                BlendMode::Multiply,
                BlendMode::Src,
                BlendMode::SrcOver,
            ])
            .quad(false)
            .mesh(true);
        assert_eq!(
            draws.pipelines().as_slice(),
            [
                FillOutput::Folded(BlendMode::Xor),
                FillOutput::Isolated,
                FillOutput::Folded(BlendMode::SrcOver),
            ]
            .map(|output| {
                [ProgramGeometry::Tiles, ProgramGeometry::Mesh]
                    .map(|geometry| (output, geometry, ProgramUse::Paint))
            })
            .as_flattened(),
        );
        assert_eq!(
            ProgramDraws::new(program("default")).pipelines().as_slice(),
            [
                FillOutput::UnclippedOver,
                FillOutput::Folded(BlendMode::SrcOver)
            ]
            .map(|output| (output, ProgramGeometry::Quad, ProgramUse::Paint)),
        );
        // A layer blends an advanced mode, and what is drawn in it is asked for as under `SrcOver`.
        for (use_of, masks) in [(ProgramUse::Mask, true), (ProgramUse::Paint, false)] {
            let draws = ProgramDraws::new(program("advanced"))
                .blend_modes([BlendMode::Multiply])
                .quad(!masks)
                .mask(masks);
            assert_eq!(
                draws.pipelines().as_slice(),
                [
                    FillOutput::UnclippedOver,
                    FillOutput::Folded(BlendMode::SrcOver)
                ]
                .map(|output| (output, ProgramGeometry::Quad, use_of)),
                "{use_of:?}"
            );
        }
    }

    /// Registering a program again replaces its draws, so the keys of the
    /// draws it dropped leave the list; the list refuses one program past
    /// its bound, and takes a replacement at the bound.
    ///
    /// Red-check: append in `Programs::with` without removing the earlier
    /// draws and the narrower keys keep the wider ones.
    /// ```diff
    /// src/pipelines/registered.rs
    /// -        let list: Arc<[ProgramDraws]> = others.cloned().chain(std::iter::once(draws)).collect();
    /// +        let list: Arc<[ProgramDraws]> = self.0.iter().cloned().chain(std::iter::once(draws)).collect();
    /// ```
    /// Drop the bound and the program past it is taken.
    /// ```diff
    /// src/pipelines/registered.rs
    /// -        if others.clone().count() >= MAX_REGISTERED_PROGRAMS {
    /// +        if false {
    /// ```
    #[test]
    fn a_registration_replaces_the_programs_draws_and_stops_at_the_bound() {
        let wide = program("wide");
        let id = wide.id().get();
        let list = Programs::default()
            .with(
                ProgramDraws::new(wide.clone())
                    .blend_modes([BlendMode::SrcOver, BlendMode::Xor])
                    .mesh(true),
            )
            .expect("an empty list takes a program");
        assert_eq!(list.pipeline_keys().len(), 7);
        let narrow = list
            .with(ProgramDraws::new(wide.clone()))
            .expect("a replacement is taken");
        assert_eq!(
            narrow.pipeline_keys().into_iter().collect::<Vec<_>>(),
            [
                FillOutput::UnclippedOver,
                FillOutput::Folded(BlendMode::SrcOver)
            ]
            .map(|output| (id, output, ProgramGeometry::Quad, ProgramUse::Paint)),
        );
        assert!(narrow.without(wide.id()).0.is_empty());

        let mut full = Programs::default();
        for index in 0..MAX_REGISTERED_PROGRAMS {
            full = full
                .with(ProgramDraws::new(program(&format!("program {index}"))))
                .expect("the list takes programs up to its bound");
        }
        let past = full.with(ProgramDraws::new(program("one past the bound")));
        assert!(
            matches!(past, Err(Error::RegisteredProgramLimit { limit }) if limit == MAX_REGISTERED_PROGRAMS),
            "{past:?}"
        );
        let held = full.0.iter().next().expect("the list is full").clone();
        assert!(
            full.with(held).is_ok(),
            "a program already listed is replaced at the bound"
        );
    }
}
