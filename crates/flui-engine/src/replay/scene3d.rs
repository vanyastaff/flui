//! `RenderGraph`-scheduled execution for `3D-in-2D` PBR scenes ([`Scene3d`](flui_painting::scene3d::Scene3d))
//! and `2D-in-3D` perspective `Mat4` card groups ([`CardScene3d`](flui_painting::scene3d::CardScene3d)).
//!
//! Shader modules are compiled upfront and 3D render pipelines are built lazily
//! on first 3D draw and cached for the lifetime of [`PipelineSet`].

mod ahead;
mod batches;
mod bindings;
mod dfg;
#[cfg(all(test, feature = "testing"))]
pub(crate) use dfg::sample_dfg;
mod cards;
mod frame_data;
mod kept;
mod lighting;
mod pbr;
mod pipelines;
mod recording;
mod resources;
mod uniforms;

pub(crate) use ahead::{ScenesAhead, join_scenes_ahead};
pub(crate) use kept::{ResolvedImage, SceneImageCache, SceneImageHolder, UnlentCaches};
pub(crate) use pipelines::Scene3dPipelines;
pub(crate) use recording::Scene3dRecording;
pub(crate) use resources::Scene3dResources;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Image};

use crate::{
    device::{RenderTarget, encode_worker::SideRecording},
    error::Result,
    record::{
        command_ir::{LayerFilterChain, PendingOpacityLayer},
        instancing::TextureInstance,
    },
    replay::GpuReplay,
    replay::pipeline_set::PipelineSet,
    resources::{GpuResources, texture_pool::PooledTexture},
};

const SHADOW_MAP_SIZE: u32 = 1024;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const WBOIT_ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WBOIT_REVEAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub(crate) use crate::record::spatial::{IsolatedSurface, SpatialOp, SpatialPayload};

/// A scene whose live surfaces are rasterized and whose passes are prepared:
/// the image its passes resolve into, and the recording that encodes them,
/// `None` when the device draws no 3D and the texture was cleared instead, or
/// when the image is one its slot kept (ADR-0473).
pub(crate) struct PreparedScene3d {
    pub(crate) resolved: ResolvedImage,
    pub(crate) recording: Option<Scene3dRecording>,
}

/// Offscreen pixel extent and logical viewport dimensions for a 3D pass.
#[derive(Clone, Copy)]
pub(super) struct SpatialViewport {
    pub(super) px: (u32, u32),
    pub(super) logical: (f64, f64),
}

fn spatial_viewport(op: &SpatialOp) -> SpatialViewport {
    SpatialViewport {
        px: op.viewport_px,
        logical: op.logical_size,
    }
}

