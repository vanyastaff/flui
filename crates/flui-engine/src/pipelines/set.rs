//! Device-scoped pipeline collection for `FramePainter`.
//!
//! [`PipelineSet`] owns the named instanced and filter `wgpu::RenderPipeline`s
//! built eagerly in [`PipelineSet::new`] alongside the keyed sub-caches:
//! - [`PipelineVariants`] (tessellated shapes + shared viewport bind-group layout)
//! - [`GradientPipelines`] (linear, radial, and sweep gradients per blend mode)
//! - [`TextureCompositePipelines`] (premultiplied offscreen composites, filtered decoded images, and image isolation)
//! - [`ClipMaskPipeline`](crate::replay::clip_mask::ClipMaskPipeline), [`PathShadowPipeline`](crate::replay::path_shadow::PathShadowPipeline), [`PortableCoveragePipeline`](crate::replay::portable_coverage::PortableCoveragePipeline)
//! - [`FragmentProgramPipelines`](crate::pipelines::fragment_program::FragmentProgramPipelines) and [`Scene3dPipelines`](crate::scene3d::Scene3dPipelines)
//!
//! Background warm-up enumeration and absorption live in
//! [`super::deferred`], multi-format selection in [`super::library::PipelineLibrary`],
//! unit-quad instanced constructors in [`super::unit_quad`], and texture
//! composite caches in [`super::textures`].
//!
//! ## Viewport bind-group layout identity
//!
//! [`PipelineVariants`] owns one
//! viewport `BindGroupLayout` per set, exposed via
//! [`PipelineSet::viewport_bind_group_layout`]. Every pipeline in a set binds
//! that shared layout at group 0, and every set in a [`super::library::PipelineLibrary`]
//! declares identical entries so `GpuReplay`'s viewport and glyph-atlas bind
//! groups remain valid across format switches (WebGPU group equivalence).

use std::cell::Cell;

use flui_painting::paint::BlendMode;

use crate::{
    filters::{
        advanced_blend::AdvancedBlendPipeline, blur::BlurPipeline,
        color_matrix::ColorMatrixPipeline, gamma::GammaPipeline, lut::LutPipeline,
        mode::ModePipeline, morphology::MorphologyPipeline, pass::FilterSamplers,
        resample::ResamplePipeline,
    },
    pipelines::{
        PipelineDevice,
        effects::GradientPipelines,
        textures::{TextureBasePipelines, TextureCompositePipelines, TextureLayouts},
        unit_quad::{
            QuadPipelineSpec, create_unit_quad_pipeline, create_unit_quad_pipeline_with_depth,
            opaque_depth_write, translucent_depth_test,
        },
        variants::PipelineVariants,
    },
};

/// Device-scoped collection of `wgpu::RenderPipeline`s for one target texture format.
#[derive(Clone)]
pub(crate) struct PipelineSet {
    pub(super) shape_cache: PipelineVariants,

    pub(crate) instanced_rect: wgpu::RenderPipeline,
    pub(crate) instanced_rect_unclipped: wgpu::RenderPipeline,
    pub(crate) instanced_elliptical_rect: wgpu::RenderPipeline,
    pub(crate) instanced_rect_opaque_z: wgpu::RenderPipeline,
    pub(crate) instanced_rrect_unclipped_z: wgpu::RenderPipeline,
    pub(crate) instanced_rrect_clipped_z: wgpu::RenderPipeline,

    pub(crate) instanced_circle: wgpu::RenderPipeline,
    pub(crate) instanced_circle_unclipped: wgpu::RenderPipeline,
    pub(crate) instanced_circle_unclipped_z: wgpu::RenderPipeline,

    pub(crate) instanced_arc: wgpu::RenderPipeline,

    pub(crate) instanced_texture: wgpu::RenderPipeline,
    pub(crate) instanced_texture_premul: wgpu::RenderPipeline,

    pub(crate) instanced_glyph: wgpu::RenderPipeline,
    pub(crate) instanced_glyph_unclipped: wgpu::RenderPipeline,
    pub(crate) instanced_glyph_unclipped_z: wgpu::RenderPipeline,
    pub(crate) instanced_glyph_clipped_z: wgpu::RenderPipeline,

    pub(crate) gradients: GradientPipelines,
    pub(crate) linear_gradient_unclipped_z: wgpu::RenderPipeline,

