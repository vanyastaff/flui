//! `RenderGraph`-scheduled execution for `3D-in-2D` PBR scenes ([`Scene3d`])
//! and `2D-in-3D` perspective `Mat4` card groups ([`CardScene3d`]).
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
mod record;
mod recording;
mod resources;
mod uniforms;

pub(crate) use ahead::{ScenesAhead, join_scenes_ahead};
pub(crate) use kept::{ResolvedImage, SceneImageCache, SceneImageHolder, UnlentCaches};
pub(crate) use pipelines::Scene3dPipelines;
pub(crate) use record::record_spatial_draw;
pub(crate) use recording::Scene3dRecording;
pub(crate) use resources::Scene3dResources;

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{BlendMode, Image},
    scene3d::{CardScene3d, Scene3d},
};

use crate::{
    error::Result,
    frame::RenderTarget,
    frame::encode_worker::SideRecording,
    pipelines::set::PipelineSet,
    record::{
        command_ir::{
            DrawItem, GroupClip, LayerFilterChain, PendingOpacityLayer, ScissorRect, SealedSegment,
        },
        instancing::TextureInstance,
    },
    replay::GpuReplay,
    resources::{GpuResources, texture_pool::PooledTexture},
};

const SHADOW_MAP_SIZE: u32 = 1024;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const WBOIT_ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WBOIT_REVEAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Self-contained 2D offscreen recording produced at record time for a live 2D
/// `DisplayList` texture on a 3D PBR mesh or a `Card3d`.
pub(crate) struct IsolatedSurface {
    pub(crate) items: Vec<DrawItem>,
    pub(crate) final_segment: SealedSegment,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Prepared `3D-in-2D` or `2D-in-3D` operation stored in `DrawItem::Spatial`.
pub(crate) enum SpatialPayload {
    Scene3d {
        scene: Arc<Scene3d>,
        /// Deduplicated live 2D surfaces referenced by `instance_surfaces`.
        live_surfaces: smallvec::SmallVec<[Option<IsolatedSurface>; 2]>,
        /// Per-instance index into `live_surfaces` (`None` when using an `Image` or solid color).
        instance_surfaces: smallvec::SmallVec<[Option<u16>; 16]>,
    },
    CardScene3d {
        group: Arc<CardScene3d>,
        /// Deduplicated live 2D card surfaces referenced by `card_surface_indices`.
        card_surfaces: smallvec::SmallVec<[Option<IsolatedSurface>; 2]>,
        /// Per-card index into `card_surfaces` (`None` when sampling a plain `Image`).
        card_surface_indices: smallvec::SmallVec<[Option<u16>; 16]>,
    },
}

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

/// Ordered `DrawItem::Spatial` command recorded into `FramePainter::draw_order`.
pub(crate) struct SpatialOp {
    pub(crate) payload: SpatialPayload,
    /// Destination quad origin + X axis `[ox, oy, ax_x, ax_y]` in device pixels.
    pub(crate) origin_and_x: [f32; 4],
    /// Destination quad Y axis `[ay_x, ay_y]` in device pixels.
    pub(crate) axis_y: [f32; 2],
    /// Pixel dimensions `(width, height)` of the offscreen 3D viewport.
    pub(crate) viewport_px: (u32, u32),
    /// Logical `(width, height)` of `dst` for camera aspect/perspective calibration.
    pub(crate) logical_size: (f64, f64),
    /// Whether the quad lies on whole device pixels at the viewport's size, on the
    /// device grid at rest or under a moving pure translation: the image composites
    /// texel for texel, sampled nearest. A moving scale, rotation or shear takes the
    /// grid off, and the image composites through the linear, mapped path
    /// (ADR-0473 §3).
    pub(crate) pixel_exact: bool,
    /// How many of the op's textures (its viewport, its cards' surfaces, its
    /// materials' live picture surfaces) were recorded smaller than asked, at the
    /// size limit; counted each time the op is drawn (ADR-0473 §4).
    pub(crate) clamped: u32,
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: Option<GroupClip>,
    pub(crate) attachment_to_root: [f64; 6],
}

impl SpatialOp {
    /// Whether replay draws the op: a viewport of some extent. A group's
    /// opacity reaches a scene through its layer. The walk and the preparation
    /// ahead of it both ask this.
    pub(crate) fn draws_anything(&self) -> bool {
        let (vp_w, vp_h) = self.viewport_px;
        vp_w != 0 && vp_h != 0
    }

    fn viewport(&self) -> SpatialViewport {
        SpatialViewport {
            px: self.viewport_px,
            logical: self.logical_size,
        }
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
        let viewport = op.viewport();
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
            note_clamped(ctx.resources, op.clamped);
        }
        let vp = op.viewport();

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
                let held_from = ctx.resources.scene3d().held_live.len();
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
                    ctx.resources.scene3d_mut().spare_recordings.push(recording);
                }
                // Recorded in place, ahead of every later use of the pool.
                ctx.resources.release_scene3d_live(held_from);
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
            encoder,
            ..
        } = ctx;
        let device = *device;
        let queue = *queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::frame::encoder::FrameEncoder = encoder;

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
fn note_clamped(resources: &mut GpuResources, textures: u32) {
    resources
        .scene3d_mut()
        .count_viewports_clamped(u64::from(textures));
    if resources.scene_images_mut().drawing_mut().first_clamp() {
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