impl GpuReplay {
    /// Prepares a top-level `Scene3d` ahead of the walk: its live surfaces
    /// rasterized, its resolved texture acquired, its passes in a recording
    /// for the caller to dispatch. `None` for any other op, or one replay skips.
    pub(crate) fn prepare_spatial(
        &mut self,
        op: &mut SpatialOp,
        segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> Result<Option<PreparedScene3d>> {
        if !op.draws_anything() {
            return Ok(None);
        }
        let viewport = spatial_viewport(op);
        let SpatialPayload::Scene3d {
            scene,
            live_surfaces,
            instance_surfaces,
        } = &mut op.payload
        else {
            return Ok(None);
        };
        self.prepare_scene3d(
            scene,
            live_surfaces,
            instance_surfaces,
            viewport,
            segment_pool,
            ctx,
        )
        .map(Some)
    }

    /// Draws `op`. `prepared` is the texture a scene prepared ahead of the walk
    /// resolves into ([`ScenesAhead`]); without it the scene is prepared and
    /// recorded here, in the walk's encoder.
    pub(crate) fn replay_spatial(
        &mut self,
        op: &mut SpatialOp,
        prepared: Option<ResolvedImage>,
        segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        if !op.draws_anything() {
            if let Some(resolved) = prepared {
                resolved.give_back(ctx.resources.layer_texture_pool_mut());
            }
            return Ok(());
        }
        if op.clamped > 0 {
            note_clamped(ctx.replay_resources, op.clamped);
        }
        let vp = spatial_viewport(op);

        let resolved_1x = match (prepared, &mut op.payload) {
            (Some(resolved), _) => resolved,
            (
                None,
                SpatialPayload::Scene3d {
                    scene,
                    live_surfaces,
                    instance_surfaces,
                },
            ) => {
                let held_from = ctx.replay_resources.scene3d().held_live.len();
                let prepared = self.prepare_scene3d(
                    scene,
                    live_surfaces,
                    instance_surfaces,
                    vp,
                    segment_pool,
                    ctx,
                )?;
                if let Some(mut recording) = prepared.recording {
                    recording.record(ctx.device, ctx.encoder);
                    ctx.replay_resources
                        .scene3d_mut()
                        .spare_recordings
                        .push(recording);
                }
                // Recorded in place, ahead of every later use of the pool.
                ctx.replay_resources
                    .release_scene3d_live(held_from, ctx.resources.layer_texture_pool_mut());
                prepared.resolved
            }
            (
                None,
                SpatialPayload::CardScene3d {
                    group,
                    card_surfaces,
                    card_surface_indices,
                },
            ) => ResolvedImage::Pooled(self.render_card_scene3d_to_transient(
                group,
                card_surfaces,
                card_surface_indices,
                vp,
                segment_pool,
                ctx,
            )?),
        };

        let viewport_size = ctx.viewport_size;
        let surface_format = ctx.surface_format;
        let crate::replay::ReplayContext {
            device,
            queue,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = ctx;
        let device = *device;
        let queue = *queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::device::encoder::FrameEncoder = encoder;

        let is_axis_aligned = op.origin_and_x[3].abs() <= 1e-4
            && op.axis_y[0].abs() <= 1e-4
            && op.origin_and_x[2] > 0.0
            && op.axis_y[1] > 0.0;

        if is_axis_aligned {
            let bounds = Rect::from_xywh(
                f64::from(op.origin_and_x[0]),
                f64::from(op.origin_and_x[1]),
                f64::from(op.origin_and_x[2]),
                f64::from(op.axis_y[1]),
            );
            let composited = self.composite_group_texture_mapped(
                resolved_1x.view(),
                crate::replay::GroupCompositeSpec {
                    bounds,
                    uv: [0.0, 0.0, 1.0, 1.0],
                    // On whole pixels at the image's size, each pixel takes its
                    // texel; between pixels, the image is resampled.
                    foreground_sampling: if op.pixel_exact {
                        wgpu::FilterMode::Nearest
                    } else {
                        wgpu::FilterMode::Linear
                    },
                    opacity: 1.0,
                    tint: [1.0, 1.0, 1.0],
                    mode: BlendMode::SrcOver,
                    clip: op.clip.as_ref(),
                    attachment_to_root: op.attachment_to_root,
                    scissor: op.scissor,
                    foreground_is_coverage: false,
                },
                &mut crate::replay::ReplayContext {
                    viewport_size,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    replay_resources,
                    path_cache: None,
                    encoder,
                },
                target,
            );
            resolved_1x.give_back(resources.layer_texture_pool_mut());
            return composited;
        }

        let unclipped = crate::record::clip_chain::ClipChain::default();
        let chain = op.clip.as_ref().map_or(&unclipped, |c| &c.chain);
        let prev_size = std::mem::replace(&mut self.uniform_size, viewport_size);
        let binding = self.prepare_clip_binding_with_mapping(
            op.attachment_to_root,
            false,
            chain,
            false,
            crate::replay::clip::MaskFootprint::from_scissor(
                op.scissor,
                viewport_size,
                self.attachment_origin,
            ),
            viewport_size,
            device,
            pipelines,
            resources,
            encoder,
        );
        self.uniform_size = prev_size;
        self.viewport_bind_group = match binding {
            Ok(bg) => bg,
            Err(err) => {
                resolved_1x.give_back(resources.layer_texture_pool_mut());
                return Err(err);
            }
        };

        self.texture_batch.clear();
        let quad_inst = TextureInstance::with_uv_tint_f32(
            Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 4],
        )
        .with_quad(
            [op.origin_and_x[0], op.origin_and_x[1]],
            [op.origin_and_x[2], op.origin_and_x[3]],
            op.axis_y,
        );
        let _ = self.texture_batch.add(quad_inst);
        self.flush_texture_batch_premultiplied_with_mode_and_clip(
            crate::replay::TextureBatchDraw {
                mode: BlendMode::SrcOver,
                target,
                texture_view: resolved_1x.view(),
                range: None,
                sampling: crate::replay::BatchSampling::Linear,
                scissor: op.scissor,
            },
            None,
            &mut crate::replay::ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                replay_resources,
                path_cache: None,
                encoder,
            },
        );
        resolved_1x.give_back(resources.layer_texture_pool_mut());
        if !chain.is_unclipped()
            && let Ok(unclipped_bg) = self.prepare_unclipped_binding(device, pipelines, resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        Ok(())
    }

    pub(super) fn rasterize_isolated_surface(
        &mut self,
        sub: IsolatedSurface,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> Result<PooledTexture> {
        let dim = (sub.width.max(1), sub.height.max(1));
        let prev_origin = std::mem::replace(
            &mut self.attachment_origin,
            crate::pixel_space::AttachmentOrigin::ROOT,
        );
        let prev_size = std::mem::replace(&mut self.uniform_size, dim);
        let prev_bg = self.viewport_bind_group.clone();

        let mut layer = PendingOpacityLayer {
            items: sub.items,
            final_segment: sub.final_segment,
            opacity: 1.0,
            bounds: Rect::from_xywh(0.0, 0.0, f64::from(dim.0), f64::from(dim.1)),
            blend: BlendMode::SrcOver,
            filters: LayerFilterChain::default(),
            composite_clip: None,
            stage: None,
        };
        let surface =
            ctx.resources
                .layer_texture_pool_mut()
                .acquire(dim.0, dim.1, ctx.surface_format);
        let out = self.render_layer_to_offscreen(
            &mut layer,
            RenderTarget::sampleable(surface.view(), surface.texture()),
            dim,
            ctx.surface_format,
            ctx.device,
            ctx.queue,
            ctx.pipelines,
            ctx.resources,
            ctx.replay_resources,
            ctx.path_cache,
            ctx.encoder,
            segment_pool.as_deref_mut(),
        );
        self.attachment_origin = prev_origin;
        self.uniform_size = prev_size;
        self.viewport_bind_group = prev_bg;
        if let Some(pool) = segment_pool {
            pool.park_segment(layer.final_segment.into_boxed());
        }
        match out {
            Ok(()) => Ok(surface),
            Err(error) => {
                ctx.resources.layer_texture_pool_mut().release(surface);
                Err(error)
            }
        }
    }
}

/// Counts `textures` of a drawn op recorded at the size limit; the first of the
/// drawing slot warns.
fn note_clamped(replay_resources: &mut crate::replay::ReplayResources, textures: u32) {
    replay_resources
        .scene3d_mut()
        .count_viewports_clamped(u64::from(textures));
    if replay_resources
        .scene_images_mut()
        .drawing_mut()
        .first_clamp()
    {
        tracing::warn!(
            event = "scene3d_viewport_clamped",
            textures,
            "a 3D viewport or 2D surface is larger than the texture size limit \
             (at most 4096 a side): it is drawn smaller and magnified"
        );
    }
}

pub(super) fn load_material_color_image(
    resources: &mut GpuResources,
    image: &Image,
) -> Option<(
    wgpu::TextureView,
    Option<crate::resources::image_range::ImageRangeBinding>,
)> {
    let (cache, ledger) = resources.texture_cache_and_memory_mut();
    match cache.load_image_admitted(image, true, ledger) {
        Ok(cached) => Some((cached.view.clone(), cached.range.clone())),
        // The cache warned once when it stored the refusal.
        Err(crate::resources::texture_cache::TextureLoadError::Refused(_)) => None,
        // An image larger than the texture side is tiled only by an image
        // draw; a material samples one texture. Reported when the frame is
        // finished.
        Err(error) => {
            cache.note_unsampled(
                crate::resources::texture_cache::WholeImageReader::Material,
                error,
            );
            None
        }
    }
}

pub(super) fn load_material_image(
    resources: &mut GpuResources,
    image: &Image,
) -> Option<wgpu::TextureView> {
    load_material_color_image(resources, image).map(|(view, _)| view)
}
