//! Replay of a `DrawItem::Filter` on the frame graph (ADR-0429).
//!
//! The filter's content draws into its input transient, each pass of its
//! chain reads the texture the pass before it wrote and writes the next, and
//! the last is composited into the attachment the item draws into. Every
//! texture is a transient the frame lowering declared and bound before
//! replay, so a filter acquires nothing and returns nothing to the pool: its
//! textures alias with every other offscreen stage of the frame.

use flui_foundation::geometry::Rect;

use super::{GpuReplay, ReplayContext, composite::GroupCompositeSpec, filter_chain as chain};
use crate::{
    device::RenderTarget,
    error::Result,
    filters::blur::BlurTerminal,
    graph::PassTarget,
    record::batches::SegmentPool,
    record::command_ir::PendingOpacityLayer,
    record::command_ir::{FilterFrame, FilterOp, ImageFilterPass, LayerFilterChain},
    resources::GpuResources,
};

impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `ctx.viewport_size`: its
    /// content into the input, its chain, and the composite of the result.
    pub(crate) fn replay_filter(
        &mut self,
        op: &mut FilterOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        segment_pool: Option<&mut SegmentPool>,
    ) -> Result<()> {
        // Admission refuses a frame past the device's texture limit before
        // the frame graph's textures are read; the lowering declares no stage
        // for such a filter.
        admit_foreground_filter(
            ctx.device,
            ctx.resources,
            op.fb_dim,
            &op.passes,
            &op.pass_frames,
        )?;
        let frame_graph = ctx.replay_resources.frame_graph();
        let input = frame_graph.target(frame_graph.filter(op.stage).0);
        self.render_filter_input(op, &input, ctx, segment_pool)?;
        ctx.pipelines.ensure_filters(ctx.device);
        let Some(output) = self.apply_image_filter_passes(op, input, ctx)? else {
            // A program filter pass failed closed (missing slot image or
            // pipeline failure): draw nothing for the content it covers
            // (ADR-0467 §3).
            return Ok(());
        };

        let out_fb = op.output_fb();
        let dst_rect = op.output_support;
        let uv = [
            ((dst_rect.left() - out_fb.origin.x as f64) / f64::from(out_fb.dim.0)) as f32,
            ((dst_rect.top() - out_fb.origin.y as f64) / f64::from(out_fb.dim.1)) as f32,
            ((dst_rect.right() - out_fb.origin.x as f64) / f64::from(out_fb.dim.0)) as f32,
            ((dst_rect.bottom() - out_fb.origin.y as f64) / f64::from(out_fb.dim.1)) as f32,
        ];
        self.composite_group_texture(
            &output.view,
            GroupCompositeSpec {
                bounds: dst_rect,
                uv,
                foreground_sampling: wgpu::FilterMode::Nearest,
                opacity: 1.0,
                tint: [1.0; 3],
                mode: flui_painting::paint::BlendMode::SrcOver,
                clip: op.composite_clip.as_ref(),
                attachment_to_root: op.input.attachment_to_root,
                scissor: None,
                foreground_is_coverage: false,
            },
            ctx,
            target,
        )?;
        tracing::trace!(
            source_support = ?op.source_support,
            input_support = ?op.input_support,
            required_input_bounds = ?op.required_input_bounds,
            fb_origin = ?op.fb_origin,
            fb_dim = ?op.fb_dim,
            pass_count = op.passes.len(),
            "GpuReplay: image filter composited"
        );
        Ok(())
    }

    /// Replay the filter's content in its bounded root-space working domain
    /// into `input`. Each target binding is immutable, so nested effects can
    /// change the attachment without changing bindings already captured by
    /// encoded work. Restores CPU state on refusal.
    fn render_filter_input(
        &mut self,
        op: &mut FilterOp,
        input: &PassTarget,
        ctx: &mut ReplayContext<'_>,
        segment_pool: Option<&mut SegmentPool>,
    ) -> Result<()> {
        self.filter_attachment_depth += 1;
        let result = self.over_attachment(op.fb_origin, op.fb_dim, ctx, |replay, ctx| {
            replay.render_filter_content(op, input, ctx, segment_pool)
        });
        self.filter_attachment_depth -= 1;
        result
    }

    /// Draws the filter's segment, or its items and segment as a layer, into
    /// `input`, the attachment its caller bound.
    fn render_filter_content(
        &mut self,
        op: &mut FilterOp,
        input: &PassTarget,
        ctx: &mut ReplayContext<'_>,
        mut segment_pool: Option<&mut SegmentPool>,
    ) -> Result<()> {
        let destination = RenderTarget::sampleable(&input.view, &input.texture);
        if op.items.is_empty() {
            let result = self.render_segment_to_offscreen(&op.input, destination, ctx);
            if let Some(pool) = segment_pool {
                let replacement = op.input.empty_successor();
                let used = std::mem::replace(&mut op.input, replacement.seal());
                pool.park_segment(used.into_boxed());
            }
            return result;
        }
        let mut layer = PendingOpacityLayer {
            items: std::mem::take(&mut op.items),
            final_segment: {
                let replacement = op.input.empty_successor();
                std::mem::replace(&mut op.input, replacement.seal())
            },
            opacity: 1.0,
            bounds: op.input_support,
            blend: flui_painting::paint::BlendMode::SrcOver,
            filters: LayerFilterChain::default(),
            composite_clip: None,
            stage: None,
        };
        let result = self.render_layer_to_offscreen(
            &mut layer,
            destination,
            ctx,
            segment_pool.as_deref_mut(),
        );
        if let Some(pool) = segment_pool {
            pool.park_segment(layer.final_segment.into_boxed());
        }
        result
    }

    /// Applies `op`'s passes to `input` left to right, each into the targets
    /// the frame graph bound to its steps, and returns the last target.
    ///
    /// - `op.input_support`: AABB of the content in physical pixels; the
    ///   morphology and blur passes decal samples outside it to the neutral
    ///   element rather than the clamped edge texel.
    /// - `op.fb_origin` and `op.fb_dim`: the integer-aligned frame of the
    ///   input; a stationary pass's targets share it, and a `Resample` or
    ///   `Projective` pass moves to the frame `op.pass_frames` gives it. The
    ///   `texture_size` uniform of blur and morphology is the integer frame
    ///   size.
    ///
    /// Each pass is encoded by `replay::filter_chain::apply`, which a backdrop's
    /// chain shares.
    fn apply_image_filter_passes(
        &self,
        op: &FilterOp,
        input: PassTarget,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<PassTarget>> {
        let mut cur_origin = op.fb_origin;
        let mut cur_dim = op.fb_dim;
        let mut support = op.input_support;
        let mut acc = input;
        for (idx, pass) in op.passes.iter().enumerate() {
            let next_fb = op.pass_frames.get(idx).copied().unwrap_or(FilterFrame {
                origin: cur_origin,
                dim: cur_dim,
            });
            let targets: smallvec::SmallVec<[PassTarget; 10]> = {
                let (_, steps) = ctx.replay_resources.frame_graph().filter(op.stage);
                steps
                    .pass(idx)
                    .iter()
                    .map(|&step| ctx.replay_resources.frame_graph().target(step))
                    .collect()
            };
            if !chain::apply(
                chain::Step {
                    pass,
                    source: &acc.view,
                    support,
                    content_bounds: op.content_bounds,
                    input: FilterFrame {
                        origin: cur_origin,
                        dim: cur_dim,
                    },
                    output: next_fb,
                    targets: &targets,
                    terminal: BlurTerminal::FullRes,
                },
                chain::Gpu {
                    ctx: ctx.reborrow(),
                    viewport_bind_group: &self.viewport_bind_group,
                    clip_table_bind_group: &self.identity_clip_table_bind_group,
                },
            ) {
                return Ok(None);
            }
            if let Some(last) = targets.into_iter().last() {
                acc = last;
            }
            cur_origin = next_fb.origin;
            cur_dim = next_fb.dim;
            let frame = Rect::from_xywh(
                cur_origin.x as f64,
                cur_origin.y as f64,
                f64::from(cur_dim.0),
                f64::from(cur_dim.1),
            );
            support = if support.is_empty() {
                Rect::ZERO
            } else {
                pass.output_support(support)?
                    .intersect(&frame)
                    .unwrap_or_default()
            };
            if pass.modifies_transparent_black()
                || matches!(
                    pass,
                    ImageFilterPass::Blur { tile_mode, .. }
                        if *tile_mode != flui_painting::paint::TileMode::Decal
                )
            {
                support = frame;
            }
        }
        Ok(Some(acc))
    }
}

