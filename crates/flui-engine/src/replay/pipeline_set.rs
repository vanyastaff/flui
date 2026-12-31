//! The pipelines a painter draws one target format with.
//!
//! [`PipelineSet::new`] makes the bind-group and pipeline layouts and no pipeline: each pipeline
//! is found where a draw binds it, in the set, or through [`PipelineDevice`] in the table every
//! set, painter and thread of the device shares, or it is created there (ADR-0513 §2). The set
//! keeps what it found, so a warm frame reaches neither the table nor its lock.
//!
//! What a warm-up asks a set for is listed in [`pipeline_deferred`](super::pipeline_deferred),
//! and the sets of a painter's formats are kept by
//! [`PipelineLibrary`](super::pipeline_library::PipelineLibrary).
//!
//! Every pipeline of a set binds the one viewport layout at group 0, and equal layouts of a
//! device are one object, so `GpuReplay`'s viewport and glyph-atlas bind groups hold across a
//! switch of formats.

use std::cell::OnceCell;

use crate::pipelines::variants::BlendKey;

use crate::{
    device::{
        pipeline_device::{BuildCount, PipelineDevice, PipelineSource},
        pipeline_table::GroupLayout,
        samples::{DepthUse, PassDepth, Samples},
    },
    filters::pass_set::{Filters, PassSet},
    pipelines::{
        effects::{GradientKind, GradientPipelines},
        external_yuv,
        fragment_program::{FillOutput, FragmentProgramPipelines, ProgramPipelineKey},
        registered::ProgramTable,
        runs::{EarlyZPipeline, RunGroups, RunLayouts, RunPipeline, SampleSeed},
        textures::{
            ChainedQuadKey, TextureCompositeKey, TextureCompositePipelines, TextureLayouts,
        },
        variants::{PipelineVariants, ShapeGeometry},
    },
    replay::{
        background_clear::BackgroundClearPipeline, clip_mask::ClipMaskPipeline,
        path_shadow::PathShadowPipeline, portable_coverage::PortableCoveragePipeline,
        scene3d::Scene3dPipelines,
    },
    resources::texture_cache::TexelRoute,
    shaders::keys::PipelineKey,
};

/// One of something per sample count and stroke depth of a pass
/// (`[Samples::index][DepthUse::index]`).
type PerPass<T> = [[T; DepthUse::COUNT]; 2];

/// The pipelines of one target format.
pub(crate) struct PipelineSet {
    surface_format: wgpu::TextureFormat,
    /// What the set finds its pipelines through.
    source: PipelineSource,
    /// How many of them were not ready when a frame asked.
    demanded: BuildCount,

    /// By [`ShapeGeometry`], in the order of [`ShapeGeometry::ALL`].
    pub(super) shapes: [PipelineVariants; ShapeGeometry::ALL.len()],

    run_layouts: RunLayouts,
    runs: PerPass<[OnceCell<wgpu::RenderPipeline>; RunPipeline::COUNT]>,
    early_z: [OnceCell<wgpu::RenderPipeline>; EarlyZPipeline::COUNT],
    /// By `DepthUse::index()` (ADR-0454 §3, ADR-0481 §4).
    sample_seeds: [OnceCell<SampleSeed>; DepthUse::COUNT],

    pub(super) gradients: GradientPipelines,

    pub(crate) texture_bind_group_layout: GroupLayout,
    pub(crate) glyph_atlas_bind_group_layout: GroupLayout,
    pub(crate) gradient_bind_group_layout: GroupLayout,
    pub(crate) glyph_gradient_bind_group_layout: GroupLayout,
    pub(crate) clip_table_bind_group_layout: GroupLayout,
    pub(crate) image_filter_layout: GroupLayout,
    pub(crate) quad_filters_layout: GroupLayout,
    pub(crate) yuv_planes_bind_group_layout: GroupLayout,
    /// The empty group a clipped shape binds at group 1, so that no hole is
    /// left there and no stale Direct3D 12 root parameter after a glyph run.
    pub(crate) shape_group_one: wgpu::BindGroup,

