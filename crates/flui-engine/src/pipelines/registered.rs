//! The fragment programs an application registers with a context, whose
//! pipelines the context builds ahead of the frames and keeps through a
//! memory trim and a device rebuild (ADR-0456 §1).

use std::{num::NonZeroU64, sync::Arc};

use flui_painting::paint::{BlendMode, FragmentProgram};
use rustc_hash::FxHashSet;
use smallvec::SmallVec;

use crate::{
    error::{Error, Result},
    pipelines::fragment_program::{
        ProgramGeometry, ProgramPipelineKey, ProgramUse, shader_fill_draw_mode,
    },
};

/// A fragment program and the draws of it a context builds pipelines for
/// ahead of the frames: the blend modes it is drawn under, whether it
/// fills a rectangle, a filled mesh, a stroked path mesh, or any combination,
/// and which uses (`Paint`, `Filter`, `Mask`) it serves (ADR-0456 §1,
/// ADR-0467 §3, ADR-0481 §4).
///
/// The context builds one pipeline for each blend mode a draw of the
/// program uses: a mode the frame composites through an isolated layer (an
/// advanced mode, or one whose coverage does not fold into its alpha) draws
/// the program under `SrcOver`, so it shares that pipeline.
#[derive(Clone, Debug)]
pub struct ProgramDraws {
    program: FragmentProgram,
    blend_modes: SmallVec<[BlendMode; 2]>,
    quad: bool,
    mesh: bool,
    stroked_mesh: bool,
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
            blend_modes: smallvec::smallvec![BlendMode::SrcOver],
            quad: true,
            mesh: false,
            stroked_mesh: false,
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

    /// Whether the program fills a mesh (`draw_vertices`); `false` unless
    /// set.
    #[must_use]
    pub fn mesh(mut self, mesh: bool) -> Self {
        self.mesh = mesh;
        self
    }

