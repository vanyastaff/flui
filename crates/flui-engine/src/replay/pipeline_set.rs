//! Device-scoped pipeline collection for `FramePainter`.
//!
//! [`PipelineSet`] owns the named instanced `wgpu::RenderPipeline`s built
//! eagerly in [`PipelineSet::new`], the filter pipelines
//! ([`PassSet`], built at first use or by the warm-up, ADR-0456 §3)
//! and the keyed sub-caches:
//! - [`PipelineVariants`] (tessellated shapes + shared viewport bind-group layout)
//! - [`GradientPipelines`] (linear, radial, and sweep gradients per blend mode)
//! - [`RunPipelines`] (the instanced run pipelines of a pass, at one sample and, with the seeding draw, at four)
//! - [`TextureCompositePipelines`] (premultiplied composites per pass count, filtered decoded images, and image isolation)
//! - [`ClipMaskPipeline`](crate::replay::clip_mask::ClipMaskPipeline), [`PathShadowPipeline`](crate::replay::path_shadow::PathShadowPipeline), [`PortableCoveragePipeline`](crate::replay::portable_coverage::PortableCoveragePipeline)
//! - [`FragmentProgramPipelines`](crate::pipelines::fragment_program::FragmentProgramPipelines) and [`Scene3dPipelines`](crate::replay::scene3d::Scene3dPipelines)
//!
//! Background warm-up enumeration and absorption live in
//! [`pipeline_deferred`](super::pipeline_deferred), multi-format selection in [`PipelineLibrary`](super::pipeline_library::PipelineLibrary),
//! unit-quad instanced constructors in [`unit_quad`](crate::pipelines::unit_quad), and texture
//! composite caches in [`textures`](crate::pipelines::textures).
//!
//! ## Viewport bind-group layout identity
//!
//! [`PipelineVariants`] owns one
//! viewport `BindGroupLayout` per set, exposed via
//! [`PipelineSet::viewport_bind_group_layout`]. Every pipeline in a set binds
//! that shared layout at group 0, and every set in a [`PipelineLibrary`](super::pipeline_library::PipelineLibrary)
//! declares identical entries so `GpuReplay`'s viewport and glyph-atlas bind
//! groups remain valid across format switches (WebGPU group equivalence).

use std::borrow::Cow;

use flui_painting::paint::BlendMode;

use crate::{
    device::{
        pipeline_device::{BuildCount, PipelineDevice, PipelineSource},
        samples::{PassDepth, Samples, StrokeDepth},
    },
    filters::pass_set::PassSet,
    pipelines::{
        build_pool::{BuildPool, Builders},
        effects::{GradientKind, GradientPipelines},
        registered::Programs,
        runs::{FourSamplePipelines, RunLayouts, RunPipelines, glyph_gradient_pipeline},
        textures::{
            TextureBasePipelines, TextureCompositeKey, TextureCompositePipelines, TextureLayouts,
        },
        unit_quad::{
            QuadPipelineSpec, blended_target, create_unit_quad_pipeline, opaque_depth_write,
            translucent_depth_test,
        },
        variants::PipelineVariants,
    },
    resources::texture_cache::TexelRoute,
    shaders::keys::PipelineKey,
};

/// Device-scoped collection of `wgpu::RenderPipeline`s for one target texture format.
#[derive(Clone)]
pub(crate) struct PipelineSet {
    pub(super) shape_cache: PipelineVariants,
    pub(super) resident_shape_cache: PipelineVariants,
    /// The pipelines that draw path fills as tiles (ADR-0512).
    pub(super) path_tile_cache: PipelineVariants,

    /// The run pipelines of a one-sample pass, built with the set.
    pub(super) runs: RunPipelines,
    /// The run pipelines of a downgraded one-sample pass with
    /// `StrokeDepth::Present`, built on demand (ADR-0481 §4).
    pub(super) runs_stroke_depth: Option<RunPipelines>,
    /// The run pipelines and the seeding draw of a four-sample pass, indexed
    /// by `StrokeDepth::index()`: depth-free at index 0, `Depth16Unorm`
    /// passthrough at index 1 (ADR-0454 §1, ADR-0481 §4).
    pub(super) four_sample: [Option<FourSamplePipelines>; 2],
    pub(super) run_layouts: RunLayouts,

    pub(crate) instanced_rect_opaque_z: wgpu::RenderPipeline,
    pub(crate) instanced_rrect_unclipped_z: wgpu::RenderPipeline,
    pub(crate) instanced_rrect_clipped_z: wgpu::RenderPipeline,

