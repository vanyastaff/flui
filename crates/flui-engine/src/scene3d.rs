//! Unified `RenderGraph` execution for `3D-in-2D` PBR scenes ([`Scene3d`]) and
//! `2D-in-3D` perspective `Mat4` card groups ([`SpatialScene2d`]).
//!
//! Render pipelines (`SCENE3D_SHADOW_DEPTH`, `SCENE3D_PBR`,
//! `SCENE3D_PROJECTIVE_CARD`, and `SCENE3D_WBOIT_RESOLVE`) are AOT-compiled at
//! [`PipelineSet`](crate::pipelines::set::PipelineSet) construction so zero
//! shader modules or pipelines are compiled during frame execution.

mod cards;
mod pbr;
mod pipelines;
mod record;
mod resources;
mod uniforms;

pub(crate) use pipelines::Scene3dPipelines;
pub(crate) use record::record_spatial_draw;
pub(crate) use resources::Scene3dResources;

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{BlendMode, Image},
    spatial3d::{Scene3d, SpatialScene2d},
};

use crate::{
    error::Result,
    frame::RenderTarget,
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

/// Self-contained 2D offscreen sub-recording produced at record time for a live
/// 2D `DisplayList` texture on a 3D PBR mesh or a `ProjectedCard2d`.
pub(crate) struct RecordedSubSurface {
    pub(crate) items: Vec<DrawItem>,
    pub(crate) final_segment: SealedSegment,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Prepared `3D-in-2D` or `2D-in-3D` operation stored in `DrawItem::Spatial`.
pub(crate) enum SpatialPayload {
    Scene3d {
        scene: Arc<Scene3d>,
        live_surfaces: Vec<Option<RecordedSubSurface>>,
    },
    Spatial2d {
        group: Arc<SpatialScene2d>,
        card_surfaces: Vec<Option<RecordedSubSurface>>,
    },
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
    pub(crate) opacity: f32,
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: Option<GroupClip>,
    pub(crate) attachment_to_root: [f64; 6],
}

impl GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "GPU replay passes disjoint frame borrows into 3D/spatial execution"
    )]
    pub(crate) fn replay_spatial(
        &mut self,
        op: &mut SpatialOp,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let (vp_w, vp_h) = op.viewport_px;
        if vp_w == 0 || vp_h == 0 || op.opacity <= 0.0 {
            return Ok(());
        }

        let resolved_1x = match &mut op.payload {
            SpatialPayload::Scene3d {
                scene,
                live_surfaces,
            } => self.render_scene_3d_to_transient(
                scene,
                live_surfaces,
                (vp_w, vp_h),
                op.logical_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            )?,
            SpatialPayload::Spatial2d {
                group,
                card_surfaces,
            } => self.render_spatial_2d_to_transient(
                group,
                card_surfaces,
                (vp_w, vp_h),
                op.logical_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            )?,
        };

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
            return self.composite_group_texture_mapped(
                resolved_1x,
                bounds,
                [0.0, 0.0, 1.0, 1.0],
                wgpu::FilterMode::Linear,
                op.opacity,
                [1.0, 1.0, 1.0],
                BlendMode::SrcOver,
                op.clip.as_ref(),
                op.attachment_to_root,
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
                target,
                op.scissor,
            );
        }

        let unclipped = crate::record::clip_chain::ClipChain::default();
        let chain = op.clip.as_ref().map_or(&unclipped, |c| &c.chain);
        let prev_size = std::mem::replace(&mut self.uniform_size, viewport_size);
        let binding = self.prepare_clip_binding_with_mapping(
            op.attachment_to_root,
            None,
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
        self.viewport_bind_group = binding?;

        let o = op.opacity.clamp(0.0, 1.0);
        self.texture_batch.clear();
        let quad_inst = TextureInstance::with_uv_tint_f32(
            Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [o, o, o, o],
        )
        .with_quad(
            [op.origin_and_x[0], op.origin_and_x[1]],
            [op.origin_and_x[2], op.origin_and_x[3]],
            op.axis_y,
        );
        let _ = self.texture_batch.add(quad_inst);
        self.flush_texture_batch_premultiplied_with_mode_and_clip(
            BlendMode::SrcOver,
            None,
            device,
            queue,
            pipelines,
            resources,
            viewport_size,
            encoder,
            target.view,
            resolved_1x.view(),
            wgpu::FilterMode::Linear,
            op.scissor,
        );
        if !chain.is_unclipped()
            && let Ok(unclipped_bg) = self.prepare_unclipped_binding(device, pipelines, resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "replays a self-contained 2D DisplayList sub-surface into a PooledTexture"
    )]
    pub(super) fn rasterize_sub_surface(
        &mut self,
        sub: RecordedSubSurface,
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PooledTexture> {
        let dim = (sub.width.max(1), sub.height.max(1));
        let prev_origin = std::mem::take(&mut self.attachment_origin);
        let prev_size = std::mem::replace(&mut self.uniform_size, dim);
        let prev_bg = self.viewport_bind_group.clone();

        let mut layer = PendingOpacityLayer {
            items: sub.items,
            final_segment: sub.final_segment,
            opacity: 1.0,
            tint_rgb: [1.0; 3],
            bounds: Rect::from_xywh(0.0, 0.0, f64::from(dim.0), f64::from(dim.1)),
            blend: BlendMode::SrcOver,
            filters: LayerFilterChain::default(),
            composite_clip: None,
        };
        let out = self.render_layer_to_offscreen(
            &mut layer,
            dim,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
        );
        self.attachment_origin = prev_origin;
        self.uniform_size = prev_size;
        self.viewport_bind_group = prev_bg;
        out
    }
}

pub(super) fn load_material_image(
    resources: &mut GpuResources,
    image: &Image,
) -> Option<wgpu::TextureView> {
    resources
        .texture_cache_mut()
        .load_image_with_options(image, true)
        .ok()
        .map(|cached| cached.view.clone())
}