    pub(crate) shadow: wgpu::RenderPipeline,
    pub(crate) shadow_z: wgpu::RenderPipeline,

    pub(crate) texture_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) glyph_atlas_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) gradient_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) clip_table_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) shape_group_one: wgpu::BindGroup,
    pub(crate) image_filter_layout: wgpu::BindGroupLayout,

    pub(crate) advanced_blend: AdvancedBlendPipeline,
    pub(crate) color_matrix: ColorMatrixPipeline,
    pub(crate) morphology: MorphologyPipeline,
    pub(crate) resample: ResamplePipeline,
    pub(crate) mode: ModePipeline,
    pub(crate) gamma: GammaPipeline,
    pub(crate) blur: BlurPipeline,
    pub(crate) lut: LutPipeline,

    pub(super) textures: TextureCompositePipelines,
    pub(crate) fragment_programs:
        Option<crate::pipelines::fragment_program::FragmentProgramPipelines>,
    pub(crate) scene3d: Option<crate::scene3d::Scene3dPipelines>,
    pub(super) portable_coverage:
        Option<crate::replay::portable_coverage::PortableCoveragePipeline>,
    /// The two-plane Y'CbCr pipeline of an external texture (ADR-0444).
    pub(super) external_yuv: Option<crate::pipelines::external_yuv::ExternalYuvPipeline>,
    pub(super) path_shadow: Option<crate::replay::path_shadow::PathShadowPipeline>,
    /// A partial frame's clear of its damage, blending off (ADR-0469 §2).
    pub(super) background_clear: Option<crate::replay::background_clear::BackgroundClearPipeline>,
    pub(super) clip_mask: Option<crate::replay::clip_mask::ClipMaskPipeline>,

    pub(super) surface_format: wgpu::TextureFormat,
    pub(super) driver_cache: Option<wgpu::PipelineCache>,
    pub(super) mid_frame_builds: Cell<u32>,
}

