//! Device-scoped pipeline collection for `FramePainter`.
//!
//! [`crate::pipelines::set::PipelineSet`] is the single owner of the named
//! instanced and shadow `wgpu::RenderPipeline`s, which [`PipelineSet::new`]
//! builds, and of the keyed caches composed as sub-fields: the
//! shape-pipeline variants ([`crate::pipelines::variants::PipelineVariants`]),
//! the gradient cache ([`crate::pipelines::effects::GradientPipelines`]), the
//! composite, isolation, clip mask, image-shader and 3D pipelines. A keyed
//! pipeline is built by whoever asks for it first: a context's warm-up, which
//! walks [`PipelineSet::deferred`] ahead of the frames (ADR-0420 §2), or the
//! frame that draws with it, counted in the set's one cell
//! ([`PipelineSet::take_pipeline_builds`], ADR-0420 §1).
//!
//! | Pipeline                                 | Field                                   |
//! |------------------------------------------|-----------------------------------------|
//! | tessellated shapes, per `PipelineKey`    | `PipelineSet::shape_cache`              |
//! | instanced rect                           | `PipelineSet::instanced_rect`           |
//! | instanced circle                         | `PipelineSet::instanced_circle`         |
//! | instanced arc                            | `PipelineSet::instanced_arc`            |
//! | instanced texture                        | `PipelineSet::instanced_texture`        |
//! | instanced texture, premultiplied         | `PipelineSet::instanced_texture_premul` |
//! | linear, radial and sweep gradients       | `PipelineSet::gradients` (keyed by kind and blend mode) |
//! | analytical shadow                        | `PipelineSet::shadow`                   |
//! | texture bind-group layout                | `PipelineSet::texture_bind_group_layout`|
//! | gradient bind-group layout               | `PipelineSet::gradient_bind_group_layout` (private) |
//!
//! ## Viewport bind-group layout identity
//!
//! A `BindGroup` binds under a `RenderPipeline` only when its layout is
//! group-equivalent to the pipeline's layout at that index: the same entries
//! (WebGPU's rule, which wgpu applies). Within a set the layout is one
//! object; across the sets of a [`PipelineLibrary`] it is equal by entries,
//! which is what lets the painter keep its viewport and glyph atlas bind groups
//! when it changes target format. The layout is owned by
//! [`crate::pipelines::variants::PipelineVariants`] and exposed via
//! [`PipelineSet::viewport_bind_group_layout`](crate::pipelines::set::PipelineSet::viewport_bind_group_layout),
//! which delegates to
//! [`PipelineVariants::viewport_bind_group_layout`](crate::pipelines::variants::PipelineVariants::viewport_bind_group_layout).
//! All pipelines that bind group 0 (viewport uniform) are constructed in
//! [`PipelineSet::new`](crate::pipelines::set::PipelineSet::new) against that same
//! accessor — ensuring a single shared object. The `viewport_bind_group` on the
//! painter must also be created against this accessor; a layout with other
//! entries causes a wgpu validation error at the first draw.
//!
//! ## Gradient stop bindings
//!
//! `GpuReplay` owns a reusable pool of gradient-stop textures and bind groups
//! built against [`PipelineSet::gradient_bind_group_layout`]
//! (`replay/flush/ordered.rs::prepare_pooled_gradient_bind_group`), keeping
//! `PipelineSet` immutable during replay.

use std::cell::Cell;

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::{
    filters::advanced_blend::AdvancedBlendPipeline,
    filters::blur::BlurPipeline,
    filters::color_matrix::ColorMatrixPipeline,
    filters::gamma::GammaPipeline,
    filters::mode::ModePipeline,
    filters::morphology::MorphologyPipeline,
    filters::resample::ResamplePipeline,
    pipelines::PipelineDevice,
    pipelines::effects::GradientPipelines,
    pipelines::variants::{PipelineVariants, blend_state_for},
    replay::ssaa::SsaaDownsamplePipeline,
    resources::{mipmap::GpuMipmapGenerator, texture_cache::IMAGE_TEXTURE_FORMAT},
};

/// Texels in a row of the gradient stop texture: `GRADIENT_STOP_ROW_TEXELS` in
/// `shaders/gradients/stops.wgsl`. Its 16 KiB rows are a multiple of the 256
/// bytes a texture copy's row needs.
pub(crate) const GRADIENT_STOP_TEXTURE_WIDTH: u32 = 1024;

/// Bytes in a row of the gradient stop texture: `rgba32float` texels.
pub(crate) const GRADIENT_STOP_ROW_BYTES: usize = GRADIENT_STOP_TEXTURE_WIDTH as usize * 16;

/// The rows `stops_bytes` takes in the gradient stop texture, or `None` when
/// they exceed `max_rows`, the device's `max_texture_dimension_2d`.
pub(crate) fn gradient_stop_rows(stops_bytes: usize, max_rows: u32) -> Option<u32> {
    u32::try_from(stops_bytes.div_ceil(GRADIENT_STOP_ROW_BYTES).max(1))
        .ok()
        .filter(|rows| *rows <= max_rows)
}

/// Device-scoped collection of all `wgpu::RenderPipeline`s used by [`crate::painter::FramePainter`].
///
/// Construction: [`PipelineSet::new`] is format-parametric so a single call
/// serves both windowed and offscreen painter paths.
///
/// # Viewport bind-group layout identity
///
/// Every pipeline in this set was built against the layout returned by
/// [`Self::viewport_bind_group_layout`]. The painter's `viewport_bind_group`
/// is created against it, and binds under the pipelines of the library's
/// other sets because their layouts have the same entries — see the module doc.
// `wgpu::RenderPipeline` / `wgpu::BindGroup` are opaque GPU handles with no
// useful `Debug` impl. The `#[allow]` avoids the compiler error while still
// documenting the reason.
#[derive(Clone)]
pub(crate) struct PipelineSet {
    // ── On-demand shape pipeline cache ───────────────────────────────────────
    //
    // Owns the `viewport_bind_group_layout` that all instanced/gradient/shadow
    // pipelines in this set share.
    shape_cache: PipelineVariants,

    // ── Named render pipelines ──────────────────────────────────────────
    /// Instanced rect — straight `ALPHA_BLENDING` for UI shapes.
    pub(crate) instanced_rect: wgpu::RenderPipeline,
    /// Instanced rect fast-path (unclipped runs; skips per-fragment clip SDF).
    pub(crate) instanced_rect_unclipped: wgpu::RenderPipeline,
    /// Strictly-opaque axis-aligned rect with Early-Z depth writes (Depth32Float).
    pub(crate) instanced_rect_opaque_z: wgpu::RenderPipeline,
    /// Compact 68-byte axis-aligned rounded box or band depth-tested against
    /// Early-Z, in a segment with no clip table.
    pub(crate) instanced_rrect_unclipped_z: wgpu::RenderPipeline,
    /// [`Self::instanced_rrect_unclipped_z`] reading the clip table (ADR-0427 §3).
    pub(crate) instanced_rrect_clipped_z: wgpu::RenderPipeline,

    /// Instanced circle — straight `ALPHA_BLENDING`.
    pub(crate) instanced_circle: wgpu::RenderPipeline,
    /// Instanced circle fast-path (unclipped runs; skips per-fragment clip SDF).
    pub(crate) instanced_circle_unclipped: wgpu::RenderPipeline,
    /// Compact 32-byte uniform circle depth-tested against Early-Z.
    pub(crate) instanced_circle_unclipped_z: wgpu::RenderPipeline,

    /// Instanced arc — straight `ALPHA_BLENDING`.
    pub(crate) instanced_arc: wgpu::RenderPipeline,

    /// Instanced texture — straight `ALPHA_BLENDING` for decoded images whose
    /// samples carry straight (non-premultiplied) alpha.
    pub(crate) instanced_texture: wgpu::RenderPipeline,

    /// Instanced texture — **premultiplied** source-over blending exclusively
    /// for compositing offscreen layer textures (`flush_opacity_layer`).
    ///
    /// A layer offscreen is cleared to transparent and drawn into with straight
    /// `ALPHA_BLENDING`, leaving every texel premultiplied (`rgb = straight_rgb * a`).
    /// Compositing such a texel with the straight pipeline would re-multiply rgb by
    /// alpha a second time, darkening translucent/AA content. `PREMULTIPLIED_ALPHA_BLENDING`
    /// (src factor `One`) composites correctly; a per-channel tint of
    /// `(C.r*O, C.g*O, C.b*O, O)` applies group opacity `O` and ColorFilter
    /// chroma `C` uniformly across the already-premultiplied texel.
    ///
    /// **Selection invariant:** `flush_texture_batch_with_blend` picks this pipeline
    /// when `premultiplied == true`; the straight pipeline otherwise.
    pub(crate) instanced_texture_premul: wgpu::RenderPipeline,