    pub(crate) instanced_circle_unclipped_z: wgpu::RenderPipeline,

    pub(crate) instanced_glyph_unclipped_z: wgpu::RenderPipeline,
    pub(crate) instanced_glyph_clipped_z: wgpu::RenderPipeline,

    pub(crate) gradients: GradientPipelines,
    pub(crate) linear_gradient_unclipped_z: wgpu::RenderPipeline,

    pub(crate) shadow_z: wgpu::RenderPipeline,

    pub(crate) texture_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) glyph_atlas_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) gradient_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) glyph_gradient_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) clip_table_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) shape_group_one: wgpu::BindGroup,
    pub(crate) image_filter_layout: wgpu::BindGroupLayout,

    /// The filter and advanced blend pipelines: an entry at the head of the
    /// deferred warm-up list, or built by the first frame that draws a filter
    /// before the warm-up reaches them (ADR-0456 §3).
    pub(super) filters: Option<PassSet>,

    pub(super) textures: TextureCompositePipelines,
    pub(crate) fragment_programs:
        Option<crate::pipelines::fragment_program::FragmentProgramPipelines>,
    /// The programs the context registered, whose pipelines
    /// `fragment_programs` keeps through a memory trim (ADR-0456 §1).
    pub(super) programs: Programs,
    pub(crate) scene3d: Option<crate::replay::scene3d::Scene3dPipelines>,
    pub(super) portable_coverage:
        Option<crate::replay::portable_coverage::PortableCoveragePipeline>,
    /// The two-plane Y'CbCr pipeline of an external texture (ADR-0444), per
    /// pass sample count and stroke depth (`[Samples::index][StrokeDepth::index]`).
    pub(super) external_yuv: [[Option<crate::pipelines::external_yuv::ExternalYuvPipeline>; 2]; 2],
    /// The pipeline of glyphs drawn in gradients (ADR-0509), per pass sample
    /// count and stroke depth (`[Samples::index][StrokeDepth::index]`).
    pub(super) glyph_gradient: [[Option<wgpu::RenderPipeline>; 2]; 2],
    pub(super) path_shadow: Option<crate::replay::path_shadow::PathShadowPipeline>,
    /// A partial frame's clear of its damage, blending off (ADR-0469 §2).
    pub(super) background_clear: Option<crate::replay::background_clear::BackgroundClearPipeline>,
    pub(super) clip_mask: crate::replay::clip_mask::ClipMaskPipeline,

    pub(super) surface_format: wgpu::TextureFormat,
    /// What the pipelines this set builds later are created from.
    pub(super) source: PipelineSource,
    pub(super) mid_frame_builds: BuildCount,
    /// Whether every entry of [`Self::deferred`] has been built for the
    /// current [`Self::programs`] list, so [`crate::GpuContext::step_warmup`]
    /// can skip allocating and walking the deferred key space.
    pub(super) deferred_complete: bool,
}

/// Whether `device` binds what a fragment program or an image shader draws
/// with: three bind groups, and three uniform buffers in one stage.
pub(crate) fn draws_fragment_programs(device: &wgpu::Device) -> bool {
    let limits = device.limits();
    limits.max_bind_groups >= 3 && limits.max_uniform_buffers_per_shader_stage >= 3
}

impl PipelineSet {
    /// `device` for a pipeline a frame under way needs now: created through
    /// this set's pipeline cache and counted as that frame's build
    /// (ADR-0456 §5).
    pub(crate) fn frame_device<'a>(&'a self, device: &'a wgpu::Device) -> PipelineDevice<'a> {
        self.source.on_frame(device, &self.mid_frame_builds)
    }