    filters: PassSet,
    pub(super) textures: TextureCompositePipelines,
    fragment_programs: Option<FragmentProgramPipelines>,
    /// The programs the context registered, and what the device has built of
    /// them (ADR-0513 §5).
    programs: ProgramTable,
    scene3d: Option<Scene3dPipelines>,
    portable_coverage: OnceCell<PortableCoveragePipeline>,
    /// The two-plane Y'CbCr pipeline of an external texture (ADR-0444).
    external_yuv: PerPass<OnceCell<wgpu::RenderPipeline>>,
    /// A pane of glass over its bent backdrop (ADR-0576).
    lens: PerPass<OnceCell<wgpu::RenderPipeline>>,
    /// Of the quads mixed with a copy of what is under them.
    reading: PerPass<OnceCell<wgpu::RenderPipeline>>,
    path_shadow: OnceCell<PathShadowPipeline>,
    /// A partial frame's clear of its damage, blending off (ADR-0469 §2).
    background_clear: OnceCell<BackgroundClearPipeline>,
    clip_mask: ClipMaskPipeline,
}

impl PipelineSet {
    /// The set for `surface_format`, with its layouts and no pipeline yet.
    /// `programs` lists what the context's application registered.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        programs: &ProgramTable,
    ) -> Self {
        let device = gpu.device();
        let viewport = viewport_bind_group_layout(gpu);
        let clip_table = clip_table_bind_group_layout(gpu);
        let glyph_atlas = glyph_atlas_bind_group_layout(gpu);
        let glyph_gradient = glyph_gradient_bind_group_layout(gpu);
        let gradient_stops = crate::pipelines::effects::gradient_bind_group_layout(gpu);
        let texture = crate::pipelines::textures::texture_bind_group_layout(gpu);
        let image_filter = crate::record::image_source::layout(gpu);
        let quad_filters = crate::record::image_source::chain_layout(gpu);
        let empty = gpu.bind_group_layout("Clipped Shape Group One (empty)", &[]);
        let shape_group_one = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Clipped Shape Group One (empty)"),
            layout: &empty,
            entries: &[],
        });
        Self {
            surface_format,
            source: gpu.owned_source(),
            demanded: BuildCount::default(),
            shapes: ShapeGeometry::ALL.map(|geometry| {
                PipelineVariants::new(gpu, geometry, surface_format, viewport.clone())
            }),
            run_layouts: RunLayouts::new(
                gpu,
                &RunGroups {
                    viewport: &viewport,
                    empty: &empty,
                    glyph_atlas: &glyph_atlas,
                    glyph_gradient: &glyph_gradient,
                    gradient_stops: &gradient_stops,
                    clip_table: &clip_table,
                },
            ),
            runs: Default::default(),
            early_z: Default::default(),
            sample_seeds: Default::default(),
            gradients: GradientPipelines::new(
                gpu,
                surface_format,
                &viewport,
                &gradient_stops,
                &clip_table,
            ),
            textures: TextureCompositePipelines::new(
                gpu,
                surface_format,
                TextureLayouts {
                    viewport: viewport.clone(),
                    texture: texture.clone(),
                    clip_table: clip_table.clone(),
                    image_filter: image_filter.clone(),
                    quad_filters: quad_filters.clone(),
                },
            ),
            filters: PassSet::new(device, surface_format),
            texture_bind_group_layout: texture,
            glyph_atlas_bind_group_layout: glyph_atlas,
            gradient_bind_group_layout: gradient_stops,
            glyph_gradient_bind_group_layout: glyph_gradient,
            clip_table_bind_group_layout: clip_table,
            image_filter_layout: image_filter,
            quad_filters_layout: quad_filters,
            yuv_planes_bind_group_layout: external_yuv::planes_bind_group_layout(gpu),
            shape_group_one,
            fragment_programs: None,
            programs: programs.clone(),
            scene3d: None,
            portable_coverage: OnceCell::new(),
            external_yuv: Default::default(),
            lens: Default::default(),
            reading: Default::default(),
            path_shadow: OnceCell::new(),
            background_clear: OnceCell::new(),
            clip_mask: ClipMaskPipeline::default(),
        }
    }

    /// `device` for a pipeline that something under way needs now: a
    /// pipeline that is not ready is counted (ADR-0513 §3).
    pub(crate) fn frame_device<'a>(&'a self, device: &'a wgpu::Device) -> PipelineDevice<'a> {
        self.source.on_frame(device, &self.demanded)
    }

    /// How many pipelines were not ready since the last call.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.demanded.take()
    }

    #[must_use]
    pub(crate) const fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_format
    }

    /// The layout of the viewport's bind group, which every pipeline of the
    /// set binds at group 0.
    pub(crate) fn viewport_bind_group_layout(&self) -> &GroupLayout {
        self.shapes[0].viewport_bind_group_layout()
    }

    /// The layout of the sheet a fill's tiles read their pieces from.
    pub(crate) fn path_tile_sheet_layout(&self) -> &GroupLayout {
        self.shapes[0].sheet_bind_group_layout()
    }

    /// The layout of a tessellated shape's clip slot.
    pub(crate) fn shape_clip_bind_group_layout(&self) -> &GroupLayout {
        self.shapes[0].clip_bind_group_layout()
    }

    pub(crate) fn clip_mask(&self) -> &ClipMaskPipeline {
        &self.clip_mask
    }

    /// The pipeline that draws `kind`'s runs in a pass at `samples` and
    /// `depth_use`.
    pub(crate) fn run_pipeline(
        &self,
        device: &wgpu::Device,
        kind: RunPipeline,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        self.runs[samples.index()][depth_use.index()][kind as usize].get_or_init(|| {
            kind.create(
                self.frame_device(device),
                self.surface_format,
                &self.run_layouts,
                samples,
                depth_use,
            )
        })
    }

    /// The pipeline that draws `kind` in the early-Z pass.
    pub(crate) fn early_z(
        &self,
        device: &wgpu::Device,
        kind: EarlyZPipeline,
    ) -> &wgpu::RenderPipeline {
        self.early_z[kind as usize].get_or_init(|| {
            kind.create(
                self.frame_device(device),
                self.surface_format,
                &self.run_layouts,
            )
        })
    }

    /// The draws a four-sample pass with `depth_use` opens and closes with.
    pub(crate) fn sample_seed(&self, device: &wgpu::Device, depth_use: DepthUse) -> &SampleSeed {
        self.sample_seeds[depth_use.index()].get_or_init(|| {
            SampleSeed::new(self.frame_device(device), self.surface_format, depth_use)
        })
    }

    /// The pipelines of the filters, each
    /// found as it is asked for.
    pub(crate) fn filters<'a>(&'a self, device: &'a wgpu::Device) -> Filters<'a> {
        self.filters.on(self.frame_device(device))
    }

    /// The pipeline of a partial frame's background clear.
    pub(crate) fn background_clear(&self, device: &wgpu::Device) -> &BackgroundClearPipeline {
        self.background_clear.get_or_init(|| {
            BackgroundClearPipeline::new(self.frame_device(device), self.surface_format)
        })
    }

    pub(crate) fn path_shadow(&self, device: &wgpu::Device) -> &PathShadowPipeline {
        self.path_shadow.get_or_init(|| {
            let sheet = self.path_tile_sheet_layout();
            PathShadowPipeline::new(self.frame_device(device), self.surface_format, sheet)
        })
    }

    pub(crate) fn portable_coverage(&self, device: &wgpu::Device) -> &PortableCoveragePipeline {
        self.portable_coverage.get_or_init(|| {
            PortableCoveragePipeline::new(self.frame_device(device), self.surface_format)
        })
    }

    /// The Y'CbCr pipeline of an external texture for a pass at `samples` and
    /// `depth_use`.
    pub(crate) fn external_yuv(
        &self,
        device: &wgpu::Device,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        self.external_yuv[samples.index()][depth_use.index()].get_or_init(|| {
            external_yuv::create_pipeline(
                self.frame_device(device),
                self.surface_format,
                [
                    self.viewport_bind_group_layout(),
                    &self.yuv_planes_bind_group_layout,
                    &self.clip_table_bind_group_layout,
                ],
                samples,
                depth_use,
            )
        })
    }

    /// The pipeline of a pane of glass that bends its backdrop, for a pass at `samples` and
    /// `depth_use`.
    pub(crate) fn lens(
        &self,
        device: &wgpu::Device,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        self.lens[samples.index()][depth_use.index()].get_or_init(|| {
            self.textures
                .lens(self.frame_device(device), samples, depth_use)
        })
    }

    /// The pipeline of a quad mixed with a copy of what is under it, for a pass at `samples` and
    /// `depth_use`.
    pub(crate) fn reading(
        &self,
        device: &wgpu::Device,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        self.reading[samples.index()][depth_use.index()]
            .get_or_init(|| (self.textures).reading(self.frame_device(device), samples, depth_use))
    }

    /// The 3D pipelines, or `None` where the device's limits or the format
    /// rule them out.
    pub(crate) fn ensure_scene3d(&mut self, device: &wgpu::Device) -> Option<&Scene3dPipelines> {
        if self.scene3d.is_none()
            && device.limits().max_bind_groups >= 2
            && device.limits().max_sampled_textures_per_shader_stage
                >= Scene3dPipelines::SAMPLED_TEXTURES
            && device.limits().max_color_attachments >= 2
        {
            self.scene3d = Scene3dPipelines::try_new(
                self.source.on_frame(device, &self.demanded),
                self.surface_format,
            );
        }
        self.scene3d.as_ref()
    }

    /// [`Self::ensure_scene3d`] with the pipelines of cut-outs (ADR-0583).
    pub(crate) fn ensure_scene3d_cutouts(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<&Scene3dPipelines> {
        self.ensure_scene3d(device)?;
        let gpu = self.source.on_frame(device, &self.demanded);
        let pipelines = self.scene3d.as_mut()?;
        pipelines.ensure_cutouts(gpu, self.surface_format);
        Some(pipelines)
    }

    /// The pipeline that draws the shapes of `geometry` under `key` at `samples` and `depth`.
    pub(crate) fn shape_pipeline(
        &mut self,
        device: &wgpu::Device,
        geometry: ShapeGeometry,
        key: PipelineKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.shapes[geometry as usize].get_or_create(gpu, key, samples, depth)
    }

    /// The pipeline that draws the shapes of `geometry` into the targets that isolate source and
    /// coverage, with or without single-coverage `Depth16Unorm` (ADR-0481 §4).
    pub(crate) fn shape_isolation(
        &mut self,
        device: &wgpu::Device,
        geometry: ShapeGeometry,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.shapes[geometry as usize].isolation(gpu, samples, depth_use)
    }

    /// The layout of the clip chain an isolated shape reads.
    pub(crate) fn shape_isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.shapes[0].isolation_bind_group_layout()
    }

    /// The gradient pipeline of `(kind, mode)` at `samples` and `depth`.
    pub(crate) fn gradient(
        &mut self,
        device: &wgpu::Device,
        kind: GradientKind,
        blend: BlendKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.gradients.find(gpu, kind, blend, samples, depth)
    }

    /// The gradient pipeline of `kind` that isolates source and coverage,
    /// with or without single-coverage `Depth16Unorm`.
    pub(crate) fn gradient_isolation(
        &mut self,
        device: &wgpu::Device,
        kind: GradientKind,
        samples: Samples,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.gradients.isolation(gpu, kind, samples, depth_use)
    }

    /// The layout of the clip chain an isolated gradient reads.
    pub(crate) fn gradient_isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.gradients.isolation_bind_group_layout()
    }

    /// The pipeline that composites a texture as `key` says.
    pub(crate) fn texture_composite(
        &mut self,
        device: &wgpu::Device,
        key: TextureCompositeKey,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.textures.composite(gpu, key)
    }

    /// The pipeline of a quad that applies several colour filters, as `key` says.
    pub(crate) fn chained_quad(
        &mut self,
        device: &wgpu::Device,
        key: ChainedQuadKey,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.textures.chained(gpu, key)
    }

    /// The pipeline that draws a decoded image into the isolation pair, with
    /// the layout of its mapping.
    pub(crate) fn image_isolation(
        &mut self,
        device: &wgpu::Device,
        route: TexelRoute,
        filtered: bool,
    ) -> &(GroupLayout, wgpu::RenderPipeline) {
        let gpu = self.source.on_frame(device, &self.demanded);
        self.textures.image_isolation(gpu, route, filtered)
    }

    /// The image-shader and fragment-program pipelines with the device a
    /// frame finds one through. They bind no more than a shape under a slot does, three groups
    /// and two uniform buffers a stage, so every device that draws at all has them.
    pub(crate) fn fragment_programs_on<'a>(
        &'a mut self,
        device: &'a wgpu::Device,
    ) -> (PipelineDevice<'a>, &'a mut FragmentProgramPipelines) {
        let gpu = self.source.on_frame(device, &self.demanded);
        let pipelines = self.fragment_programs.get_or_insert_with(|| {
            FragmentProgramPipelines::new(
                gpu,
                self.surface_format,
                self.shapes[0].viewport_bind_group_layout(),
                &self.programs,
            )
        });
        (gpu, pipelines)
    }

    /// Finds the pipeline a registered program asks for under `key`; nothing
    /// where no registration asks for it, or the device cannot keep the
    /// coverage of one apart.
    pub(crate) fn find_registered_program(
        &mut self,
        device: &wgpu::Device,
        key: ProgramPipelineKey,
    ) {
        if key.1 == FillOutput::Isolated
            && PortableCoveragePipeline::validate_device_limits(device, self.surface_format)
                .is_err()
        {
            return;
        }
        let (gpu, programs) = self.fragment_programs_on(device);
        let _held = programs.find_registered(gpu, key);
    }

    /// Lets go of the pipelines the registered programs ask for no more
    /// (ADR-0513 §5).
    pub(crate) fn follow_registrations(&mut self) {
        if let Some(cache) = self.fragment_programs.as_mut() {
            cache.follow_registrations();
        }
    }

    /// Lets go of the pipelines of the programs nobody registered.
    pub(crate) fn reclaim_fragment_programs(&mut self) {
        if let Some(cache) = self.fragment_programs.as_mut() {
            cache.reclaim();
        }
    }
}