    /// Instanced glyph — straight `ALPHA_BLENDING`, sampling the glyph atlas'
    /// mask, colour, and MSDF pages through [`Self::glyph_atlas_bind_group_layout`].
    pub(crate) instanced_glyph: wgpu::RenderPipeline,
    /// Instanced glyph fast-path (unclipped runs; skips per-fragment clip SDF).
    pub(crate) instanced_glyph_unclipped: wgpu::RenderPipeline,
    /// Instanced glyph fast-path with Early-Z depth test (`LessEqual`, no depth write).
    pub(crate) instanced_glyph_unclipped_z: wgpu::RenderPipeline,
    /// [`Self::instanced_glyph_unclipped_z`] reading the clip table (ADR-0427 §3).
    pub(crate) instanced_glyph_clipped_z: wgpu::RenderPipeline,

    /// The linear / radial / sweep gradient pipelines, one per blend mode drawn.
    ///
    /// A cache rather than three fixed pipelines because a gradient's paint
    /// carries a blend mode and the three fixed ones hard-coded
    /// `ALPHA_BLENDING`, so every mode rendered as `SrcOver`. See
    /// [`GradientPipelines`].
    pub(crate) gradients: GradientPipelines,
    /// Unclipped SrcOver linear gradient with Early-Z depth test (`LessEqual`, no depth write).
    pub(crate) linear_gradient_unclipped_z: wgpu::RenderPipeline,

    /// Shadow pipeline — analytical shadows with single-pass rendering.
    pub(crate) shadow: wgpu::RenderPipeline,
    /// The shadow pipeline depth-tested against Early-Z, its depth in the
    /// instance's second flag word (ADR-0427 §3).
    pub(crate) shadow_z: wgpu::RenderPipeline,

    // ── Pipeline-adjacent GPU objects ─────────────────────────────────────────
    /// Bind group layout for texture pipelines (sampler at binding 0, texture view at 1).
    ///
    /// Used by `flush_texture_batch_with_blend` to create a per-draw `BindGroup`
    /// that pairs the painter's `default_sampler` with the per-draw `TextureView`.
    pub(crate) texture_bind_group_layout: wgpu::BindGroupLayout,

    /// Layout of the glyph atlas' bind group: mask page, colour page, sampler.
    /// `GlyphAtlas` builds its bind group against this and rebuilds it when
    /// a page grows.
    pub(crate) glyph_atlas_bind_group_layout: wgpu::BindGroupLayout,

    /// Bind group layout for gradient pipelines (gradient-stops texture at binding 0).
    ///
    /// Used by `GpuReplay::prepare_pooled_gradient_bind_group` to build pooled
    /// stop-texture bind groups during replay.
    pub(crate) gradient_bind_group_layout: wgpu::BindGroupLayout,

    // ── Advanced-blend composite pipeline ────────────────────────────────────
    /// Backdrop-read advanced-blend pipeline used by `flush_opacity_layer`
    /// (via `flush_advanced_layer` in replay) when a `PendingOpacityLayer`
    /// carries an advanced (non-Porter-Duff) blend mode.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `flush_advanced_layer` call for this painter.
    pub(crate) advanced_blend: AdvancedBlendPipeline,

    // ── Color-matrix filter pipeline ─────────────────────────────────────────
    /// Per-pixel 5×4 color-matrix filter pipeline used by `flush_opacity_layer`
    /// when a `PendingOpacityLayer` carries a `LayerFilter::ColorMatrix`.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `apply_color_matrix` call for this painter.
    pub(crate) color_matrix: ColorMatrixPipeline,

    // ── Morphology filter pipeline ────────────────────────────────────────────
    /// Separable morphological filter (dilate / erode) pipeline used by
    /// `apply_image_filter_passes` when a `DrawItem::Filter` carry a
    /// `ImageFilterPass::Morph` variant.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `apply_morphology` call for this painter.
    pub(crate) morphology: MorphologyPipeline,

    /// Resample pipeline a transform image filter and a transform layer with
    /// a perspective row (ADR-0437) lower to.
    pub(crate) resample: ResamplePipeline,

    // ── ColorFilter::Mode blend pipeline ─────────────────────────────────────
    /// Porter-Duff / W3C blend of a solid filter color over each layer pixel,
    /// used by `fold_layer_filter_chain` when a pending layer carries a
    /// `LayerFilter::Mode` variant.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `apply_mode` call for this painter.
    pub(crate) mode: ModePipeline,

    // ── Gamma transfer filter pipeline ────────────────────────────────────────
    /// Per-channel sRGB ↔ linear-light transfer pipeline used by
    /// `fold_layer_filter_chain` when a pending layer carries a
    /// `LayerFilter::Gamma` variant.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `apply_gamma` call for this painter.
    pub(crate) gamma: GammaPipeline,

    // ── SSAA box-downsample pipeline ─────────────────────────────────────────
    /// 2×→1× box-filter downsample pipeline for SSAA path anti-aliasing.
    ///
    /// Used by `GpuReplay::render_ssaa_path` to box-average a 2× supersampled
    /// offscreen tile into a premultiplied 1× tile before compositing.
    pub(crate) ssaa_downsample: SsaaDownsamplePipeline,

    // ── Gaussian blur filter pipeline ─────────────────────────────────────────
    /// Separable Gaussian blur pipeline used by `apply_image_filter_passes`
    /// when a `DrawItem::Filter` carries an `ImageFilterPass::Blur` variant.
    ///
    /// Format-matched to `surface_format` at construction time; shared across
    /// every `apply_blur` call for this painter.
    ///
    /// ## premultiplied-direct, sRGB-encoded
    ///
    /// The Gaussian kernel operates on premultiplied RGBA in sRGB-encoded space.
    /// Uses `FilterMode::Linear` + `SamplerBindingType::Filtering` (bilinear),
    /// distinct from the morphology pipeline (`NonFiltering` nearest).
    pub(crate) blur: BlurPipeline,
    pub(crate) lut: crate::filters::lut::LutPipeline,
    pub(crate) fragment_programs:
        Option<crate::pipelines::fragment_program::FragmentProgramPipelines>,
    pub(crate) scene3d: Option<crate::scene3d::Scene3dPipelines>,

    // ── SSAA tile composite pipeline cache ───────────────────────────────────
    //
    // Holds per-blend-mode premultiplied texture composite pipelines used by
    // `GpuReplay::render_ssaa_path` when the SSAA tile must be composited with
    // a tile-safe non-SrcOver mode (e.g. Plus, DstOver, Xor, DstOut).
    //
    // SrcOver uses `instanced_texture_premul` (pre-baked); other tile-safe
    // fixed-function modes are built by the pipeline worker for a window's
    // format (ADR-0420 §2), or by the frame that first draws with one.
    /// Shared layout for the SSAA tile composite pipelines.
    ///
    /// Stored at construction so that on-demand pipeline creation in
    /// [`Self::ensure_texture_composite`] does not need to recreate it.
    ssaa_tile_composite_layout: wgpu::PipelineLayout,

    /// Surface format stored for on-demand composite pipeline creation.
    ssaa_tile_surface_format: wgpu::TextureFormat,
    portable_coverage: Option<crate::replay::portable_coverage::PortableCoveragePipeline>,
    /// The two-plane Y'CbCr pipeline of an external texture (ADR-0440).
    external_yuv: Option<crate::pipelines::external_yuv::ExternalYuvPipeline>,
    /// The mask, blur and tile pipelines of a path shadow (ADR-0428).
    path_shadow: Option<crate::replay::path_shadow::PathShadowPipeline>,
    clip_mask: Option<crate::replay::clip_mask::ClipMaskPipeline>,
    image_isolation: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
    filtered_image_isolation: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
    /// Bind group layout for per-segment SDF clip tables (`@group(2) @binding(0)`).
    pub(crate) clip_table_bind_group_layout: wgpu::BindGroupLayout,
    /// The empty bind group a clipped rect or circle binds at group 1, so
    /// that its layout has no hole before the clip table (see where the
    /// clipped shape layout is created).
    pub(crate) shape_group_one: wgpu::BindGroup,
    pub(crate) image_filter_layout: wgpu::BindGroupLayout,
    filtered_texture_layout: Option<wgpu::PipelineLayout>,
    filtered_texture_composite_cache: FxHashMap<BlendMode, wgpu::RenderPipeline>,

    /// Cache of premultiplied SSAA tile composite pipelines keyed by blend mode.
    texture_composite_cache: FxHashMap<BlendMode, wgpu::RenderPipeline>,

    /// The driver's pipeline cache this set's device was given.
    driver_cache: Option<wgpu::PipelineCache>,