    /// The set for `surface_format`, built by the frame that draws with it:
    /// every pipeline of it counts as that frame's build.
    pub(crate) fn on_frame(
        device: &wgpu::Device,
        source: &PipelineSource,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let built = BuildCount::default();
        let set = Self::new(source.on_frame(device, &built), surface_format);
        set.mid_frame_builds.set(built.get());
        set
    }

    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.mid_frame_builds.take()
    }

    #[must_use]
    pub(crate) const fn is_deferred_complete(&self) -> bool {
        self.deferred_complete
    }

    pub(crate) fn mark_deferred_complete(&mut self) {
        self.deferred_complete = true;
    }

    pub(crate) fn clip_mask(&self) -> &crate::replay::clip_mask::ClipMaskPipeline {
        &self.clip_mask
    }

    #[must_use]
    pub(crate) const fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_format
    }

    /// Reference to the viewport bind-group layout shared by every pipeline in
    /// this set.
    pub(crate) fn viewport_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.shape_cache.viewport_bind_group_layout()
    }

    /// Exclusive reference to the on-demand shape pipeline cache.
    pub(crate) fn shape_cache_mut(&mut self) -> &mut PipelineVariants {
        &mut self.shape_cache
    }

    /// Exclusive reference to the instanced resident-path shape pipeline cache
    /// (ADR-0466 §2).
    pub(crate) fn resident_shape_cache_mut(&mut self) -> &mut PipelineVariants {
        &mut self.resident_shape_cache
    }

    pub(crate) fn ensure_fragment_programs(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<&mut crate::pipelines::fragment_program::FragmentProgramPipelines> {
        if self.fragment_programs.is_none() && draws_fragment_programs(device) {
            let mut cache = crate::pipelines::fragment_program::FragmentProgramPipelines::new(
                self.source.on_frame(device, &self.mid_frame_builds),
                self.surface_format,
                self.shape_cache.viewport_bind_group_layout(),
            );
            cache.keep_registered(self.programs.pipeline_keys());
            self.fragment_programs = Some(cache);
        }
        self.fragment_programs.as_mut()
    }

    /// Takes `programs` as the programs the context registered
    /// (ADR-0456 §1): a frame's first draw of one of their pipelines keeps
    /// it with the registration, and the kept pipelines the list no longer
    /// asks for go. It builds nothing: [`Self::build_programs`] does.
    pub(crate) fn adopt_programs(&mut self, programs: &Programs) {
        if self.programs.is(programs) {
            return;
        }
        let holds_all = programs.iter().all(|draws| {
            let id = draws.program().id().get();
            draws
                .pipelines()
                .into_iter()
                .all(|(mode, geometry, program_use)| {
                    self.fragment_programs.as_ref().is_some_and(|cache| {
                        cache.holds_registered(&(id, mode, geometry, program_use))
                    })
                })
        });
        if !holds_all {
            self.deferred_complete = false;
        }
        self.programs = programs.clone();
        if let Some(cache) = self.fragment_programs.as_mut() {
            cache.keep_registered(self.programs.pipeline_keys());
        }
    }

    /// Builds the pipelines the registered programs ask for that this set
    /// does not keep, counted as a frame's builds: a warm-up or a
    /// registration builds them through [`Self::build_deferred`], which
    /// takes the count back.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` rejects a program, which its registration checked first.
    pub(crate) fn build_programs(&mut self, device: &wgpu::Device) -> crate::error::Result<bool> {
        if self.programs.is_empty() {
            return Ok(false);
        }
        let programs = self.programs.clone();
        let Some((gpu, cache)) = self.fragment_programs_on(device) else {
            return Ok(false);
        };
        let mut added = false;
        for draws in programs.iter() {
            added |= cache.build_registered(gpu, draws)?;
        }
        Ok(added)
    }

    pub(crate) fn ensure_scene3d(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<&crate::replay::scene3d::Scene3dPipelines> {
        if self.scene3d.is_none()
            && device.limits().max_bind_groups >= 2
            && device.limits().max_sampled_textures_per_shader_stage >= 4
            && device.limits().max_color_attachments >= 2
        {
            self.scene3d = crate::replay::scene3d::Scene3dPipelines::try_new(
                self.source.on_frame(device, &self.mid_frame_builds),
                self.surface_format,
            );
        }
        self.scene3d.as_ref()
    }

    pub(crate) fn image_isolation(
        &mut self,
        device: &wgpu::Device,
        route: TexelRoute,
        filtered: bool,
    ) -> &(wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let layouts = TextureLayouts {
            viewport: self.shape_cache.viewport_bind_group_layout(),
            texture: &self.texture_bind_group_layout,
            clip_table: &self.clip_table_bind_group_layout,
            image_filter: &self.image_filter_layout,
        };
        self.textures
            .image_isolation(gpu, self.surface_format, layouts, route, filtered)
    }

    pub(crate) fn portable_coverage(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::portable_coverage::PortableCoveragePipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let format = self.surface_format;
        self.portable_coverage.get_or_insert_with(|| {
            crate::replay::portable_coverage::PortableCoveragePipeline::new(gpu, format)
        })
    }

    /// The Y'CbCr pipeline of an external texture for a pass at `samples` and
    /// `stroke_depth`, built the first time a frame draws one the warm-up has
    /// not reached.
    pub(crate) fn external_yuv(
        &mut self,
        device: &wgpu::Device,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> &crate::pipelines::external_yuv::ExternalYuvPipeline {
        let Self {
            external_yuv,
            shape_cache,
            clip_table_bind_group_layout,
            source,
            mid_frame_builds,
            surface_format,
            ..
        } = self;
        external_yuv[samples.index()][stroke_depth.index()].get_or_insert_with(|| {
            crate::pipelines::external_yuv::ExternalYuvPipeline::new(
                source.on_frame(device, mid_frame_builds),
                *surface_format,
                shape_cache.viewport_bind_group_layout(),
                clip_table_bind_group_layout,
                samples,
                stroke_depth,
            )
        })
    }

    /// The Y'CbCr pipeline for a pass at `samples` and `stroke_depth` once
    /// [`Self::external_yuv`] has built it.
    pub(crate) fn external_yuv_built(
        &self,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Option<&crate::pipelines::external_yuv::ExternalYuvPipeline> {
        self.external_yuv[samples.index()][stroke_depth.index()].as_ref()
    }

    /// The pipeline of glyphs drawn in gradients for a pass at `samples` and
    /// `stroke_depth`, built the first time a frame draws one the warm-up has
    /// not reached.
    pub(crate) fn glyph_gradient(
        &mut self,
        device: &wgpu::Device,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let (format, layouts) = (self.surface_format, &self.run_layouts);
        self.glyph_gradient[samples.index()][stroke_depth.index()].get_or_insert_with(|| {
            glyph_gradient_pipeline(gpu, format, layouts, samples, stroke_depth)
        })
    }

    /// The pipeline of glyphs drawn in gradients for a pass at `samples` and
    /// `stroke_depth` once [`Self::glyph_gradient`] has built it.
    pub(crate) fn glyph_gradient_built(
        &self,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Option<&wgpu::RenderPipeline> {
        self.glyph_gradient[samples.index()][stroke_depth.index()].as_ref()
    }

    /// The path shadow's pipelines, built the first time a frame draws one
    /// the warm-up has not reached.
    pub(crate) fn path_shadow(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::path_shadow::PathShadowPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let format = self.surface_format;
        self.path_shadow
            .get_or_insert_with(|| crate::replay::path_shadow::PathShadowPipeline::new(gpu, format))
    }

    /// The pipeline of a partial frame's background clear, built the first
    /// time a frame draws one the warm-up has not reached.
    pub(crate) fn background_clear(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::background_clear::BackgroundClearPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let format = self.surface_format;
        self.background_clear.get_or_insert_with(|| {
            crate::replay::background_clear::BackgroundClearPipeline::new(gpu, format)
        })
    }

    /// Builds the filter and advanced blend pipelines the first time a frame
    /// draws a filter, a backdrop or an advanced blend before the warm-up
    /// hands them over (ADR-0456 §3).
    pub(crate) fn ensure_filters(&mut self, device: &wgpu::Device) {
        if self.filters.is_some() {
            return;
        }
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.filters = Some(PassSet::new(
            gpu,
            self.surface_format,
            self.shape_cache.viewport_bind_group_layout(),
        ));
    }

    /// The filter and advanced blend pipelines.
    ///
    /// # Panics
    ///
    /// Before [`Self::ensure_filters`]: every path that encodes a filter
    /// pass ensures them while it still holds the set mutably.
    pub(crate) fn filters(&self) -> &PassSet {
        self.filters
            .as_ref()
            .expect("BUG: a filter pass is encoded after PipelineSet::ensure_filters")
    }

    /// The run pipelines of a pass at `samples` and `stroke_depth`.
    ///
    /// # Panics
    ///
    /// Before [`Self::ensure_runs_for`] or [`Self::ensure_four_sample_for`]
    /// has built the requested `(samples, stroke_depth)` pair.
    pub(crate) fn runs(&self, samples: Samples, stroke_depth: StrokeDepth) -> &RunPipelines {
        match (samples, stroke_depth) {
            (Samples::One, StrokeDepth::Absent) => &self.runs,
            (Samples::One, StrokeDepth::Present) => self
                .runs_stroke_depth
                .as_ref()
                .expect("BUG: one-sample stroke-depth run pipelines ensured before pass"),
            (Samples::Four, depth) => &self.four_sample_for(depth).runs,
        }
    }

    /// Ensures the run pipelines for `(samples, stroke_depth)` exist.
    pub(crate) fn ensure_runs_for(
        &mut self,
        device: &wgpu::Device,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) {
        match (samples, stroke_depth) {
            (Samples::One, StrokeDepth::Absent) => {}
            (Samples::One, StrokeDepth::Present) => {
                if self.runs_stroke_depth.is_none() {
                    let gpu = self.source.on_frame(device, &self.mid_frame_builds);
                    self.runs_stroke_depth = Some(RunPipelines::new(
                        gpu,
                        self.surface_format,
                        &self.run_layouts,
                        &self.textures,
                        Samples::One,
                        StrokeDepth::Present,
                    ));
                }
            }
            (Samples::Four, depth) => self.ensure_four_sample_for(device, depth),
        }
    }

    /// The four-sample pipelines for `stroke_depth`.
    ///
    /// # Panics
    ///
    /// Before [`Self::ensure_four_sample_for`].
    pub(crate) fn four_sample_for(&self, stroke_depth: StrokeDepth) -> &FourSamplePipelines {
        self.four_sample[stroke_depth.index()]
            .as_ref()
            .expect("BUG: a four-sample pass opens after PipelineSet::ensure_four_sample_for")
    }

    /// Builds the four-sample run pipelines and seeding draw for `stroke_depth`
    /// the first time a frame opens such a pass before the warm-up reaches them.
    pub(crate) fn ensure_four_sample_for(
        &mut self,
        device: &wgpu::Device,
        stroke_depth: StrokeDepth,
    ) {
        let slot = stroke_depth.index();
        if self.four_sample[slot].is_some() {
            return;
        }
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.four_sample[slot] = Some(FourSamplePipelines::new(
            gpu,
            self.surface_format,
            &self.run_layouts,
            &self.textures,
            stroke_depth,
        ));
    }

    /// The tessellated shape pipeline of `key` at `samples` and `depth`, built
    /// the first time a frame draws with a key the warm-up has not reached.
    pub(crate) fn shape_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: PipelineKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.shape_cache.get_or_create(gpu, key, samples, depth)
    }

    /// The instanced shape pipeline of `key` at `samples` and `depth` for
    /// GPU-resident path meshes (ADR-0466 §2, ADR-0481 §4).
    pub(crate) fn resident_shape_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: PipelineKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.resident_shape_cache
            .get_or_create(gpu, key, samples, depth)
    }

    /// The pipeline that draws path fills as tiles under `key` at `samples`
    /// and `depth` (ADR-0512).
    pub(crate) fn path_tile_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: PipelineKey,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.path_tile_cache.get_or_create(gpu, key, samples, depth)
    }

    /// Ensures the shape pipeline that isolates source and coverage, with or
    /// without single-coverage `Depth16Unorm`.
    pub(crate) fn ensure_shape_isolation(
        &mut self,
        device: &wgpu::Device,
        stroke_depth: StrokeDepth,
    ) {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.shape_cache.ensure_isolation(gpu, stroke_depth);
    }

    /// Ensures the instanced resident-path shape pipeline that isolates source
    /// and coverage, with or without single-coverage `Depth16Unorm`.
    pub(crate) fn ensure_resident_shape_isolation(
        &mut self,
        device: &wgpu::Device,
        stroke_depth: StrokeDepth,
    ) {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.resident_shape_cache
            .ensure_isolation(gpu, stroke_depth);
    }

    /// Ensures the gradient pipeline of `(kind, mode)` at `samples` and `depth`,
    /// read back with `self.gradients.get`.
    pub(crate) fn ensure_gradient(
        &mut self,
        device: &wgpu::Device,
        kind: crate::pipelines::effects::GradientKind,
        mode: BlendMode,
        samples: Samples,
        depth: PassDepth,
    ) {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.gradients.ensure(gpu, kind, mode, samples, depth);
    }

    /// Ensures the gradient pipeline of `kind` that isolates source and
    /// coverage, with or without single-coverage `Depth16Unorm`.
    pub(crate) fn ensure_gradient_isolation(
        &mut self,
        device: &wgpu::Device,
        kind: crate::pipelines::effects::GradientKind,
        stroke_depth: StrokeDepth,
    ) {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.gradients.ensure_isolation(gpu, kind, stroke_depth);
    }

    /// The image-shader and fragment-program pipelines with the device a
    /// frame builds one through, or `None` where the device's limits rule
    /// them out.
    pub(crate) fn fragment_programs_on<'a>(
        &'a mut self,
        device: &'a wgpu::Device,
    ) -> Option<(
        PipelineDevice<'a>,
        &'a mut crate::pipelines::fragment_program::FragmentProgramPipelines,
    )> {
        self.ensure_fragment_programs(device)?;
        let Self {
            fragment_programs,
            source,
            mid_frame_builds,
            ..
        } = self;
        Some((
            source.on_frame(device, mid_frame_builds),
            fragment_programs.as_mut()?,
        ))
    }

    /// Ensure the pipeline that composites a texture as `key` says is cached.
    ///
    /// Separate from [`Self::texture_composite_for`] so replay flushes can
    /// split `&mut self` (creation) from `&self` (borrowing
    /// `texture_bind_group_layout` alongside the pipeline).
    pub(crate) fn ensure_texture_composite(
        &mut self,
        device: &wgpu::Device,
        key: TextureCompositeKey,
    ) {
        if key.is_run_pipeline() {
            self.ensure_runs_for(device, key.samples, key.stroke_depth);
            return;
        }
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        self.textures
            .ensure_composite(gpu, self.surface_format, key);
    }

    /// The pipeline that composites a texture as `key` says.
    ///
    /// # Panics
    ///
    /// Panics before [`Self::ensure_texture_composite`] has been called for `key`.
    pub(crate) fn texture_composite_for(&self, key: TextureCompositeKey) -> &wgpu::RenderPipeline {
        if key.is_run_pipeline() {
            return &self.runs(key.samples, key.stroke_depth).texture;
        }
        self.textures.composite_for(key).unwrap_or_else(|| {
            panic!(
                "BUG: texture_composite_for: no cached pipeline for {key:?}; \
                 call ensure_texture_composite first"
            )
        })
    }

    pub(crate) fn filtered_texture_composite(
        &mut self,
        device: &wgpu::Device,
        mode: BlendMode,
        route: TexelRoute,
    ) -> &wgpu::RenderPipeline {
        let gpu = self.source.on_frame(device, &self.mid_frame_builds);
        let layouts = TextureLayouts {
            viewport: self.shape_cache.viewport_bind_group_layout(),
            texture: &self.texture_bind_group_layout,
            clip_table: &self.clip_table_bind_group_layout,
            image_filter: &self.image_filter_layout,
        };
        self.textures
            .filtered_composite(gpu, self.surface_format, layouts, mode, route)
    }

    /// The set for `surface_format`, built one pipeline after another on the calling thread.
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        Self::on_threads(gpu, surface_format, Builders::ALONE)
            .expect("BUG: nothing stops a set the calling thread builds alone")
    }

    /// The set for `surface_format`, its pipelines built side by side by `builders`; `None` when
    /// they were stopped before the last had started.
    pub(crate) fn on_threads(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        builders: Builders<'_>,
    ) -> Option<Self> {
        let device = gpu.device();
        let mut shape_cache = PipelineVariants::new(
            device,
            crate::shaders::SHAPE,
            surface_format,
            create_viewport_bind_group_layout(device),
        );
        let resident_shape_cache = PipelineVariants::new_instanced(
            device,
            crate::shaders::SHAPE_INSTANCED,
            surface_format,
            shape_cache.viewport_bind_group_layout().clone(),
            shape_cache.clip_bind_group_layout().clone(),
        );
        let path_tile_cache = PipelineVariants::new_tiles(
            device,
            crate::shaders::PATH_TILES,
            surface_format,
            shape_cache.viewport_bind_group_layout().clone(),
            shape_cache.clip_bind_group_layout().clone(),
        );

        let clip_table_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Segment Clip Table Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
                        ),
                    },
                    count: None,
                }],
            });
        // Group 1 of the clipped shape layout is an empty group, not a hole,
        // preventing stale D3D12 root-parameter bindings after a 3-group glyph run.
        let shape_group_one_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Clipped Shape Group One (empty)"),
                entries: &[],
            });
        let shape_group_one = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Clipped Shape Group One (empty)"),
            layout: &shape_group_one_layout,
            entries: &[],
        });
        let glyph_atlas_bind_group_layout = create_glyph_atlas_bind_group_layout(device);
        let glyph_gradient_bind_group_layout = create_glyph_gradient_bind_group_layout(device);
        let gradient_bind_group_layout =
            crate::pipelines::effects::create_gradient_bind_group_layout(device);

        let viewport = shape_cache.viewport_bind_group_layout();
        let layout = |label, groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<_> = groups.iter().copied().map(Some).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        };
        let run_layouts = RunLayouts {
            shape: layout("Instanced Shape Pipeline Layout", &[viewport]),
            shape_clipped: layout(
                "Instanced Shape Clipped Pipeline Layout",
                &[
                    viewport,
                    &shape_group_one_layout,
                    &clip_table_bind_group_layout,
                ],
            ),
            glyph: layout(
                "Instanced Glyph Pipeline Layout",
                &[viewport, &glyph_atlas_bind_group_layout],
            ),
            glyph_clipped: layout(
                "Instanced Glyph Clipped Pipeline Layout",
                &[
                    viewport,
                    &glyph_atlas_bind_group_layout,
                    &clip_table_bind_group_layout,
                ],
            ),
            glyph_gradient: layout(
                "Instanced Glyph Gradient Pipeline Layout",
                &[
                    viewport,
                    &glyph_gradient_bind_group_layout,
                    &clip_table_bind_group_layout,
                ],
            ),
        };
        let linear_gradient_z_layout = layout(
            "Linear Gradient Early-Z Pipeline Layout",
            &[viewport, &gradient_bind_group_layout],
        );
        let (
            textures,
            TextureBasePipelines {
                texture_bind_group_layout,
                image_filter_layout,
            },
        ) = TextureCompositePipelines::new(gpu, viewport, &clip_table_bind_group_layout);
        let mut gradients = GradientPipelines::without_pipelines(
            device,
            surface_format,
            viewport,
            &gradient_bind_group_layout,
            &clip_table_bind_group_layout,
        );

        let built = BuildPool::scope(builders, |pool| {
            // The longest to compile are asked for first, so that none of them is left for the
            // end with the other threads idle.
            let gradients = GradientKind::ALL.map(|kind| {
                let gradients = &gradients;
                pool.start(move || gradients.build_first(gpu, kind))
            });
            let runs = RunPipelines::start(
                pool,
                gpu,
                surface_format,
                &run_layouts,
                &textures,
                Samples::One,
                StrokeDepth::Absent,
            );
            let shapes = pool.start(|| shape_cache.build_first(gpu));
            // An early-Z pass draws at one sample only (ADR-0454 §1).
            let early_z = |layout, blend, spec: QuadPipelineSpec<'static>, depth| {
                pool.start(move || {
                    create_unit_quad_pipeline(
                        gpu,
                        layout,
                        &blended_target(surface_format, blend),
                        spec,
                        Samples::One,
                        Some(depth),
                    )
                })
            };
            let linear_gradient_unclipped_z = early_z(
                &linear_gradient_z_layout,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Linear Gradient Unclipped Early-Z Shader",
                    pipeline_label: "Linear Gradient Unclipped Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::LINEAR_GRADIENT_UNCLIPPED),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::effects::LinearGradientInstance::layout(),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_glyph_clipped_z = early_z(
                &run_layouts.glyph_clipped,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Instanced Glyph Compact Clipped Early-Z Shader",
                    pipeline_label: "Instanced Glyph Compact Clipped Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::GLYPH_COMPACT_Z_CLIPPED),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactGlyphInstance::layout(),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_glyph_unclipped_z = early_z(
                &run_layouts.glyph,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Instanced Glyph Compact Early-Z Shader",
                    pipeline_label: "Instanced Glyph Compact Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::GLYPH_COMPACT_Z),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactGlyphInstance::layout(),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_rrect_clipped_z = early_z(
                &run_layouts.shape_clipped,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Instanced Rounded Rect Clipped Early-Z Shader",
                    pipeline_label: "Instanced Rounded Rect Clipped Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::RECT_ROUNDED_Z_CLIPPED),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactRoundedRectInstance::layout(
                    ),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_rrect_unclipped_z = early_z(
                &run_layouts.shape,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Instanced Rounded Rect Early-Z Shader",
                    pipeline_label: "Instanced Rounded Rect Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::RECT_ROUNDED_Z),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactRoundedRectInstance::layout(
                    ),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_circle_unclipped_z = early_z(
                &run_layouts.shape,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Instanced Circle Compact Early-Z Shader",
                    pipeline_label: "Instanced Circle Compact Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::CIRCLE_COMPACT_Z),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactCircleInstance::layout(),
                    constants: &[],
                },
                translucent_depth_test(),
            );
            let instanced_rect_opaque_z = early_z(
                &run_layouts.shape,
                wgpu::BlendState::REPLACE,
                QuadPipelineSpec {
                    shader_label: "Instanced Rect Opaque Early-Z Shader",
                    pipeline_label: "Instanced Rect Opaque Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::RECT_OPAQUE_Z),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::CompactOpaqueRectInstance::layout(),
                    constants: &[],
                },
                opaque_depth_write(),
            );
            // The run pipeline of the shadow is of the same shader. Last, so that Direct3D 12
            // finds it compiled (`wgpu-hal` keeps what a device compiled) and not on its way.
            let shadow_z = early_z(
                &run_layouts.shape,
                wgpu::BlendState::ALPHA_BLENDING,
                QuadPipelineSpec {
                    shader_label: "Shadow Early-Z Shader",
                    pipeline_label: "Shadow Early-Z Pipeline",
                    shader_source: Cow::Borrowed(crate::shaders::SHADOW),
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::ShadowInstance::layout(),
                    constants: &[],
                },
                translucent_depth_test(),
            );

            let [linear, radial, sweep] = gradients;
            Some(FirstPipelines {
                gradients: [linear.wait()?, radial.wait()?, sweep.wait()?],
                runs: runs()?,
                shapes: shapes.wait()?,
                linear_gradient_unclipped_z: linear_gradient_unclipped_z.wait()?,
                instanced_glyph_clipped_z: instanced_glyph_clipped_z.wait()?,
                instanced_glyph_unclipped_z: instanced_glyph_unclipped_z.wait()?,
                instanced_rrect_clipped_z: instanced_rrect_clipped_z.wait()?,
                instanced_rrect_unclipped_z: instanced_rrect_unclipped_z.wait()?,
                instanced_circle_unclipped_z: instanced_circle_unclipped_z.wait()?,
                instanced_rect_opaque_z: instanced_rect_opaque_z.wait()?,
                shadow_z: shadow_z.wait()?,
            })
        })?;
        shape_cache.hold_first(built.shapes);
        for (kind, pipeline) in GradientKind::ALL.into_iter().zip(built.gradients) {
            gradients.hold_first(kind, pipeline);
        }

        Some(Self {
            shape_cache,
            resident_shape_cache,
            path_tile_cache,
            runs: built.runs,
            runs_stroke_depth: None,
            four_sample: [None, None],
            run_layouts,
            instanced_rect_opaque_z: built.instanced_rect_opaque_z,
            instanced_rrect_unclipped_z: built.instanced_rrect_unclipped_z,
            instanced_rrect_clipped_z: built.instanced_rrect_clipped_z,
            instanced_circle_unclipped_z: built.instanced_circle_unclipped_z,
            instanced_glyph_unclipped_z: built.instanced_glyph_unclipped_z,
            instanced_glyph_clipped_z: built.instanced_glyph_clipped_z,
            gradients,
            linear_gradient_unclipped_z: built.linear_gradient_unclipped_z,
            shadow_z: built.shadow_z,
            texture_bind_group_layout,
            glyph_atlas_bind_group_layout,
            gradient_bind_group_layout,
            glyph_gradient_bind_group_layout,
            clip_table_bind_group_layout,
            shape_group_one,
            image_filter_layout,
            filters: None,
            textures,
            fragment_programs: None,
            programs: Programs::default(),
            scene3d: None,
            portable_coverage: None,
            external_yuv: [[None, None], [None, None]],
            glyph_gradient: [[None, None], [None, None]],
            path_shadow: None,
            background_clear: None,
            clip_mask: crate::replay::clip_mask::ClipMaskPipeline::default(),
            surface_format,
            source: gpu.owned_source(),
            mid_frame_builds: BuildCount::default(),
            deferred_complete: false,
        })
    }
}

