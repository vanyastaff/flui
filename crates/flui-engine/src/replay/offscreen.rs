//! Offscreen layers: an opacity or compositing layer drawn into an
//! attachment of its own, which a segment of its parent shows.
//!
//! - `GpuReplay::render_items_to_offscreen` replays the items and the final
//!   segment of a layer, an image filter or a live surface
//!   into the attachment its caller bound, through the same item loop as the
//!   frame (`replay/items.rs`), with a transparent clear as the run's first
//!   load.
//! - `GpuReplay::flush_opacity_layer` draws a layer, and its colour filters
//!   over what it holds.

use super::{GpuReplay, ReplayContext};
use crate::{
    device::RenderTarget,
    error::Result,
    graph::PassTarget,
    pixel_space::AttachmentOrigin,
    record::command_ir::{
        DrawItem, DrawSegment, GroupClip, Hides, LayerFilterChain, PendingOpacityLayer,
        ShownContent,
    },
    record::{layer_share::pixels_of, stage_geometry::tight_attachment_bounds},
};

impl GpuReplay {
    /// Runs `draw` with the replay's attachment set to one of `size` texels
    /// whose texel (0, 0) is root pixel `origin`, in a context of that size,
    /// and puts the attachment and the binding of the caller's back after it.
    pub(super) fn over_attachment<R>(
        &mut self,
        origin: AttachmentOrigin,
        size: (u32, u32),
        ctx: &mut ReplayContext<'_>,
        draw: impl FnOnce(&mut Self, &mut ReplayContext<'_>) -> R,
    ) -> R {
        let outer_origin = std::mem::replace(&mut self.attachment_origin, origin);
        let outer_size = std::mem::replace(&mut self.uniform_size, size);
        let outer_binding = self.viewport_bind_group.clone();
        let drawn = draw(self, &mut ctx.for_attachment(size));
        self.attachment_origin = outer_origin;
        self.uniform_size = outer_size;
        self.viewport_bind_group = outer_binding;
        drawn
    }

    /// Replays `items` and then `tail` into `destination`, an attachment of
    /// `ctx.viewport_size` its caller bound: a layer's content, an image
    /// filter's input, a live surface of a 3D
    /// scene.
    ///
    /// The run's first pass clears the destination to `TRANSPARENT`, so only
    /// drawn pixels carry alpha, which the premultiplied composite of the
    /// result needs. Every later pass loads.
    ///
    /// The destination is sampleable, so a nested layer under a
    /// mode that reads what is under it can copy it: the pool and the frame
    /// graph make every texture with `TEXTURE_BINDING | COPY_SRC |
    /// RENDER_ATTACHMENT`.
    ///
    /// Text is a batch of its segment, so it is flushed into the destination
    /// with the segment and composited with it.
    pub(crate) fn render_items_to_offscreen(
        &mut self,
        items: &[DrawItem],
        tail: &DrawSegment,
        destination: RenderTarget<'_>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        if self.filter_attachment_depth != 0 {
            ctx.resources
                .admit_foreground_target(ctx.viewport_size, 1)?;
        }
        self.replay_items(
            items,
            Some(tail),
            ctx,
            crate::replay::items::ItemRun {
                target: destination,
                first_load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                ahead: None,
            },
        )
    }

    // =========================================================================
    // Opacity layers
    // =========================================================================