    /// Count of fallback pipelines built after [`Self::new`] completed.
    mid_frame_builds: Cell<u32>,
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
        self.ssaa_tile_surface_format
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
                    self.ssaa_tile_surface_format,
                    self.shape_cache.viewport_bind_group_layout(),
                    &self.clip_table_bind_group_layout,
                ),
            );
        }
        self.fragment_programs.as_mut()
    }

    /// Builds `program`'s `SrcOver` pipeline ahead of the frame that draws
    /// with it, so that frame builds none (ADR-0420 §1).
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` refuses the program, or the device's limits rule fragment
    /// programs out.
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
            ssaa_tile_surface_format,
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
                    *ssaa_tile_surface_format,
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
        programs.ensure_fragment_program(gpu, program, BlendMode::SrcOver, false)?;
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
                self.ssaa_tile_surface_format,
            );
        }
        self.scene3d.as_ref()
    }

    pub(crate) fn image_isolation(
        &mut self,
        device: &wgpu::Device,
        filtered: bool,
    ) -> &(wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        if (if filtered {
            &self.filtered_image_isolation
        } else {
            &self.image_isolation
        })
        .is_none()
        {
            let built = create_image_isolation_pair(
                PipelineDevice::on_frame(
                    device,
                    self.driver_cache.as_ref(),
                    &self.mid_frame_builds,
                ),
                self.ssaa_tile_surface_format,
                self.viewport_bind_group_layout(),
                &self.texture_bind_group_layout,
                &self.image_filter_layout,
                filtered,
            );
            if filtered {
                self.filtered_image_isolation = Some(built);
            } else {
                self.image_isolation = Some(built);
            }
        }
        (if filtered {
            &self.filtered_image_isolation
        } else {
            &self.image_isolation
        })
        .as_ref()
        .expect("BUG: image isolation initialized above")
    }

    pub(crate) fn portable_coverage(
        &mut self,
        device: &wgpu::Device,
    ) -> &crate::replay::portable_coverage::PortableCoveragePipeline {
        let gpu =
            PipelineDevice::on_frame(device, self.driver_cache.as_ref(), &self.mid_frame_builds);
        let format = self.ssaa_tile_surface_format;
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
            ssaa_tile_surface_format,
            ..
        } = self;
        external_yuv.get_or_insert_with(|| {
            crate::pipelines::external_yuv::ExternalYuvPipeline::new(
                PipelineDevice::on_frame(device, driver_cache.as_ref(), mid_frame_builds),
                *ssaa_tile_surface_format,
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
        let format = self.ssaa_tile_surface_format;
        self.path_shadow
            .get_or_insert_with(|| crate::replay::path_shadow::PathShadowPipeline::new(gpu, format))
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
}

// What a warm-up builds ahead of the frames, and how the frame's set takes it
// (ADR-0420 §2). wasm32 has no worker to build on.
#[cfg(not(target_arch = "wasm32"))]
impl PipelineSet {
    /// Every pipeline a frame can ask this set for that [`Self::new`] left
    /// to first use, the likeliest to be drawn first (ADR-0420 §2): the
    /// closed key space of the set, narrowed to what `device` can build.
    pub(crate) fn deferred(&self, device: &wgpu::Device) -> Vec<DeferredPipeline> {
        use crate::pipelines::{effects::GradientKind, variants::PORTER_DUFF_MODES};

        let can_isolate =
            crate::replay::portable_coverage::PortableCoveragePipeline::validate_device_limits(
                device,
                self.ssaa_tile_surface_format,
            )
            .is_ok();
        let can_filter_image = self.filtered_texture_layout.is_some();
        let mut deferred = vec![DeferredPipeline::ClipMasks, DeferredPipeline::PathShadow];
        if can_isolate {
            deferred.push(DeferredPipeline::PortableCoverage);
            deferred.push(DeferredPipeline::ShapeIsolation);
            deferred.push(DeferredPipeline::ImageIsolation { filtered: false });
            deferred.extend(GradientKind::ALL.map(DeferredPipeline::GradientIsolation));
        }
        deferred.push(DeferredPipeline::ImageShaders);
        // `Plus` first: it is the mode an additive glow or a cross-fade draws.
        let modes = || {
            std::iter::once(BlendMode::Plus).chain(
                PORTER_DUFF_MODES
                    .into_iter()
                    .filter(|mode| !matches!(mode, BlendMode::SrcOver | BlendMode::Plus)),
            )
        };
        for mode in modes() {
            deferred.push(DeferredPipeline::Shape(mode));
            deferred.push(DeferredPipeline::TextureComposite(mode));
            // A gradient under a mode that needs the portable compositor is
            // drawn isolated, by the pipelines above.
            if !crate::pipelines::variants::needs_portable(device, mode) {
                deferred
                    .extend(GradientKind::ALL.map(|kind| DeferredPipeline::Gradient(kind, mode)));
            }
            if can_filter_image && mode == BlendMode::Plus {
                deferred.push(DeferredPipeline::FilteredComposite(mode));
            }
        }
        // An image shader draws under its own mode only where partial
        // coverage folds into the source alpha: under any other mode the
        // draw is isolated and composited, and its pipeline is `SrcOver`'s.
        for mode in PORTER_DUFF_MODES {
            if !crate::pipelines::variants::coverage_must_not_fold(mode) {
                deferred.push(DeferredPipeline::ImageShader { mode, mesh: false });
                deferred.push(DeferredPipeline::ImageShader { mode, mesh: true });
            }
        }
        deferred.push(DeferredPipeline::ExternalYuv);
        deferred.push(DeferredPipeline::Scene3d);
        // Last, the costliest of the set to compile and the rarest drawn: a
        // filtered image isolated, and one under another mode than `SrcOver`
        // or `Plus` (100 to 160 ms each on lavapipe, more than half of the
        // whole list).
        if can_isolate && can_filter_image {
            deferred.push(DeferredPipeline::ImageIsolation { filtered: true });
        }
        if can_filter_image {
            deferred.extend(
                modes()
                    .filter(|mode| *mode != BlendMode::Plus)
                    .map(DeferredPipeline::FilteredComposite),
            );
        }
        deferred
    }

    /// Builds `which` unless this set holds it, through the same builder a
    /// frame that draws with it first would use, and answers how many
    /// pipelines that created.
    ///
    /// Those builders count for the frame that calls them. This call is
    /// ahead of every frame, so the set's count is left as it was: a set a
    /// warm-up grew carries no build for a report to take.
    pub(crate) fn build_deferred(&mut self, device: &wgpu::Device, which: DeferredPipeline) -> u32 {
        let counted = self.mid_frame_builds.get();
        self.build_counted(device, which);
        self.mid_frame_builds
            .replace(counted)
            .saturating_sub(counted)
    }

    /// A copy of this set for a warm-up to build further. It holds none of
    /// the application's program pipelines, which stay with the frame's set
    /// so that a memory trim of them lets them go, and no build counted.
    pub(crate) fn to_grow(&self) -> Self {
        let mut copy = self.clone();
        if let Some(programs) = copy.fragment_programs.as_mut() {
            programs.reclaim();
        }
        copy.mid_frame_builds.set(0);
        copy
    }

    fn build_counted(&mut self, device: &wgpu::Device, which: DeferredPipeline) {
        use crate::pipelines::variants::PipelineKey;

        match which {
            DeferredPipeline::ClipMasks => {
                if let Some(clip_mask) = &self.clip_mask {
                    clip_mask.build_all(self.frame_device(device));
                }
            }
            DeferredPipeline::PathShadow => {
                let _ = self.path_shadow(device);
            }
            DeferredPipeline::PortableCoverage => {
                let _ = self.portable_coverage(device);
            }
            DeferredPipeline::ShapeIsolation => {
                self.ensure_shape_isolation(device, PipelineKey::opaque());
            }
            DeferredPipeline::ImageIsolation { filtered } => {
                let _ = self.image_isolation(device, filtered);
            }
            DeferredPipeline::GradientIsolation(kind) => {
                self.ensure_gradient_isolation(device, kind);
            }
            DeferredPipeline::ImageShaders => {
                let _ = self.ensure_fragment_programs(device);
            }
            DeferredPipeline::Shape(mode) => {
                let _ = self.shape_pipeline(device, PipelineKey::with_blend(mode));
            }
            DeferredPipeline::TextureComposite(mode) => {
                self.ensure_texture_composite(device, mode);
            }
            DeferredPipeline::Gradient(kind, mode) => self.ensure_gradient(device, kind, mode),
            DeferredPipeline::FilteredComposite(mode) => {
                let _ = self.filtered_texture_composite(device, mode);
            }
            DeferredPipeline::ImageShader { mode, mesh } => {
                if let Some((gpu, programs)) = self.fragment_programs_on(device) {
                    let _ = programs.get_or_build_image_shader(gpu, mode, mesh);
                }
            }
            DeferredPipeline::ExternalYuv => {
                let _ = self.external_yuv(device);
            }
            DeferredPipeline::Scene3d => {
                let _ = self.ensure_scene3d(device);
            }
        }
    }

    /// Takes every pipeline `other` holds that this set does not, `other`
    /// being a clone of this set a warm-up built further (ADR-0420 §2).
    ///
    /// The destructuring names every field, so a cache added to the set is
    /// absorbed here or does not compile.
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            shape_cache,
            gradients,
            fragment_programs,
            scene3d,
            portable_coverage,
            external_yuv,
            path_shadow,
            clip_mask,
            image_isolation,
            filtered_image_isolation,
            filtered_texture_layout,
            filtered_texture_composite_cache,
            texture_composite_cache,
            // The warm-up's builds are no frame's: its count is not taken.
            mid_frame_builds: _,
            // What `new` built, the same objects in both.
            instanced_rect: _,
            instanced_rect_unclipped: _,
            instanced_rect_opaque_z: _,
            instanced_rrect_unclipped_z: _,
            instanced_rrect_clipped_z: _,
            instanced_circle: _,
            instanced_circle_unclipped: _,
            instanced_circle_unclipped_z: _,
            instanced_arc: _,
            instanced_texture: _,
            instanced_texture_premul: _,
            instanced_glyph: _,
            instanced_glyph_unclipped: _,
            instanced_glyph_unclipped_z: _,
            instanced_glyph_clipped_z: _,
            linear_gradient_unclipped_z: _,
            shadow: _,
            shadow_z: _,
            texture_bind_group_layout: _,
            glyph_atlas_bind_group_layout: _,
            gradient_bind_group_layout: _,
            advanced_blend: _,
            color_matrix: _,
            morphology: _,
            resample: _,
            mode: _,
            gamma: _,
            ssaa_downsample: _,
            blur: _,
            lut: _,
            ssaa_tile_composite_layout: _,
            ssaa_tile_surface_format: _,
            clip_table_bind_group_layout: _,
            shape_group_one: _,
            image_filter_layout: _,
            driver_cache: _,
        } = other;
        self.shape_cache.absorb(shape_cache);
        self.gradients.absorb(gradients);
        match (self.fragment_programs.as_mut(), fragment_programs) {
            (Some(mine), Some(theirs)) => mine.absorb(theirs),
            (None, Some(mut theirs)) => {
                theirs.reclaim();
                self.fragment_programs = Some(theirs);
            }
            (_, None) => {}
        }
        if let (Some(mine), Some(theirs)) = (self.clip_mask.as_ref(), clip_mask) {
            mine.absorb(theirs);
        }
        if self.scene3d.is_none() {
            self.scene3d = scene3d;
        }
        if self.path_shadow.is_none() {
            self.path_shadow = path_shadow;
        }
        if self.portable_coverage.is_none() {
            self.portable_coverage = portable_coverage;
        }
        if self.external_yuv.is_none() {
            self.external_yuv = external_yuv;
        }
        if self.image_isolation.is_none() {
            self.image_isolation = image_isolation;
        }
        if self.filtered_image_isolation.is_none() {
            self.filtered_image_isolation = filtered_image_isolation;
        }
        if self.filtered_texture_layout.is_none() {
            self.filtered_texture_layout = filtered_texture_layout;
        }
        for (mode, pipeline) in filtered_texture_composite_cache {
            self.filtered_texture_composite_cache
                .entry(mode)
                .or_insert(pipeline);
        }
        for (mode, pipeline) in texture_composite_cache {
            self.texture_composite_cache.entry(mode).or_insert(pipeline);
        }
    }
}

impl PipelineSet {
    /// Construct the full pipeline set for `surface_format`.
    ///
    /// `surface_format` is the texture format of the render target (windowed
    /// or offscreen), making this constructor suitable for both paths.
    ///
    /// # Viewport bind-group layout identity
    ///
    /// [`PipelineVariants::new`] creates the viewport bind-group layout and owns it.
    /// Every subsequent pipeline layout in this function borrows it via
    /// [`Self::viewport_bind_group_layout`], ensuring a single shared object —
    /// see the module-level hazard note.
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device();
        // ── Shape pipeline cache (also creates the viewport bind-group layout) ──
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

        // ── Shared instanced pipeline layout (rect / circle / arc) ────────────
        //
        // Unclipped instanced shape pipelines bind viewport at group 0 only;
        // clipped instanced rect/circle pipelines also bind an empty group 1
        // and the per-segment clip table at group 2.
        let instanced_shape_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Shape Pipeline Layout"),
                bind_group_layouts: &[Some(shape_cache.viewport_bind_group_layout())],
                immediate_size: 0,
            });
        // Group 1 of the clipped shape layout is an empty group, not a hole.
        // wgpu-core 30 rebinds the groups after a layout change only when a
        // group's layout changes to another layout, not when it changes to
        // none (`BoundBindGroupLayouts::update_expectations`), and it drops a
        // repeated `set_bind_group` of the same group. On D3D12 a group's root
        // parameters are numbered after those of the groups before it, so after
        // a glyph run (`[viewport, glyph_atlas, clip_table]`) a hole left the
        // clip table's root parameter pointing at the glyph atlas's descriptor
        // table, and WARP removed the device on the next clipped rect.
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

        let instanced_rect =
            create_instanced_rect_pipeline(gpu, surface_format, &instanced_shape_clipped_layout);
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
            wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            },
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
            wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            },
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
        let instanced_circle =
            create_instanced_circle_pipeline(gpu, surface_format, &instanced_shape_clipped_layout);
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
            wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            },
        );
        let instanced_arc =
            create_instanced_arc_pipeline(gpu, surface_format, &instanced_shape_clipped_layout);

        // ── Texture pipelines ─────────────────────────────────────────────────
        let texture_bind_group_layout = create_texture_bind_group_layout(device);
        let texture_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Instanced Texture Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&texture_bind_group_layout),
                    Some(&clip_table_bind_group_layout),
                ],
                immediate_size: 0,
            });

        let texture_shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Instanced Texture Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::TEXTURE_INSTANCED.into()),
        });
        let instanced_texture = create_instanced_texture_pipeline_from_module(
            gpu,
            surface_format,
            &texture_pipeline_layout,
            &texture_shader_module,
            "Instanced Texture Pipeline",
            TextureSourceAlpha::Straight,
        );
        let instanced_texture_premul = create_instanced_texture_pipeline_from_module(
            gpu,
            surface_format,
            &texture_pipeline_layout,
            &texture_shader_module,
            "Instanced Texture Premultiplied Pipeline",
            TextureSourceAlpha::Premultiplied {
                blend: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                replaces_destination: false,
            },
        );

        // ── Glyph pipeline ────────────────────────────────────────────────────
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
            wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            },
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

        // ── Gradient + shadow pipelines ───────────────────────────────────────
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
                blend: crate::pipelines::variants::blend_state_for(
                    flui_painting::paint::BlendMode::SrcOver,
                ),
                constants: &[],
            },
            wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            },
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

        let advanced_blend = AdvancedBlendPipeline::new(
            gpu,
            surface_format,
            shape_cache.viewport_bind_group_layout(),
        );
        let color_matrix = ColorMatrixPipeline::new(gpu, surface_format);
        let morphology = MorphologyPipeline::new(gpu, surface_format);
        let resample = ResamplePipeline::new(gpu, surface_format);
        let blur = BlurPipeline::new(gpu, surface_format);
        let mode = ModePipeline::new(gpu, surface_format);
        let gamma = GammaPipeline::new(gpu, surface_format);
        let ssaa_downsample = SsaaDownsamplePipeline::new(gpu, surface_format);

        // ── SSAA tile composite: shared layout + lazy pipeline cache ──────────
        //
        // The layout is identical to `texture_pipeline_layout` (same bind groups),
        // but we store it separately so we can create new per-blend-mode pipelines
        // later without holding the temporary `texture_pipeline_layout` borrow.
        let ssaa_tile_composite_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("SSAA Tile Composite Pipeline Layout"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&texture_bind_group_layout),
                    Some(&clip_table_bind_group_layout),
                ],
                immediate_size: 0,
            });

        let texture_composite_cache = FxHashMap::default();

        let image_filter_layout = crate::filters::image_source::layout(device);
        let can_filter_image =
            crate::filters::image_source::ImageSourceFilter::can_build_pipelines(device);
        let mut filtered_texture_composite_cache =
            FxHashMap::with_capacity_and_hasher(2, rustc_hash::FxBuildHasher);
        let filtered_texture_layout = if can_filter_image {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Filtered decoded image"),
                bind_group_layouts: &[
                    Some(shape_cache.viewport_bind_group_layout()),
                    Some(&texture_bind_group_layout),
                    Some(&clip_table_bind_group_layout),
                    Some(&image_filter_layout),
                ],
                immediate_size: 0,
            });
            let filtered_texture_shader =
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Filtered decoded image"),
                    source: wgpu::ShaderSource::Wgsl(crate::shaders::TEXTURE_FILTERED.into()),
                });
            let source = TextureSourceAlpha::Premultiplied {
                blend: blend_state_for(BlendMode::SrcOver),
                replaces_destination: false,
            };
            let p = create_unit_quad_pipeline_from_module(
                gpu,
                surface_format,
                &layout,
                source.blend(),
                ModuleQuadSpec {
                    shader: &filtered_texture_shader,
                    pipeline_label: "Filtered decoded image",
                    vertex_entry: "vs_main",
                    instance_layout: crate::record::instancing::TextureInstance::layout(),
                    constants: source.constants(),
                },
            );
            filtered_texture_composite_cache.insert(BlendMode::SrcOver, p);
            Some(layout)
        } else {
            None
        };

        let portable_coverage = None;
        let external_yuv = None;
        let path_shadow = None;
        let image_isolation = None;
        let filtered_image_isolation = None;
        let clip_mask = crate::replay::clip_mask::validate_device_limits(device)
            .is_ok()
            .then(|| crate::replay::clip_mask::ClipMaskPipeline::new(gpu));
        let lut = crate::filters::lut::LutPipeline::new(gpu, surface_format);
        let fragment_programs = None;
        let scene3d = None;

        Self {
            shape_cache,
            instanced_rect,
            instanced_rect_unclipped,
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
            advanced_blend,
            color_matrix,
            morphology,
            resample,
            blur,
            lut,
            fragment_programs,
            scene3d,
            mode,
            gamma,
            ssaa_downsample,
            ssaa_tile_composite_layout,
            ssaa_tile_surface_format: surface_format,
            portable_coverage,
            external_yuv,
            path_shadow,
            clip_mask,
            image_isolation,
            filtered_image_isolation,
            clip_table_bind_group_layout,
            shape_group_one,
            image_filter_layout,
            filtered_texture_layout,
            filtered_texture_composite_cache,
            texture_composite_cache,
            driver_cache: gpu.owned_cache(),
            mid_frame_builds: Cell::new(0),
        }
    }

    // ── Viewport bind-group layout ─────────────────────────────────────────────

    /// Reference to the viewport bind-group layout shared by every pipeline in
    /// this set.
    ///
    /// The painter's `viewport_bind_group` is created against it. A bind group
    /// made against a layout with other entries is a wgpu validation error at
    /// the first bind; one made against an equal layout (another set's) binds.
    pub(crate) fn viewport_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.shape_cache.viewport_bind_group_layout()
    }

    // ── Shape pipeline cache ───────────────────────────────────────────────────

    /// Exclusive reference to the on-demand shape pipeline cache.
    ///
    /// Used in `flush_tessellated_geometry` to retrieve or lazily create a
    /// tessellated shape pipeline for a given [`crate::pipelines::variants::PipelineKey`].
    pub(crate) fn shape_cache_mut(&mut self) -> &mut PipelineVariants {
        &mut self.shape_cache
    }

    // ── Gradient bind-group refresh ────────────────────────────────────────────

    /// Ensure the premultiplied composite pipeline for `mode` is in the cache.
    ///
    /// Serves every consumer that draws a premultiplied source texel through a
    /// mode-specific blend state: SSAA tiles, groups and ordered backdrop
    /// results carry their recorded blend mode. For `SrcOver`, this
    /// is a no-op: the pre-baked `instanced_texture_premul` is always
    /// available.
    ///
    /// No tile-safe restriction here, unlike [`crate::pipelines::variants::
    /// is_tile_safe_for_ssaa`]'s SSAA-eligibility table: that predicate asks
    /// whether a *downsampled tile* may be composited with the mode (it must
    /// also be a mode whose destination factor absorbs partial coverage).
    /// Compositing a finished offscreen result is a different question — the
    /// source is already premultiplied and full-coverage by construction — and
    /// every Porter-Duff mode `blend_state_for` names is expressible.
    ///
    /// This is intentionally separate from [`Self::texture_composite_for`] so
    /// that callers can split the `&mut self` (creation) and `&self` (lookup)
    /// borrows at a statement boundary, avoiding a borrow-checker conflict when
    /// `flush_texture_batch_premultiplied_with_mode` also needs `&self` fields
    /// such as `texture_bind_group_layout` in the same expression.
    pub(crate) fn ensure_texture_composite(&mut self, device: &wgpu::Device, mode: BlendMode) {
        if mode == BlendMode::SrcOver {
            // SrcOver is served by the pre-baked `instanced_texture_premul`;
            // no cache entry is needed.
            return;
        }

        // `FxHashMap::entry` does a single lookup on both miss and hit paths.
        self.texture_composite_cache.entry(mode).or_insert_with(|| {
            let blend_state = blend_state_for(mode);
            create_instanced_texture_with_blend_state(
                PipelineDevice::on_frame(
                    device,
                    self.driver_cache.as_ref(),
                    &self.mid_frame_builds,
                ),
                self.ssaa_tile_surface_format,
                &self.ssaa_tile_composite_layout,
                blend_state,
                !mode.keeps_destination_under_transparent_source(),
            )
        });
    }

    /// Return the premultiplied composite pipeline for `mode`.
    ///
    /// For `SrcOver`, returns `instanced_texture_premul` directly. For other
    /// modes, returns the pipeline inserted by
    /// [`Self::ensure_texture_composite`].
    ///
    /// # Panics
    ///
    /// Panics if `mode` is not `SrcOver` and the cache entry is missing.
    /// Call `ensure_texture_composite` before calling this method.
    pub(crate) fn texture_composite_for(&self, mode: BlendMode) -> &wgpu::RenderPipeline {
        if mode == BlendMode::SrcOver {
            return &self.instanced_texture_premul;
        }
        self.texture_composite_cache.get(&mode).unwrap_or_else(|| {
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
        let viewport_layout = self.shape_cache.viewport_bind_group_layout();
        let texture_layout = &self.texture_bind_group_layout;
        let clip_layout = &self.clip_table_bind_group_layout;
        let filter_layout = &self.image_filter_layout;
        let layout = self.filtered_texture_layout.get_or_insert_with(|| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Filtered decoded image"),
                bind_group_layouts: &[
                    Some(viewport_layout),
                    Some(texture_layout),
                    Some(clip_layout),
                    Some(filter_layout),
                ],
                immediate_size: 0,
            })
        });
        let layout_ref = &*layout;
        self.filtered_texture_composite_cache
            .entry(mode)
            .or_insert_with(|| {
                let source = TextureSourceAlpha::Premultiplied {
                    blend: blend_state_for(mode),
                    replaces_destination: !mode.keeps_destination_under_transparent_source(),
                };
                create_unit_quad_pipeline(
                    PipelineDevice::on_frame(
                        device,
                        self.driver_cache.as_ref(),
                        &self.mid_frame_builds,
                    ),
                    self.ssaa_tile_surface_format,
                    layout_ref,
                    &QuadPipelineSpec {
                        shader_label: "Filtered decoded image",
                        pipeline_label: "Filtered decoded image",
                        shader_source: crate::shaders::TEXTURE_FILTERED,
                        instance_layout: crate::record::instancing::TextureInstance::layout(),
                        blend: source.blend(),
                        constants: source.constants(),
                    },
                )
            })
    }
}