/// The pipelines [`PipelineSet::on_threads`] builds side by side, before the set holds them.
struct FirstPipelines {
    gradients: [wgpu::RenderPipeline; 3],
    runs: RunPipelines,
    shapes: [wgpu::RenderPipeline; 2],
    linear_gradient_unclipped_z: wgpu::RenderPipeline,
    instanced_glyph_clipped_z: wgpu::RenderPipeline,
    instanced_glyph_unclipped_z: wgpu::RenderPipeline,
    instanced_rrect_clipped_z: wgpu::RenderPipeline,
    instanced_rrect_unclipped_z: wgpu::RenderPipeline,
    instanced_circle_unclipped_z: wgpu::RenderPipeline,
    instanced_rect_opaque_z: wgpu::RenderPipeline,
    shadow_z: wgpu::RenderPipeline,
}

fn create_viewport_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Viewport Bind Group Layout"),
        entries: &[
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
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            },
        ],
    })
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

fn create_glyph_atlas_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Glyph Atlas Bind Group Layout"),
        entries: &glyph_atlas_entries(),
    })
}

/// The glyph atlas and, at binding 4, the gradient stops: one group, since a
/// device may bind no more than the viewport, one group more and the clip
/// table (ADR-0509 §5). The vertex stage reads a gradient's header.
fn create_glyph_gradient_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let [mask, color, sampler, coverage] = glyph_atlas_entries();
    let stops = wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: texture_binding(false),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Glyph Atlas And Gradient Stops Bind Group Layout"),
        entries: &[mask, color, sampler, coverage, stops],
    })
}