    /// Whether the program strokes a path mesh with single-coverage depth
    /// testing (ADR-0481 §4); `false` unless set.
    #[must_use]
    pub fn stroked_mesh(mut self, stroked: bool) -> Self {
        self.stroked_mesh = stroked;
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

    /// Every pipeline the draws ask for: each blend mode as a frame draws
    /// it, under each geometry and use, without repeats.
    pub(crate) fn pipelines(&self) -> SmallVec<[(BlendMode, ProgramGeometry, ProgramUse); 4]> {
        let geometries = [
            (self.quad, ProgramGeometry::Quad),
            (self.mesh, ProgramGeometry::Mesh),
            (self.stroked_mesh, ProgramGeometry::StrokedMesh),
        ];
        let mut keys = SmallVec::new();
        if self.paint {
            for mode in self.blend_modes.iter().copied().map(shader_fill_draw_mode) {
                for (wanted, geometry) in geometries {
                    let key = (mode, geometry, ProgramUse::Paint);
                    if wanted && !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
        }
        if self.filter {
            let key = (BlendMode::Src, ProgramGeometry::Quad, ProgramUse::Filter);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if self.mask {
            for mode in self.blend_modes.iter().copied().map(shader_fill_draw_mode) {
                let key = (mode, ProgramGeometry::Quad, ProgramUse::Mask);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }
}

/// The most programs a context keeps registered. A registered program's
/// pipelines stay through every memory trim across its declared geometries
/// (quad, filled mesh, stroked path mesh) and uses (`Paint`, `Filter`, `Mask`)
/// in each format a context draws to, so the list is bounded where the cache
/// of unregistered programs is bounded by its eviction (ADR-0456 §1,
/// ADR-0467 §3, ADR-0481 §4).
pub const MAX_REGISTERED_PROGRAMS: usize = 32;

/// The programs a context registered, each once and at most
/// [`MAX_REGISTERED_PROGRAMS`] of them.
///
/// Shared with every set the context builds and with the warm-up's copies
/// of them, it outlives a memory trim and a device rebuild: the context
/// keeps the list, and a set built after either takes it again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Programs(Arc<[ProgramDraws]>);

impl Programs {
    /// The list with `draws` in it, in place of earlier draws of the same
    /// program.
    ///
    /// # Errors
    /// [`Error::RegisteredProgramLimit`] when the list holds
    /// [`MAX_REGISTERED_PROGRAMS`] other programs.
    pub(crate) fn with(&self, draws: ProgramDraws) -> Result<Self> {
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
    pub(crate) fn without(&self, id: NonZeroU64) -> Self {
        let list: Arc<[ProgramDraws]> = self
            .0
            .iter()
            .filter(|held| held.program.id() != id)
            .cloned()
            .collect();
        Self(list)
    }

    /// Whether `other` is this list, not a copy of an earlier one.
    pub(crate) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn strong_count(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &ProgramDraws> {
        self.0.iter()
    }

    /// Every pipeline the listed draws ask for, by the key a set keeps it
    /// under.
    pub(crate) fn pipeline_keys(&self) -> FxHashSet<ProgramPipelineKey> {
        self.0
            .iter()
            .flat_map(|draws| {
                let id = draws.program.id().get();
                draws
                    .pipelines()
                    .into_iter()
                    .map(move |(mode, geometry, program_use)| (id, mode, geometry, program_use))
            })
            .collect::<FxHashSet<ProgramPipelineKey>>()
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::{MAX_REGISTERED_PROGRAMS, ProgramDraws, Programs};
    use crate::{
        error::Error,
        pipelines::fragment_program::{ProgramGeometry, ProgramUse},
    };

    fn program(label: &str) -> flui_painting::paint::FragmentProgram {
        flui_painting::paint::FragmentProgram::try_new(
            label,
            "fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            0,
        )
        .expect("the program is valid")
    }

    /// The draws ask for one pipeline per blend mode as a frame draws it,
    /// under each geometry they name: an advanced mode or one whose coverage
    /// does not fold draws under `SrcOver`, so it adds none of its own.
    ///
    /// Red-check: ignore `blend_modes`, swap the geometries or drop the
    /// dedup in `ProgramDraws::pipelines` and the keys differ.
    #[test]
    fn draws_ask_for_one_pipeline_per_drawn_mode_and_geometry() {
        // `Plus` saturates and `Multiply` is advanced: both draw isolated,
        // under `SrcOver`.
        let draws = ProgramDraws::new(program("draws"))
            .blend_modes([
                BlendMode::Xor,
                BlendMode::Plus,
                BlendMode::Multiply,
                BlendMode::SrcOver,
            ])
            .quad(false)
            .mesh(true);
        assert_eq!(
            draws.pipelines().as_slice(),
            [
                (BlendMode::Xor, ProgramGeometry::Mesh, ProgramUse::Paint),
                (BlendMode::SrcOver, ProgramGeometry::Mesh, ProgramUse::Paint),
            ],
        );
        assert_eq!(
            ProgramDraws::new(program("default")).pipelines().as_slice(),
            [(BlendMode::SrcOver, ProgramGeometry::Quad, ProgramUse::Paint)],
        );
    }

    /// Registering a program again replaces its draws, so the keys of the
    /// draws it dropped leave the list; the list refuses one program past
    /// its bound, and takes a replacement at the bound.
    ///
    /// Red-check: append in `Programs::with` without removing the earlier
    /// draws and the narrower keys keep the wider ones; drop the bound and
    /// the program past it is taken.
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
        assert_eq!(list.pipeline_keys().len(), 4);
        let narrow = list
            .with(ProgramDraws::new(wide.clone()))
            .expect("a replacement is taken");
        assert_eq!(
            narrow.pipeline_keys().into_iter().collect::<Vec<_>>(),
            [(
                id,
                BlendMode::SrcOver,
                ProgramGeometry::Quad,
                ProgramUse::Paint
            )],
        );
        assert!(narrow.without(wide.id()).is_empty());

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
        let held = full.iter().next().expect("the list is full").clone();
        assert!(
            full.with(held).is_ok(),
            "a program already listed is replaced at the bound"
        );
    }
}
