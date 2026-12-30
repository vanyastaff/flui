//! 3D scenes drawn into an image the 2D frame composites: PBR meshes
//! ([`Scene3d`](flui_painting::scene3d::Scene3d)) and 2D cards in perspective
//! ([`CardScene3d`](flui_painting::scene3d::CardScene3d)).
//!
//! Both run the passes of [`passes`] (ADR-0542). A `Scene3d` is prepared into a
//! recording ([`pbr`]), which the frame's encoder or the encode worker
//! ([`ahead`]) encodes; the cards draw in place ([`cards`]).
//!
//! Shader modules are compiled upfront and 3D render pipelines are built lazily
//! on first 3D draw and cached for the lifetime of [`PipelineSet`](crate::replay::pipeline_set::PipelineSet).

mod ahead;
mod batches;
mod bent;
mod bindings;
mod cutouts;
mod dfg;
mod environments;
#[cfg(all(test, feature = "testing"))]
pub(crate) use dfg::sample_dfg;
mod card_batches;
mod cards;
mod frame_data;
mod instances;
mod kept;
mod kept_targets;
mod lighting;
mod materials;
mod passes;
mod pbr;
mod pipelines;
mod recording;
mod resources;
mod shadow_atlas;
mod shadows;
mod uniforms;
mod visibility;

pub(crate) use ahead::{ScenesAhead, join_scenes_ahead};
pub(crate) use kept::{ResolvedImage, SceneImageCache, SceneImageHolder, UnlentCaches};
pub(crate) use pipelines::Scene3dPipelines;
pub(crate) use recording::Scene3dRecording;
pub(crate) use resources::Scene3dResources;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Image};