fn viewport_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Viewport Bind Group Layout",
        &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: texture_binding(false),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        size_of::<super::clip::MaskPlace>() as u64
                    ),
                },
                count: None,
            },
        ],
    )
}

fn clip_table_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Segment Clip Table Bind Group Layout",
        &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: std::num::NonZeroU64::new(
                    crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
                ),
            },
            count: None,
        }],
    )
}

/// What a glyph pipeline reads the atlas through: the two pages, their sampler
/// and the coverage table (`resources::glyph_coverage`), read by `textureLoad`
/// alone.
fn glyph_atlas_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
    let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let page = texture_binding(true);
    let vertex_fragment = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let fragment = wgpu::ShaderStages::FRAGMENT;
    [
        entry(0, vertex_fragment, page),
        entry(1, vertex_fragment, page),
        entry(
            2,
            fragment,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ),
        entry(3, fragment, texture_binding(false)),
    ]
}

/// A two-dimensional texture of floats a sampler filters, or that is read
/// texel by texel.
const fn texture_binding(filterable: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    }
}

fn glyph_atlas_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout("Glyph Atlas Bind Group Layout", &glyph_atlas_entries())
}

/// The glyph atlas and, at binding 4, the gradient stops: one group, since a
/// device may bind no more than the viewport, one group more and the clip
/// table (ADR-0509 §5). The vertex stage reads a gradient's header.
fn glyph_gradient_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    let [mask, color, sampler, coverage] = glyph_atlas_entries();
    let stops = wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: texture_binding(false),
        count: None,
    };
    gpu.bind_group_layout(
        "Glyph Atlas And Gradient Stops Bind Group Layout",
        &[mask, color, sampler, coverage, stops],
    )
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::PipelineSet;
    use crate::{
        device::pipeline_device::PipelineSource, pipelines::registered::ProgramTable,
        replay::pipeline_deferred::DeferredPipeline, tests::support,
    };

    /// A set asks the table once for each pipeline and keeps it, so a warm frame takes no lock
    /// and hashes no descriptor for its draws.
    ///
    /// Red-check: keep nothing in `GradientPipelines`, `PipelineVariants`,
    /// `TextureCompositePipelines` or in the set's own cells, and the emptied table is asked for
    /// that kind again.
    /// ```diff
    /// src/pipelines/effects.rs
    /// +        self.cache.clear();
    ///  self.cache
    ///  .entry((kind, blend, samples, depth))
    /// ```
    /// ```diff
    /// src/pipelines/variants.rs
    /// -        if !self.cache.contains_key(&(blend, samples, depth)) {
    /// +        if true {
    /// ```
    /// ```diff
    /// src/pipelines/textures.rs
    /// +        self.composite_cache.clear();
    ///  self.composite_cache.entry(key).or_insert_with(|| {
    /// ```
    /// ```diff
    /// src/replay/pipeline_set.rs
    /// -        self.early_z[kind as usize].get_or_init(|| {
    /// +        Box::leak(Box::new(std::cell::OnceCell::new())).get_or_init(|| {
    /// ```
    #[test]
    fn a_drawn_pipeline_is_found_without_the_table() {
        let (device, _queue) = support::noop_device_and_queue();
        let source = PipelineSource::default();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut set = PipelineSet::new(source.ahead(&device), format, &ProgramTable::default());
        let keys: Vec<_> = DeferredPipeline::LIKELY
            .into_iter()
            .chain(DeferredPipeline::unlikely(&device, format))
            .collect();
        for which in &keys {
            set.find(&device, *which);
        }
        assert!(set.take_pipeline_builds() > 0);

        source.table().forget();
        for which in &keys {
            set.find(&device, *which);
            assert_eq!(set.take_pipeline_builds(), 0, "{which:?}");
        }
    }
}