/// A pipeline, or the few one builder makes together, that
/// [`PipelineSet::new`] leaves to first use: a warm-up builds each ahead of
/// the frames ([`PipelineSet::deferred`], ADR-0420 §2).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredPipeline {
    /// The three membership pipelines of the clip mask.
    ClipMasks,
    /// The mask, blur and tile pipelines of a path shadow.
    PathShadow,
    /// The composite of an isolated source and its coverage.
    PortableCoverage,
    /// The tessellated shape drawn into the isolation targets.
    ShapeIsolation,
    /// A decoded image drawn into the isolation targets.
    ImageIsolation {
        /// Through the image-source filter.
        filtered: bool,
    },
    /// A gradient of this kind drawn into the isolation targets.
    GradientIsolation(crate::pipelines::effects::GradientKind),
    /// The image-shader and fragment-program layouts, with the image-shader
    /// pipelines their constructor builds.
    ImageShaders,
    /// The tessellated shape under this blend mode.
    Shape(BlendMode),
    /// A premultiplied texture composited under this blend mode.
    TextureComposite(BlendMode),
    /// A gradient of this kind under this blend mode.
    Gradient(crate::pipelines::effects::GradientKind, BlendMode),
    /// A filtered decoded image under this blend mode.
    FilteredComposite(BlendMode),
    /// An image shader under this blend mode.
    ImageShader {
        /// The blend mode of the draw.
        mode: BlendMode,
        /// Drawn over a mesh, not a quad.
        mesh: bool,
    },
    /// The two-plane Y'CbCr pipeline of an external texture.
    ExternalYuv,
    /// Every pipeline of a 3D scene.
    Scene3d,
}