/// Admit a foreground filter before any offscreen allocation or GPU pass:
/// its sampling work and per-pass objects.
fn admit_foreground_filter(
    device: &wgpu::Device,
    resources: &mut GpuResources,
    input_dim: (u32, u32),
    passes: &[crate::record::command_ir::ImageFilterPass],
    pass_frames: &[FilterFrame],
) -> Result<()> {
    let limit = device.limits().max_texture_dimension_2d;
    let check_dim = |dim: (u32, u32)| -> Result<()> {
        if dim.0 == 0 || dim.1 == 0 || dim.0.max(dim.1) > limit {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource: "foreground filter dimension",
                requested: dim.0.max(dim.1) as usize,
                limit: limit as usize,
            });
        }
        Ok(())
    };
    check_dim(input_dim)?;
    let mut input = FilterFrame {
        origin: crate::pixel_space::AttachmentOrigin::new(0, 0),
        dim: input_dim,
    };
    let mut steps = smallvec::SmallVec::<[_; 4]>::with_capacity(passes.len());
    for (idx, pass) in passes.iter().enumerate() {
        let output = pass_frames.get(idx).copied().unwrap_or(input);
        check_dim(output.dim)?;
        steps.push((pass, input, output, BlurTerminal::FullRes));
        input = output;
    }
    let cost = crate::graph::frame::chain_cost(steps)?;
    resources.admit_filter_chain(cost.work, cost.subpasses, 0)
}