impl PipelineSet {
    /// `device` for a pipeline a frame under way needs now: created through
    /// this set's pipeline cache and counted as that frame's build
    /// (ADR-0420 §1).
    pub(crate) fn frame_device<'a>(&'a self, device: &'a wgpu::Device) -> PipelineDevice<'a> {
        PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds)
    }

    /// The set for `surface_format`, built by the frame that draws with it:
    /// every pipeline of it counts as that frame's build.
    pub(crate) fn on_frame(
        device: &wgpu::Device,
        cache: Option<&wgpu::PipelineCache>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let built = Cell::new(0);
        let set = Self::new(
            PipelineDevice::on_frame(device, cache, &built),
            surface_format,
        );
        set.mid_frame_builds.set(built.get());
        set
    }

    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.mid_frame_builds.replace(0)
    }

    pub(crate) fn clip_mask(&self) -> Option<&crate::replay::clip_mask::ClipMaskPipeline> {
        self.clip_mask.as_ref()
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

    pub(crate) fn ensure_fragment_programs(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<&mut crate::pipelines::fragment_program::FragmentProgramPipelines> {
        if self.fragment_programs.is_none()
            && device.limits().max_bind_groups >= 3
            && device.limits().max_uniform_buffers_per_shader_stage >= 3
        {
            self.fragment_programs = Some(
                crate::pipelines::fragment_program::FragmentProgramPipelines::new(
                    PipelineDevice::on_frame(
                        device,
                        self.driver_cache.as_ref(),
                        &self.mid_frame_builds,
                    ),
                    self.surface_format,
                    self.shape_cache.viewport_bind_group_layout(),
                    &self.clip_table_bind_group_layout,
                ),
            );
        }
        self.fragment_programs.as_mut()
    }

    /// Builds `program`'s `SrcOver` pipeline ahead of the frame that draws
    /// with it, so that frame builds none (ADR-0420 §1).
    pub(crate) fn precompile(
        &mut self,
        device: &wgpu::Device,
        program: &flui_painting::paint::FragmentProgram,
    ) -> crate::error::Result<()> {
        let limits = device.limits();
        let Self {
            fragment_programs,
            driver_cache,
            shape_cache,
            clip_table_bind_group_layout,
            surface_format,
            ..
        } = self;
        let gpu = PipelineDevice::ahead(device, driver_cache.as_ref());
        if fragment_programs.is_none()
            && limits.max_bind_groups >= 3
            && limits.max_uniform_buffers_per_shader_stage >= 3
        {
            *fragment_programs = Some(
                crate::pipelines::fragment_program::FragmentProgramPipelines::new(
                    gpu,
                    *surface_format,
                    shape_cache.viewport_bind_group_layout(),
                    clip_table_bind_group_layout,
                ),
            );
        }
        let Some(programs) = fragment_programs.as_mut() else {
            return Err(crate::error::Error::InvalidFragmentShader {
                label: program.label().to_owned(),
                reason: "fragment program pipelines unavailable for target format".to_owned(),
            });
        };
        programs.ensure_fragment_program(
            gpu,
            program,
            BlendMode::SrcOver,
            crate::pipelines::fragment_program::ProgramGeometry::Quad,
        )?;
        Ok(())
    }

    pub(crate) fn ensure_scene3d(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<&crate::scene3d::Scene3dPipelines> {
        if self.scene3d.is_none()
            && device.limits().max_bind_groups >= 2
            && device.limits().max_sampled_textures_per_shader_stage >= 4
            && device.limits().max_color_attachments >= 2
        {
            self.scene3d = crate::scene3d::Scene3dPipelines::try_new(
                PipelineDevice::on_frame(
                    device,
                    self.driver_cache.as_ref(),
                    &self.mid_frame_builds,
                ),
                self.surface_format,
            );
        }
        self.scene3d.as_ref()
    }

    pub(crate) fn image_isolation(
        &mut self,
        device: &wgpu::Device,
        filtered: bool,
    ) -> &(wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        let layouts = TextureLayouts {
            viewport: self.shape_cache.viewport_bind_group_layout(),
            texture: &self.texture_bind_group_layout,
            clip_table: &self.clip_table_bind_group_layout,
            image_filter: &self.image_filter_layout,
        };
        self.textures
            .image_isolation(gpu, self.surface_format, layouts, filtered)
    }

    pub(crate) fn portable_coverage(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::portable_coverage::PortableCoveragePipeline {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        let format = self.surface_format;
        self.portable_coverage.get_or_insert_with(|| {
            crate::replay::portable_coverage::PortableCoveragePipeline::new(gpu, format)
        })
    }

    /// The Y'CbCr pipeline of an external texture, built the first time a
    /// frame draws one the warm-up has not reached.
    pub(crate) fn external_yuv(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::pipelines::external_yuv::ExternalYuvPipeline {
        let Self {
            external_yuv,
            shape_cache,
            clip_table_bind_group_layout,
            driver_cache,
            mid_frame_builds,
            surface_format,
            ..
        } = self;
        external_yuv.get_or_insert_with(|| {
            crate::pipelines::external_yuv::ExternalYuvPipeline::new(
                PipelineDevice::on_frame(device, driver_cache.as_ref(), mid_frame_builds),
                *surface_format,
                shape_cache.viewport_bind_group_layout(),
                clip_table_bind_group_layout,
            )
        })
    }

    /// The Y'CbCr pipeline once [`Self::external_yuv`] has built it.
    pub(crate) fn external_yuv_built(
        &self,
    ) -> Option<&crate::pipelines::external_yuv::ExternalYuvPipeline> {
        self.external_yuv.as_ref()
    }

    /// The path shadow's pipelines, built the first time a frame draws one
    /// the warm-up has not reached.
    pub(crate) fn path_shadow(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::path_shadow::PathShadowPipeline {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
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
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        let format = self.surface_format;
        self.background_clear.get_or_insert_with(|| {
            crate::replay::background_clear::BackgroundClearPipeline::new(gpu, format)
        })
    }

    /// The tessellated shape pipeline of `key`, built the first time a frame
    /// draws with a key the warm-up has not reached.
    pub(crate) fn shape_pipeline(
        &mut self,
        device: &wgpu::Device,
        key: crate::pipelines::variants::PipelineKey,
    ) -> &wgpu::RenderPipeline {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        self.shape_cache.get_or_create(gpu, key)
    }

    /// Ensures the shape pipeline that isolates source and coverage for `key`.
    pub(crate) fn ensure_shape_isolation(
        &mut self,
        device: &wgpu::Device,
        key: crate::pipelines::variants::PipelineKey,
    ) {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        self.shape_cache.ensure_isolation(gpu, key);
    }

    /// Ensures the gradient pipeline of `(kind, mode)`, read back with
    /// `self.gradients.get`.
    pub(crate) fn ensure_gradient(
        &mut self,
        device: &wgpu::Device,
        kind: crate::pipelines::effects::GradientKind,
        mode: BlendMode,
    ) {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        self.gradients.ensure(gpu, kind, mode);
    }

    /// Ensures the gradient pipeline of `kind` that isolates source and
    /// coverage.
    pub(crate) fn ensure_gradient_isolation(
        &mut self,
        device: &wgpu::Device,
        kind: crate::pipelines::effects::GradientKind,
    ) {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        self.gradients.ensure_isolation(gpu, kind);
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
            driver_cache,
            mid_frame_builds,
            ..
        } = self;
        Some((
            PipelineDevice::on_frame(device, driver_cache.as_ref(), mid_frame_builds),
            fragment_programs.as_mut()?,
        ))
    }

    /// Ensure the premultiplied composite pipeline for `mode` is cached.
    ///
    /// Separate from [`Self::texture_composite_for`] so replay flushes can
    /// split `&mut self` (creation) from `&self` (borrowing
    /// `texture_bind_group_layout` alongside the pipeline).
    pub(crate) fn ensure_texture_composite(&mut self, device: &wgpu::Device, mode: BlendMode) {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        self.textures
            .ensure_composite(gpu, self.surface_format, mode);
    }

    /// Return the premultiplied composite pipeline for `mode`.
    ///
    /// # Panics
    ///
    /// Panics if `mode != BlendMode::SrcOver` and
    /// [`Self::ensure_texture_composite`] has not been called for `mode`.
    pub(crate) fn texture_composite_for(&self, mode: BlendMode) -> &wgpu::RenderPipeline {
        if mode == BlendMode::SrcOver {
            return &self.instanced_texture_premul;
        }
        self.textures.composite_for(mode).unwrap_or_else(|| {
            panic!(
                "BUG: texture_composite_for: no cached pipeline for {mode:?}; \
                 call ensure_texture_composite first"
            )
        })
    }

    pub(crate) fn filtered_texture_composite(
        &mut self,
        device: &wgpu::Device,
        mode: BlendMode,
    ) -> &wgpu::RenderPipeline {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        let layouts = TextureLayouts {
            viewport: self.shape_cache.viewport_bind_group_layout(),
            texture: &self.texture_bind_group_layout,
            clip_table: &self.clip_table_bind_group_layout,
            image_filter: &self.image_filter_layout,
        };
        self.textures
            .filtered_composite(gpu, self.surface_format, layouts, mode)
    }

    /// Construct the full pipeline set for `surface_format`.
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device();
        let shape_cache = PipelineVariants::new(
            gpu,
            crate::shaders::SHAPE,
            surface_format,
            create_viewport_bind_group_layout(device),
        );

        let clip_table_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Segment Clip Table Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(
                            crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
                        ),
                    },
                    count: None,
                }],
            });

        let instanced_shape_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Shape Pipeline Layout"),
                bind_group_layouts: &[Some(shape_cache.viewport_bind_group_layout())],
                immediate_size: 0,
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
        let instanced_shape_clipped_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Shape Clipped Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&shape_group_one_layout),
                    Some(&clip_table_bind_group_layout),
                ],
                immediate_size: 0,
            });

        let instanced_rect = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_clipped_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Rect Shader",
                pipeline_label: "Instanced Rect Pipeline",
                shader_source: crate::shaders::RECT_INSTANCED,
                instance_layout: crate::record::instancing::RectInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_rect_unclipped = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Rect Unclipped Shader",
                pipeline_label: "Instanced Rect Unclipped Pipeline",
                shader_source: crate::shaders::RECT_INSTANCED_UNCLIPPED,
                instance_layout: crate::record::instancing::RectInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_elliptical_rect = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_clipped_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Elliptical Rect Shader",
                pipeline_label: "Instanced Elliptical Rect Pipeline",
                shader_source: crate::shaders::RECT_ELLIPTICAL,
                instance_layout: crate::record::instancing::EllipticalRectInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_rect_opaque_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Rect Opaque Early-Z Shader",
                pipeline_label: "Instanced Rect Opaque Early-Z Pipeline",
                shader_source: crate::shaders::RECT_OPAQUE_Z,
                instance_layout: crate::record::instancing::CompactOpaqueRectInstance::layout(),
                blend: wgpu::BlendState::REPLACE,
                constants: &[],
            },
            opaque_depth_write(),
        );
        let instanced_rrect_unclipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Rounded Rect Early-Z Shader",
                pipeline_label: "Instanced Rounded Rect Early-Z Pipeline",
                shader_source: crate::shaders::RECT_ROUNDED_Z,
                instance_layout: crate::record::instancing::CompactRoundedRectInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );
        let instanced_rrect_clipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &instanced_shape_clipped_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Rounded Rect Clipped Early-Z Shader",
                pipeline_label: "Instanced Rounded Rect Clipped Early-Z Pipeline",
                shader_source: crate::shaders::RECT_ROUNDED_Z_CLIPPED,
                instance_layout: crate::record::instancing::CompactRoundedRectInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );
        let instanced_circle = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_clipped_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Circle Shader",
                pipeline_label: "Instanced Circle Pipeline",
                shader_source: crate::shaders::CIRCLE_INSTANCED,
                instance_layout: crate::record::instancing::CircleInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_circle_unclipped = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Circle Unclipped Shader",
                pipeline_label: "Instanced Circle Unclipped Pipeline",
                shader_source: crate::shaders::CIRCLE_INSTANCED_UNCLIPPED,
                instance_layout: crate::record::instancing::CircleInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_circle_unclipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Circle Compact Early-Z Shader",
                pipeline_label: "Instanced Circle Compact Early-Z Pipeline",
                shader_source: crate::shaders::CIRCLE_COMPACT_Z,
                instance_layout: crate::record::instancing::CompactCircleInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );
        let instanced_arc = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &instanced_shape_clipped_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Arc Shader",
                pipeline_label: "Instanced Arc Pipeline",
                shader_source: crate::shaders::ARC_INSTANCED,
                instance_layout: crate::record::instancing::ArcInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );

        let (
            textures,
            TextureBasePipelines {
                texture_bind_group_layout,
                image_filter_layout,
                instanced_texture,
                instanced_texture_premul,
            },
        ) = TextureCompositePipelines::new(
            gpu,
            surface_format,
            shape_cache.viewport_bind_group_layout(),
            &clip_table_bind_group_layout,
        );

        let glyph_atlas_bind_group_layout = create_glyph_atlas_bind_group_layout(device);
        let glyph_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Glyph Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&glyph_atlas_bind_group_layout),
                ],
                immediate_size: 0,
            });
        let glyph_clipped_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Glyph Clipped Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&glyph_atlas_bind_group_layout),
                    Some(&clip_table_bind_group_layout),
                ],
                immediate_size: 0,
            });
        let instanced_glyph = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &glyph_clipped_pipeline_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Glyph Shader",
                pipeline_label: "Instanced Glyph Pipeline",
                shader_source: crate::shaders::GLYPH_INSTANCED,
                instance_layout: crate::record::instancing::GlyphInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_glyph_unclipped = create_unit_quad_pipeline(
            gpu,
            surface_format,
            &glyph_pipeline_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Glyph Unclipped Shader",
                pipeline_label: "Instanced Glyph Unclipped Pipeline",
                shader_source: crate::shaders::GLYPH_INSTANCED_UNCLIPPED,
                instance_layout: crate::record::instancing::GlyphInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
        );
        let instanced_glyph_unclipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &glyph_pipeline_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Glyph Compact Early-Z Shader",
                pipeline_label: "Instanced Glyph Compact Early-Z Pipeline",
                shader_source: crate::shaders::GLYPH_COMPACT_Z,
                instance_layout: crate::record::instancing::CompactGlyphInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );
        let instanced_glyph_clipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &glyph_clipped_pipeline_layout,
            &QuadPipelineSpec {
                shader_label: "Instanced Glyph Compact Clipped Early-Z Shader",
                pipeline_label: "Instanced Glyph Compact Clipped Early-Z Pipeline",
                shader_source: crate::shaders::GLYPH_COMPACT_Z_CLIPPED,
                instance_layout: crate::record::instancing::CompactGlyphInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );

        let gradient_bind_group_layout =
            crate::pipelines::effects::create_gradient_bind_group_layout(device);
        let gradients = GradientPipelines::new(
            gpu,
            surface_format,
            shape_cache.viewport_bind_group_layout(),
            &gradient_bind_group_layout,
            &clip_table_bind_group_layout,
        );
        let linear_gradient_z_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Linear Gradient Early-Z Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&gradient_bind_group_layout),
                ],
                immediate_size: 0,
            });
        let linear_gradient_unclipped_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &linear_gradient_z_layout,
            &QuadPipelineSpec {
                shader_label: "Linear Gradient Unclipped Early-Z Shader",
                pipeline_label: "Linear Gradient Unclipped Early-Z Pipeline",
                shader_source: crate::shaders::LINEAR_GRADIENT_UNCLIPPED,
                instance_layout: crate::record::effects::LinearGradientInstance::layout(),
                blend: crate::pipelines::variants::blend_state_for(BlendMode::SrcOver),
                constants: &[],
            },
            translucent_depth_test(),
        );

        let shadow = crate::pipelines::effects::create_shadow_pipeline(
            gpu,
            surface_format,
            shape_cache.viewport_bind_group_layout(),
        );
        let shadow_z = create_unit_quad_pipeline_with_depth(
            gpu,
            surface_format,
            &instanced_shape_layout,
            &QuadPipelineSpec {
                shader_label: "Shadow Early-Z Shader",
                pipeline_label: "Shadow Early-Z Pipeline",
                shader_source: crate::shaders::SHADOW,
                instance_layout: crate::record::instancing::ShadowInstance::layout(),
                blend: wgpu::BlendState::ALPHA_BLENDING,
                constants: &[],
            },
            translucent_depth_test(),
        );

        let filter_samplers = FilterSamplers::new(device);
        let advanced_blend = AdvancedBlendPipeline::new(
            gpu,
            surface_format,
            shape_cache.viewport_bind_group_layout(),
            &filter_samplers,
        );
        let color_matrix = ColorMatrixPipeline::new(gpu, surface_format, &filter_samplers);
        let morphology = MorphologyPipeline::new(gpu, surface_format, &filter_samplers);
        let resample = ResamplePipeline::new(gpu, surface_format, &filter_samplers);
        let blur = BlurPipeline::new(gpu, surface_format, &filter_samplers);
        let mode = ModePipeline::new(gpu, surface_format, &filter_samplers);
        let gamma = GammaPipeline::new(gpu, surface_format, &filter_samplers);
        let lut = LutPipeline::new(gpu, surface_format, &filter_samplers);
        let clip_mask = crate::replay::clip_mask::validate_device_limits(device)
            .is_ok()
            .then(|| crate::replay::clip_mask::ClipMaskPipeline::new(gpu));

        Self {
            shape_cache,
            instanced_rect,
            instanced_rect_unclipped,
            instanced_elliptical_rect,
            instanced_rect_opaque_z,
            instanced_rrect_unclipped_z,
            instanced_rrect_clipped_z,
            instanced_circle,
            instanced_circle_unclipped,
            instanced_circle_unclipped_z,
            instanced_arc,
            instanced_texture,
            instanced_texture_premul,
            instanced_glyph,
            instanced_glyph_unclipped,
            instanced_glyph_unclipped_z,
            instanced_glyph_clipped_z,
            gradients,
            linear_gradient_unclipped_z,
            shadow,
            shadow_z,
            texture_bind_group_layout,
            glyph_atlas_bind_group_layout,
            gradient_bind_group_layout,
            clip_table_bind_group_layout,
            shape_group_one,
            image_filter_layout,
            advanced_blend,
            color_matrix,
            morphology,
            resample,
            mode,
            gamma,
            blur,
            lut,
            textures,
            fragment_programs: None,
            scene3d: None,
            portable_coverage: None,
            external_yuv: None,
            path_shadow: None,
            background_clear: None,
            clip_mask,
            surface_format,
            driver_cache: gpu.owned_cache(),
            mid_frame_builds: Cell::new(0),
        }
    }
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

fn create_glyph_atlas_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let page = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Glyph Atlas Bind Group Layout"),
        entries: &[
            page(0),
            page(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            // The coverage table (`resources::glyph_coverage`), read by
            // `textureLoad` alone.
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}