/// The pipeline sets of one painter, one per target format it has drawn to
/// (ADR-0305 §1: a pipeline is keyed by its key and the target format).
///
/// A set is built the first time its format is selected and kept for the
/// painter's life, so a painter that serves targets of two formats in turn
/// builds each set once. Every set's bind-group layouts have the same entries,
/// so a bind group made against one set's layout binds under another's
/// pipelines (WebGPU's group equivalence); the painter's viewport and glyph
/// atlas bind groups rely on that when it changes format.
pub(crate) struct PipelineLibrary {
    /// The built sets; never empty, the first is the painter's first format.
    sets: Vec<(wgpu::TextureFormat, PipelineSet)>,
    /// Index into `sets` of the set the next frame draws with.
    current: usize,
    /// The downsampler the image cache generates mip levels with. It draws
    /// into the image format, whatever the target's, so the library holds one.
    mipmaps: GpuMipmapGenerator,
}

impl PipelineLibrary {
    /// A library holding the set for `format`, its pipelines and those of
    /// every later set created through `gpu`'s cache.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn new(gpu: PipelineDevice<'_>, format: wgpu::TextureFormat) -> Self {
        Self::over(gpu, format, PipelineSet::new(gpu, format))
    }

    /// A library over `set`, which was built for `format` through `gpu`'s
    /// cache.
    pub(crate) fn over(
        gpu: PipelineDevice<'_>,
        format: wgpu::TextureFormat,
        set: PipelineSet,
    ) -> Self {
        Self {
            sets: vec![(format, set)],
            current: 0,
            mipmaps: GpuMipmapGenerator::new(gpu, IMAGE_TEXTURE_FORMAT),
        }
    }

    /// The downsampler a painter's image cache generates mip levels with.
    pub(crate) fn mipmaps(&self) -> &GpuMipmapGenerator {
        &self.mipmaps
    }

    /// The set this library holds for `format`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set(&self, format: wgpu::TextureFormat) -> Option<&PipelineSet> {
        self.sets
            .iter()
            .find_map(|(built, set)| (*built == format).then_some(set))
    }

    /// A library holding the set for `format`, built by the frame that
    /// draws with it: every pipeline of it counts as that frame's build.
    pub(crate) fn on_frame(
        device: &wgpu::Device,
        cache: Option<&wgpu::PipelineCache>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let set = PipelineSet::on_frame(device, cache, format);
        // The downsampler counts as the frame's build, beside what `set`
        // counted.
        let mipmaps = Cell::new(0);
        let library = Self::over(
            PipelineDevice::on_frame(device, cache, &mipmaps),
            format,
            set,
        );
        let builds = &library.sets[0].1.mid_frame_builds;
        builds.set(builds.get().saturating_add(mipmaps.get()));
        library
    }

    /// Whether this library holds a set for `format`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has(&self, format: wgpu::TextureFormat) -> bool {
        self.sets.iter().any(|(built, _)| *built == format)
    }

    /// Takes `set`, which a warm-up built for `format`: the set itself when
    /// the library holds none for the format, and otherwise the pipelines
    /// it holds that the library's set does not. The selected format stays.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt(&mut self, format: wgpu::TextureFormat, set: PipelineSet) {
        if let Some((_, held)) = self.sets.iter_mut().find(|(built, _)| *built == format) {
            held.absorb(set);
        } else {
            self.sets.push((format, set));
        }
    }

    /// Takes every set of `other`, a library a warm-up built on the same
    /// device, as [`Self::adopt`] takes one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn adopt_library(&mut self, other: Self) {
        for (format, set) in other.sets {
            self.adopt(format, set);
        }
    }

    /// Draw with `format`'s set from now on, building it the first time
    /// through the cache the first set was built with.
    pub(crate) fn select(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if let Some(index) = self.sets.iter().position(|(built, _)| *built == format) {
            self.current = index;
            return;
        }
        let set = PipelineSet::on_frame(device, self.sets[0].1.driver_cache.as_ref(), format);
        self.sets.push((format, set));
        self.current = self.sets.len() - 1;
    }

    /// The set of the selected format.
    pub(crate) fn current(&self) -> &PipelineSet {
        &self.sets[self.current].1
    }

    /// The format the selected set draws into.
    pub(crate) fn current_format(&self) -> wgpu::TextureFormat {
        self.sets[self.current].0
    }

    /// The set of the selected format, for the pipelines its caches build on
    /// first use.
    pub(crate) fn current_mut(&mut self) -> &mut PipelineSet {
        &mut self.sets[self.current].1
    }

    /// The pipelines every set compiled on the frame path since this was
    /// last asked, which starts the count again: a set of a format the
    /// painter drew with earlier keeps its count until then.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.sets.iter().fold(0, |builds, (_, set)| {
            builds.saturating_add(set.take_pipeline_builds())
        })
    }

    /// How many sets this library has built: one per distinct format selected.
    #[cfg(test)]
    pub(crate) fn sets_built(&self) -> usize {
        self.sets.len()
    }

    pub(crate) fn reclaim_fragment_programs(&mut self) {
        for (_, set) in &mut self.sets {
            if let Some(fp) = set.fragment_programs.as_mut() {
                fp.reclaim();
            }
        }
    }
}