    /// Draws the content of an opacity layer, and of those that share its target, into the texture a
    /// later segment shows it from, with the opacity of the group: what overlaps inside the layer is
    /// faded once.
    pub(crate) fn flush_opacity_layer(
        &mut self,
        layer: &PendingOpacityLayer,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        if layer.shown_as.is_empty() {
            return Err(GroupClip::refusal(layer.composite_clip.as_ref()));
        }
        let Some((tight_origin, tight_dim)) =
            tight_attachment_bounds(layer.target(), self.attachment_origin, ctx.viewport_size)
        else {
            return Ok(());
        };

        let held = self.refused_masks.len();
        let frame_graph = ctx.replay_resources.frame_graph();
        let content = frame_graph.target(frame_graph.layer(layer.stage).0);
        self.over_attachment(tight_origin, tight_dim, ctx, |replay, ctx| {
            replay.render_items_to_offscreen(
                &layer.items,
                &layer.final_segment,
                RenderTarget::sampleable(&content.view, &content.texture),
                ctx,
            )
        })?;

        if !layer.filters.is_empty() {
            let passes = crate::filters::color_chain::fused_pass_count(layer.filters.len());
            if self.filter_attachment_depth != 0 {
                let work = (tight_dim.0 as usize)
                    .checked_mul(tight_dim.1 as usize)
                    .and_then(|pixels| pixels.checked_mul(layer.filters.len()))
                    .ok_or(crate::error::Error::PreparedResourceOverflow)?;
                ctx.resources.admit_effect_work(work)?;
                ctx.resources.admit_foreground_target(tight_dim, passes)?;
            }
            ctx.resources
                .reserve_prepared(crate::device::domain::PreparedCost::objects(
                    passes
                        .checked_mul(6)
                        .ok_or(crate::error::Error::PreparedResourceOverflow)?,
                ))?;
        }

        fold_layer_filter_chain(&layer.filters, layer.stage, content, ctx);
        self.withhold_unmasked(layer, held, ctx);
        Ok(())
    }

    /// Has the quads that show the contents of `layer`, just drawn, draw nothing over the pixels of a mask
    /// that was refused in it, whose place among [`Self::refused_masks`] is `from` or later: what a mask
    /// is to hide must not be shown whole (ADR-0467 §3). One that hides the layer around this one too goes on to it,
    /// with the pixels this one holds: its quad covers more, which the target around may show of another layer.
    fn withhold_unmasked(
        &mut self,
        layer: &PendingOpacityLayer,
        from: usize,
        ctx: &mut ReplayContext<'_>,
    ) {
        let held = pixels_of(layer.target());
        let mut at = from;
        while let Some(mask) = self.refused_masks.get_mut(at) {
            let hidden = mask.pixels.cut_to(held);
            for &content in &layer.shown_as {
                let graph = ctx.replay_resources.frame_graph_mut();
                graph.withhold_part(content, hidden);
            }
            mask.pixels = hidden;
            mask.hides = match mask.hides {
                Hides::ItsLayer => {
                    self.refused_masks.swap_remove(at);
                    continue;
                }
                Hides::TheLayerAroundToo => Hides::ItsLayer,
            };
            at += 1;
        }
    }
}

// ─── Color-filter chain fold ──────────────────────────────────────────────────

/// Folds a [`LayerFilterChain`] over `content` left to right, up to
/// [`crate::filters::color_chain::MAX_FUSED_COLOR_FILTERS`] filters a pass, each pass into the
/// target the frame graph bound to its step of the layer lowered as `stage`.
///
/// The frame graph aliases the steps, so a chain of any length binds at most
/// two textures of the layer's size beside the content.
fn fold_layer_filter_chain(
    filters: &LayerFilterChain,
    stage: Option<crate::graph::frame::StageId>,
    content: PassTarget,
    ctx: &mut ReplayContext<'_>,
) {
    let ReplayContext {
        device,
        pipelines,
        resources,
        replay_resources,
        encoder,
        ..
    } = ctx.reborrow();
    let mut acc = content;
    for (index, chunk) in filters
        .chunks(crate::filters::color_chain::MAX_FUSED_COLOR_FILTERS)
        .enumerate()
    {
        let frame_graph = replay_resources.frame_graph();
        let next = frame_graph.target(frame_graph.layer(stage).1[index]);
        crate::filters::color_chain::apply_color_chain(
            chunk,
            &acc.view,
            &next,
            pipelines.filters(device).color_chain(),
            resources.uniform_pool_mut(),
            device,
            encoder,
        );
        acc = next;
    }
}