use crate::{
    device::{RenderTarget, encode_worker::SideRecording, encoder::FrameEncoder},
    error::Result,
    record::instancing::TextureInstance,
    replay::{GpuReplay, GroupCompositeSpec, ReplayContext},
    resources::{
        GpuResources,
        image_range::ImageRangeBinding,
        texture_cache::{
            CachedTexture, TexelRoute, TextureKey, TextureLoadError, WholeImageReader,
        },
        texture_pool::PooledTexture,
    },
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The WBOIT accumulation target: the weighted premultiplied colour summed in
/// `rgb`, and in `a` how much of what is behind still shows.
const WBOIT_ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The WBOIT weight target: the sum of the weighted alphas, which the resolve
/// divides the accumulated colour by.
const WBOIT_WEIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// What both WBOIT targets are cleared to: no colour, no weight, and all of what
/// is behind showing.
const WBOIT_CLEAR: wgpu::Color = wgpu::Color::BLACK;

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

impl SpatialViewport {
    /// The width over the height the camera projects onto.
    pub(super) fn aspect(&self) -> f64 {
        crate::record::spatial::camera_aspect(self.logical, self.px)
    }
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
        op: &SpatialOp,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<PreparedScene3d>> {
        if !op.draws_anything() {
            return Ok(None);
        }
        let viewport = spatial_viewport(op);
        let SpatialPayload::Scene3d {
            scene,
            live_surfaces,
            instance_surfaces,
        } = &op.payload
        else {
            return Ok(None);
        };
        self.prepare_scene3d(scene, live_surfaces, instance_surfaces, viewport, ctx)
            .map(Some)
    }

    /// Draws `op`. `prepared` is the texture a scene prepared ahead of the walk
    /// resolves into ([`ScenesAhead`]); without it the scene is prepared and
    /// recorded here, in the walk's encoder.
    pub(crate) fn replay_spatial(
        &mut self,
        op: &SpatialOp,
        prepared: Option<ResolvedImage>,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        if !op.draws_anything() {
            return Ok(());
        }
        if op.clamped > 0 {
            note_clamped(ctx.replay_resources, op.clamped);
        }
        let vp = spatial_viewport(op);

        let resolved_1x = match (prepared, &op.payload) {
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
                let prepared =
                    self.prepare_scene3d(scene, live_surfaces, instance_surfaces, vp, ctx)?;
                if let Some(mut recording) = prepared.recording {
                    recording.record(ctx.device, ctx.encoder);
                    ctx.replay_resources
                        .scene3d_mut()
                        .spare_recordings
                        .push(recording);
                }
                // Recorded in place, ahead of every later use of the pool.
                ctx.replay_resources.release_scene3d_live(held_from);
                prepared.resolved
            }
            (
                None,
                SpatialPayload::CardScene3d {
                    group,
                    card_surfaces,
                    cards,
                },
            ) => ResolvedImage::Pooled(self.render_card_scene3d(
                group,
                card_surfaces,
                cards,
                vp,
                ctx,
            )?),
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
            return self.composite_group_texture(
                resolved_1x.view(),
                GroupCompositeSpec {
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
                    scissor: op.scissor,
                    foreground_is_coverage: false,
                    never_clamps: false,
                },
                ctx,
                target,
            );
        }

        let unclipped = crate::record::clip_chain::ClipChain::default();
        let chain = op.clip.as_ref().map_or(&unclipped, |c| &c.chain);
        let prev_size = std::mem::replace(&mut self.uniform_size, ctx.viewport_size);
        let binding = self.prepare_clip_binding(
            chain,
            crate::replay::clip::MaskFootprint::from_scissor(
                op.scissor,
                ctx.viewport_size,
                self.attachment_origin,
            ),
            ctx,
        );
        self.uniform_size = prev_size;
        self.viewport_bind_group = binding?;

        self.texture_batch.clear();
        let quad_inst = TextureInstance::new(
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
        let drawn = self.flush_texture_batch_premultiplied_with_mode_and_clip(
            crate::replay::TextureBatchDraw {
                mode: BlendMode::SrcOver,
                target,
                texture_view: resolved_1x.view(),
                range: None,
                route: crate::resources::texture_cache::TexelRoute::Sampled,
                sampling: wgpu::FilterMode::Linear,
                scissor: op.scissor,
                bends: false,
            },
            None,
            ctx,
        );
        if !chain.is_unclipped()
            && let Ok(unclipped_bg) =
                self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        drawn
    }

    /// Draws each of `surfaces` that `levels_of` answers levels for, by its index and size, into level
    /// zero of a pooled texture of that size and as many levels, which
    /// `textures` holds under the same index. The levels after it are the caller's to draw.
    pub(super) fn rasterize_live_surfaces(
        &mut self,
        surfaces: &[IsolatedSurface],
        levels_of: impl Fn(usize, (u32, u32)) -> Option<u32>,
        textures: &mut Vec<Option<PooledTexture>>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        textures.clear();
        for (index, surface) in surfaces.iter().enumerate() {
            let dim = (surface.width.max(1), surface.height.max(1));
            let Some(levels) = levels_of(index, dim) else {
                textures.push(None);
                continue;
            };
            let texture = ctx.resources.layer_texture_pool_mut().acquire_chain(
                dim.0,
                dim.1,
                ctx.surface_format,
                levels,
            );
            self.over_attachment(
                crate::pixel_space::AttachmentOrigin::ROOT,
                dim,
                ctx,
                |replay, ctx| {
                    replay.render_items_to_offscreen(
                        &surface.items,
                        &surface.final_segment,
                        RenderTarget::sampleable(texture.target(), texture.texture()),
                        ctx,
                    )
                },
            )?;
            textures.push(Some(texture));
        }
        Ok(())
    }
}

/// A pooled image of `px` pixels cleared to `clear`: what a scene shows on a
/// device that draws no 3D.
fn cleared_image(
    label: &'static str,
    px: (u32, u32),
    format: wgpu::TextureFormat,
    clear: wgpu::Color,
    resources: &mut GpuResources,
    encoder: &mut FrameEncoder,
) -> PooledTexture {
    let image = resources
        .layer_texture_pool_mut()
        .acquire(px.0, px.1, format);
    let _clear_pass = encoder.begin_render_pass(
        label,
        &wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: image.view(),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        },
    );
    image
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

/// The texture of an image shown as a colour in a 3D scene.
pub(super) struct ColorTexture {
    pub(super) view: wgpu::TextureView,
    pub(super) range: Option<ImageRangeBinding>,
    /// Whether its colours are multiplied by their alpha, or every texel is opaque: the sampler
    /// then interpolates them without the colour of a transparent texel.
    pub(super) is_premultiplied: bool,
    /// Whether the levels after the first hold how much of a cut-out is there.
    pub(super) holds_shares: bool,
}

/// The texture of `key` as a colour, `None` where it did not load: the one an image shader tiles,
/// premultiplied but where the texels cannot be (ADR-0501 §1), or what else a material asks for.
pub(super) fn load_color_texture(
    resources: &mut GpuResources,
    key: TextureKey,
) -> Option<ColorTexture> {
    load_whole(resources, key, |cached| ColorTexture {
        view: cached.view.clone(),
        range: cached.range.clone(),
        is_premultiplied: cached.route() == TexelRoute::Sampled,
        holds_shares: cached.holds_shares,
    })
}

/// The texture of `image` as data (a normal, a metallic-roughness map), whose alpha multiplies
/// nothing; `None` where it did not load.
pub(super) fn load_data_texture(
    resources: &mut GpuResources,
    image: &Image,
) -> Option<wgpu::TextureView> {
    load_whole(resources, TextureKey::as_given(image, true), |cached| {
        cached.view.clone()
    })
}

fn load_whole<T>(
    resources: &mut GpuResources,
    key: TextureKey,
    read: impl FnOnce(&CachedTexture) -> T,
) -> Option<T> {
    let (cache, ledger) = resources.texture_cache_and_memory_mut();
    match cache.load_admitted(key, ledger) {
        Ok(cached) => Some(read(cached)),
        // The cache warned once when it stored the refusal.
        Err(TextureLoadError::Refused(_)) => None,
        // The image has no texels to sample. Reported when the frame is finished.
        Err(error) => {
            cache.note_unsampled(WholeImageReader::Material, error);
            None
        }
    }
}