// ── Viewport bind-group layout factory ────────────────────────────────────────
//
// Single definition; `PipelineVariants::new` consumes the produced layout and
// becomes its owner. Must not be called more than once per `PipelineSet`.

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

// ── Texture bind-group layout factory ─────────────────────────────────────────

fn create_texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Texture Bind Group Layout"),
        entries: &[
            // Sampler (binding 0)
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            // Texture view (binding 1)
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// The glyph atlas' bind group: the two pages and one nearest sampler.
///
/// Both pages are sampled at level 0 with no filtering (a glyph is drawn
/// 1:1 at the size it was rasterised), so `NonFiltering`/non-filterable
/// would do; `Filtering` keeps the entry identical to the texture layout's,
/// which is what the `R8Unorm` and `Rgba8Unorm` page formats support anyway.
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
        ],
    })
}

// ── Per-pipeline factory functions ─────────────────────────────────────────────
//
// Every pipeline in this set (and the gradient/shadow pipelines built by
// `effects_pipeline`) is the same unit-quad instanced shape; only the shader,
// labels, instance vertex layout, and blend state differ. That variance is
// captured in [`QuadPipelineSpec`] and the one true constructor
// [`create_unit_quad_pipeline`]; the named factories below are thin,
// documented bindings of a spec.

fn instanced_quad_primitive_state() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: None,
        polygon_mode: wgpu::PolygonMode::Fill,
        unclipped_depth: false,
        conservative: false,
    }
}

fn single_sample_multisample_state() -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: 1,
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

/// Vertex buffer layout for the shared unit-quad (2-float position only).
pub(crate) fn unit_quad_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 8, // 2 × f32
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
    }
}

/// Everything that distinguishes one unit-quad instanced pipeline from another.
///
/// The labels borrow rather than being `&'static str` so a per-blend-mode
/// pipeline can name its mode: `GradientPipelines` builds one spec per
/// (kind, mode) and the label is formatted at that point.
pub(crate) struct QuadPipelineSpec<'a> {
    pub(crate) shader_label: &'a str,
    pub(crate) pipeline_label: &'a str,
    /// WGSL source with `vs_main`/`fs_main` entry points over the shared
    /// unit-quad vertex layout (slot 0) and one instance buffer (slot 1).
    pub(crate) shader_source: &'static str,
    pub(crate) instance_layout: wgpu::VertexBufferLayout<'static>,
    pub(crate) blend: wgpu::BlendState,
    /// Pipeline-override constants the fragment stage reads.
    ///
    /// Empty for every assembly that declares none. Each name here must be
    /// `override`-declared by `shader_source`: naga answers a name it cannot
    /// find with `PipelineConstantError::NotFound` and pipeline creation
    /// FAILS, so a stale name is loud rather than silent. What is silent is the
    /// other direction — an `override` left at its default because the pipeline
    /// that needed it passed nothing — which is why every constant travels
    /// beside the state it must agree with rather than being set separately.
    pub(crate) constants: &'a [(&'static str, f64)],
}

/// The one true unit-quad pipeline constructor: single-sample, no depth,
/// triangle-list, unit-quad + instance vertex buffers, one color target.
pub(crate) fn create_unit_quad_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
) -> wgpu::RenderPipeline {
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(spec.blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    create_unit_quad_pipeline_with_targets(gpu, layout, spec, &targets, "vs_main")
}

fn create_unit_quad_pipeline_with_depth(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
    depth_stencil: wgpu::DepthStencilState,
) -> wgpu::RenderPipeline {
    let shader = gpu
        .device()
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(spec.shader_label),
            source: wgpu::ShaderSource::Wgsl(spec.shader_source.into()),
        });
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(spec.blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.pipeline_label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[
                Some(unit_quad_vertex_buffer_layout()),
                Some(spec.instance_layout.clone()),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &targets,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: spec.constants,
                ..Default::default()
            },
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: Some(depth_stencil),
        multisample: single_sample_multisample_state(),
        multiview_mask: None,
        cache: None,
    })
}

/// Pre-compiled shader module and specialization parameters for a unit-quad pipeline.
pub(crate) struct ModuleQuadSpec<'a> {
    pub shader: &'a wgpu::ShaderModule,
    pub pipeline_label: &'a str,
    pub vertex_entry: &'static str,
    pub instance_layout: wgpu::VertexBufferLayout<'static>,
    pub constants: &'a [(&'static str, f64)],
}

pub(crate) fn create_unit_quad_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    blend: wgpu::BlendState,
    spec: ModuleQuadSpec<'_>,
) -> wgpu::RenderPipeline {
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    create_unit_quad_pipeline_with_targets_from_module(gpu, layout, &targets, spec)
}

pub(crate) fn create_unit_quad_pipeline_with_targets_from_module(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    targets: &[Option<wgpu::ColorTargetState>],
    spec: ModuleQuadSpec<'_>,
) -> wgpu::RenderPipeline {
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.pipeline_label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: spec.shader,
            entry_point: Some(spec.vertex_entry),
            buffers: &[
                Some(unit_quad_vertex_buffer_layout()),
                Some(spec.instance_layout),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: spec.shader,
            entry_point: Some("fs_main"),
            targets,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: spec.constants,
                ..Default::default()
            },
        }),
        primitive: instanced_quad_primitive_state(),
        depth_stencil: None,
        multisample: single_sample_multisample_state(),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn create_unit_quad_pipeline_with_targets(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
    targets: &[Option<wgpu::ColorTargetState>],
    vertex_entry: &'static str,
) -> wgpu::RenderPipeline {
    let shader = gpu
        .device()
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(spec.shader_label),
            source: wgpu::ShaderSource::Wgsl(spec.shader_source.into()),
        });
    create_unit_quad_pipeline_with_targets_from_module(
        gpu,
        layout,
        targets,
        ModuleQuadSpec {
            shader: &shader,
            pipeline_label: spec.pipeline_label,
            vertex_entry,
            instance_layout: spec.instance_layout.clone(),
            constants: spec.constants,
        },
    )
}

fn create_image_isolation_pair(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    viewport_layout: &wgpu::BindGroupLayout,
    texture_layout: &wgpu::BindGroupLayout,
    image_filter_layout: &wgpu::BindGroupLayout,
    filtered: bool,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let device = gpu.device();
    let mapping = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Image isolation clip and mapping layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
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
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(32),
                },
                count: None,
            },
        ],
    });
    let bind_group_layouts = [
        Some(viewport_layout),
        Some(texture_layout),
        Some(&mapping),
        Some(image_filter_layout),
    ];
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Image source and coverage isolation"),
        bind_group_layouts: &bind_group_layouts[..if filtered { 4 } else { 3 }],
        immediate_size: 0,
    });
    let targets = crate::pipelines::variants::isolation_targets(surface_format);
    let pipeline = create_unit_quad_pipeline_with_targets(
        gpu,
        &layout,
        &QuadPipelineSpec {
            shader_label: "Image isolation shader",
            pipeline_label: "Image isolation pipeline",
            shader_source: if filtered {
                crate::shaders::TEXTURE_FILTERED_ISOLATION
            } else {
                crate::shaders::TEXTURE_ISOLATION
            },
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            blend: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            constants: &[("premultiplied_source", 1.0)],
        },
        &targets,
        "vs_isolation",
    );
    (mapping, pipeline)
}

fn create_instanced_rect_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        surface_format,
        layout,
        &QuadPipelineSpec {
            shader_label: "Instanced Rect Shader",
            pipeline_label: "Instanced Rect Pipeline",
            shader_source: crate::shaders::RECT_INSTANCED,
            instance_layout: crate::record::instancing::RectInstance::layout(),
            blend: wgpu::BlendState::ALPHA_BLENDING,
            constants: &[],
        },
    )
}

fn create_instanced_circle_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        surface_format,
        layout,
        &QuadPipelineSpec {
            shader_label: "Instanced Circle Shader",
            pipeline_label: "Instanced Circle Pipeline",
            shader_source: crate::shaders::CIRCLE_INSTANCED,
            instance_layout: crate::record::instancing::CircleInstance::layout(),
            blend: wgpu::BlendState::ALPHA_BLENDING,
            constants: &[],
        },
    )
}

fn create_instanced_arc_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        surface_format,
        layout,
        &QuadPipelineSpec {
            shader_label: "Instanced Arc Shader",
            pipeline_label: "Instanced Arc Pipeline",
            shader_source: crate::shaders::ARC_INSTANCED,
            instance_layout: crate::record::instancing::ArcInstance::layout(),
            blend: wgpu::BlendState::ALPHA_BLENDING,
            constants: &[],
        },
    )
}

/// The name of the overridable constant `texture_instanced.wgsl` declares,
/// through which a texture pipeline tells the clip how its source texels carry
/// alpha.
///
/// Shared with the WGSL by spelling, not by type, so
/// `premultiplied_source_override_matches_the_shader` pins the two together.
const PREMULTIPLIED_SOURCE_OVERRIDE: &str = "premultiplied_source";

/// The name of the overridable constant through which a premultiplied texture
/// pipeline tells the shader its blend replaces the destination under a
/// transparent source, so a transparent texel is written rather than
/// discarded. Pinned to the WGSL like [`PREMULTIPLIED_SOURCE_OVERRIDE`].
const REPLACES_DESTINATION_OVERRIDE: &str = "replaces_destination";

/// How a texture pipeline's source texels carry their alpha.
///
/// One value, because it decides TWO things that must agree — the blend state
/// and the shader's [`PREMULTIPLIED_SOURCE_OVERRIDE`] — and setting them apart
/// is silent in the direction that matters: a pipeline that composites
/// premultiplied texels while the shader still scales only alpha paints a
/// clipped layer's fringe at full colour strength, a bright halo along the clip
/// edge. Mirrors how `pipelines::variants::CoverageBlendSelection` returns a blend state
/// and its `destination_alpha_scale` together.
#[derive(Clone, Copy, Debug)]
pub(super) enum TextureSourceAlpha {
    /// Decoded images: colour is independent of alpha, so a clip scales alpha
    /// alone.
    Straight,
    /// Offscreen-layer composites and SSAA tiles: colour is already multiplied
    /// by alpha, so a clip must scale all four channels. `blend` is the mode's
    /// own state — every premultiplied consumer supplies one, and `src_factor`
    /// is not a reliable witness of premultiplication (`Clear` is `(Zero,
    /// Zero)`), which is why this is stated rather than inferred.
    ///
    /// `replaces_destination` is the mode's
    /// `!keeps_destination_under_transparent_source()`: the shader then
    /// writes transparent texels instead of discarding them, because the mode
    /// changes the destination there. It travels with `blend` for the same
    /// reason premultiplication does: a destination-replacing blend whose
    /// shader still discards transparent texels keeps the destination exactly
    /// where the mode asks to replace it, and nothing reports it.
    Premultiplied {
        blend: wgpu::BlendState,
        replaces_destination: bool,
    },
}

impl TextureSourceAlpha {
    /// The blend state this source requires.
    const fn blend(self) -> wgpu::BlendState {
        match self {
            Self::Straight => wgpu::BlendState::ALPHA_BLENDING,
            Self::Premultiplied { blend, .. } => blend,
        }
    }

    /// The override constants the shader needs to match [`Self::blend`].
    const fn constants(self) -> &'static [(&'static str, f64)] {
        match self {
            // The shader's own default is the straight-alpha case, so it needs
            // nothing said.
            Self::Straight => &[],
            Self::Premultiplied {
                replaces_destination: false,
                ..
            } => &[(PREMULTIPLIED_SOURCE_OVERRIDE, 1.0)],
            Self::Premultiplied {
                replaces_destination: true,
                ..
            } => &[
                (PREMULTIPLIED_SOURCE_OVERRIDE, 1.0),
                (REPLACES_DESTINATION_OVERRIDE, 1.0),
            ],
        }
    }
}

/// The one constructor for every `TEXTURE_INSTANCED` pipeline.
///
/// Takes the source-alpha kind rather than a blend state so the blend and the
/// shader constant cannot disagree — see [`TextureSourceAlpha`].
fn create_instanced_texture_pipeline_for(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader_label: &str,
    pipeline_label: &str,
    source: TextureSourceAlpha,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        surface_format,
        layout,
        &QuadPipelineSpec {
            shader_label,
            pipeline_label,
            shader_source: crate::shaders::TEXTURE_INSTANCED,
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            blend: source.blend(),
            constants: source.constants(),
        },
    )
}

pub(super) fn create_instanced_texture_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    pipeline_label: &str,
    source: TextureSourceAlpha,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline_from_module(
        gpu,
        surface_format,
        layout,
        source.blend(),
        ModuleQuadSpec {
            shader,
            pipeline_label,
            vertex_entry: "vs_main",
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            constants: source.constants(),
        },
    )
}

fn create_instanced_texture_with_blend_state(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    blend_state: wgpu::BlendState,
    replaces_destination: bool,
) -> wgpu::RenderPipeline {
    create_instanced_texture_pipeline_for(
        gpu,
        surface_format,
        layout,
        "SSAA Tile Composite Shader",
        "SSAA Tile Composite Pipeline",
        TextureSourceAlpha::Premultiplied {
            blend: blend_state,
            replaces_destination,
        },
    )
}

/// The overridable constant is shared with the WGSL by spelling. A name the
/// shader does not declare fails pipeline creation
/// (`PipelineConstantError::NotFound`), so this catches a rename before it
/// reaches a device.
#[cfg(test)]
pub(crate) fn premultiplied_source_override_matches_the_shader() {
    for name in [PREMULTIPLIED_SOURCE_OVERRIDE, REPLACES_DESTINATION_OVERRIDE] {
        let declaration = format!("override {name}:");
        assert!(
            crate::shaders::TEXTURE_INSTANCED.contains(&declaration),
            "no `{declaration}` in the instanced texture shader"
        );
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::{DeferredPipeline, PipelineDevice, PipelineLibrary, PipelineSet};

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// What ADR-0420 and `docs/gaps.md` state of a format's pipelines on a
    /// device that can isolate, filter and blend from two sources: the set a
    /// first frame draws with, and the entries and pipelines of the list it
    /// leaves to first use.
    const FIRST_SET_PIPELINES: u32 = 36;
    const DEFERRED_ENTRIES: usize = 99;
    const DEFERRED_PIPELINES: u32 = 115;
    /// The entries, of one pipeline each, a device that blends from one
    /// source does not have: under the seven replacing and masking modes its
    /// three gradients are drawn isolated.
    const TWO_SOURCE_ENTRIES: usize = 21;

    /// The entries and pipelines of `device`'s deferred list.
    fn deferred_counts(device: &wgpu::Device) -> (usize, u32) {
        if device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
        {
            (DEFERRED_ENTRIES, DEFERRED_PIPELINES)
        } else {
            (
                DEFERRED_ENTRIES - TWO_SOURCE_ENTRIES,
                DEFERRED_PIPELINES - TWO_SOURCE_ENTRIES as u32,
            )
        }
    }

    /// Builds every deferred pipeline of `set` ahead of any frame, and
    /// answers how many pipelines that created.
    fn build_every_deferred(set: &mut PipelineSet, device: &wgpu::Device) -> u32 {
        set.deferred(device)
            .into_iter()
            .map(|which| set.build_deferred(device, which))
            .sum()
    }

    /// `PipelineSet::deferred` names each pipeline a set leaves to first use
    /// once, in the order the worker builds them, and building them leaves
    /// none: a second pass creates nothing. The counts are the ones the
    /// documents state.
    ///
    /// Red-check: make an arm of `PipelineSet::build_deferred` build without
    /// keeping its pipeline and the second pass creates it again; drop an
    /// entry from `PipelineSet::deferred` and the counts differ.
    #[test]
    fn building_every_deferred_pipeline_leaves_none_to_build() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("deferred pipelines")
        else {
            return;
        };
        let counted = std::cell::Cell::new(0);
        let mut set = PipelineSet::new(PipelineDevice::on_frame(&device, None, &counted), FORMAT);
        assert_eq!(
            counted.get(),
            FIRST_SET_PIPELINES,
            "the set a first frame draws with"
        );
        let deferred = set.deferred(&device);
        for (index, which) in deferred.iter().enumerate() {
            assert!(
                !deferred[..index].contains(which),
                "{which:?} is deferred twice"
            );
        }
        let (entries, pipelines) = deferred_counts(&device);
        assert_eq!(deferred.len(), entries);
        assert_eq!(
            deferred[0],
            DeferredPipeline::ClipMasks,
            "a rounded clip is the likeliest of the list"
        );
        let first_mode = deferred
            .iter()
            .find_map(|which| match which {
                DeferredPipeline::Shape(mode) => Some(*mode),
                _ => None,
            })
            .expect("a shape under a blend mode is deferred");
        assert_eq!(
            first_mode,
            BlendMode::Plus,
            "the likeliest mode comes first"
        );
        assert!(
            deferred[entries - 12..]
                .iter()
                .all(|which| matches!(which, DeferredPipeline::FilteredComposite(_))),
            "the costliest and rarest entries come last"
        );

        assert_eq!(build_every_deferred(&mut set, &device), pipelines);
        assert_eq!(
            set.take_pipeline_builds(),
            0,
            "a build ahead of the frames is no frame's"
        );
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    /// A set absorbs every pipeline a copy of it built further, so a frame
    /// that draws with the set builds none of them.
    ///
    /// Red-check: leave one cache out of `PipelineSet::absorb` (its
    /// destructuring still names it) and the pass after the absorb creates
    /// that cache's pipelines.
    #[test]
    fn a_set_absorbs_what_a_copy_of_it_built() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("absorbed pipelines")
        else {
            return;
        };
        let mut set = PipelineSet::new(PipelineDevice::uncached(&device), FORMAT);
        let mut grown = set.to_grow();
        assert_eq!(
            build_every_deferred(&mut grown, &device),
            deferred_counts(&device).1
        );
        set.absorb(grown);
        assert_eq!(build_every_deferred(&mut set, &device), 0);
    }

    /// A library that holds no set for a format takes the warm-up's grown
    /// set whole, and none of what the worker built is reported as a
    /// frame's build.
    ///
    /// Red-check: let `PipelineSet::build_deferred` leave its builds in the
    /// set's count and the library reports the worker's builds.
    #[test]
    fn a_library_adopts_a_grown_set_of_a_new_format_with_no_build_counted() {
        const SECOND: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("adopted pipelines")
        else {
            return;
        };
        let gpu = PipelineDevice::uncached(&device);
        let mut library = PipelineLibrary::new(gpu, FORMAT);
        let mut grown = PipelineSet::new(gpu, SECOND);
        assert!(build_every_deferred(&mut grown, &device) > 0);
        library.adopt(SECOND, grown);
        assert!(library.has(SECOND));
        assert_eq!(library.take_pipeline_builds(), 0);
    }

    /// A library a frame builds reports the whole set and the downsampler.
    ///
    /// Red-check: make the library in `PipelineLibrary::on_frame` through
    /// `PipelineDevice::ahead` and the frame reports one build fewer.
    #[test]
    fn a_library_a_frame_builds_reports_its_set_and_its_downsampler() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("library built on a frame")
        else {
            return;
        };
        let built = PipelineLibrary::on_frame(&device, None, FORMAT);
        assert_eq!(
            built.take_pipeline_builds(),
            FIRST_SET_PIPELINES + 1,
            "a library a frame builds whole reports the set and the downsampler"
        );
    }

    /// The copy of a set a warm-up grows holds none of the application's
    /// program pipelines, so a trim of the frame's set lets them go, and no
    /// build the frame's set has counted.
    ///
    /// Red-check: return a plain clone from `PipelineSet::to_grow` and the
    /// copy still counts the frame's builds.
    #[test]
    fn the_copy_a_warm_up_grows_carries_no_program_and_no_count() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("copy for a warm-up")
        else {
            return;
        };
        let mut set = PipelineSet::on_frame(&device, None, FORMAT);
        let program = flui_painting::paint::FragmentProgram::try_new(
            "kept_by_the_frame",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
                return vec4<f32>(0.0, 0.5, 0.0, 1.0);
            }",
            0,
        )
        .expect("a constant colour is a valid fragment program");
        set.precompile(&device, &program)
            .expect("the program compiles");
        let copy = set.to_grow();
        assert_eq!(copy.take_pipeline_builds(), 0);
        assert_eq!(
            copy.fragment_programs.as_ref().map(
                crate::pipelines::fragment_program::FragmentProgramPipelines::program_pipelines
            ),
            Some(0),
            "the program's pipeline stays with the frame's set"
        );
        assert_eq!(
            set.fragment_programs.as_ref().map(
                crate::pipelines::fragment_program::FragmentProgramPipelines::program_pipelines
            ),
            Some(1)
        );
    }
}

/// The depth state of an early-Z pass-2 pipeline: tested against the opaque
/// rectangles pass 1 wrote, never written, so translucent draws blend in the
/// order their batches are issued.
fn translucent_depth_test() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}
