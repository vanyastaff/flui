//! Replay of a `DrawItem::Filter` on the frame graph (ADR-0429).
//!
//! The filter's content draws into its input transient, each pass of its
//! chain reads the texture the pass before it wrote and writes the next, and
//! the last is composited into the attachment the item draws into. Every
//! texture is a transient the frame lowering declared and bound before
//! replay, so a filter acquires nothing and returns nothing to the pool: its
//! textures alias with every other offscreen stage of the frame.

use super::{GpuReplay, ReplayContext, composite::GroupCompositeSpec, filter_chain as chain};
use crate::{
    device::RenderTarget,
    error::Result,
    graph::PassTarget,
    record::blur_plan::MAX_PASSES,
    record::command_ir::{ChainStep, FilterOp, ImageFilterPass},
    resources::GpuResources,
};

impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `ctx.viewport_size`: its
    /// content into the input, its chain, and the composite of the result.
    pub(crate) fn replay_filter(
        &mut self,
        op: &FilterOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        // Admission refuses a frame past the device's texture limit before
        // the frame graph's textures are read; the lowering declares no stage
        // for such a filter.
        let steps = op.steps().map_err(crate::error::Error::from)?;
        admit_foreground_filter(ctx.device, ctx.resources, op.fb_dim, &op.passes, &steps)?;
        let frame_graph = ctx.replay_resources.frame_graph();
        let input = frame_graph.target(frame_graph.filter(op.stage).0);
        self.render_filter_input(op, &input, ctx)?;
        let Some(output) = self.apply_image_filter_passes(op, &steps, input, ctx) else {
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
        op: &FilterOp,
        input: &PassTarget,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        self.filter_attachment_depth += 1;
        let result = self.over_attachment(op.fb_origin, op.fb_dim, ctx, |replay, ctx| {
            replay.render_items_to_offscreen(
                &op.items,
                &op.input,
                RenderTarget::sampleable(&input.view, &input.texture),
                ctx,
            )
        });
        self.filter_attachment_depth -= 1;
        result
    }

    /// Applies `op`'s passes to `input` left to right, each over the frames
    /// `steps` gives it and into the targets the frame graph bound to it, and
    /// returns the last target; `None` when a program pass failed closed.
    ///
    /// Each pass is encoded by `replay::filter_chain::apply`, which a backdrop's
    /// chain shares.
    fn apply_image_filter_passes(
        &self,
        op: &FilterOp,
        steps: &[ChainStep],
        input: PassTarget,
        ctx: &mut ReplayContext<'_>,
    ) -> Option<PassTarget> {
        let mut acc = input;
        for (idx, (pass, step)) in op.passes.iter().zip(steps).enumerate() {
            let targets: smallvec::SmallVec<[PassTarget; MAX_PASSES]> = {
                let (_, steps) = ctx.replay_resources.frame_graph().filter(op.stage);
                steps
                    .pass(idx)
                    .iter()
                    .map(|&step| ctx.replay_resources.frame_graph().target(step))
                    .collect()
            };
            chain::apply(
                chain::Pass {
                    filter: pass,
                    step: *step,
                    source: &acc.view,
                    content_bounds: op.content_bounds,
                    targets: &targets,
                },
                chain::Gpu {
                    ctx: ctx.reborrow(),
                    viewport_bind_group: &self.viewport_bind_group,
                },
            )?;
            if let Some(last) = targets.into_iter().last() {
                acc = last;
            }
        }
        Some(acc)
    }
}

/// Admit a foreground filter before any offscreen allocation or GPU pass:
/// its sampling work and per-pass objects.
fn admit_foreground_filter(
    device: &wgpu::Device,
    resources: &mut GpuResources,
    input_dim: (u32, u32),
    passes: &[ImageFilterPass],
    steps: &[ChainStep],
) -> Result<()> {
    let limit = device.limits().max_texture_dimension_2d;
    let written = steps.iter().map(|step| step.output.dim);
    for (width, height) in std::iter::once(input_dim).chain(written) {
        if width == 0 || height == 0 || width.max(height) > limit {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource: "foreground filter dimension",
                requested: width.max(height) as usize,
                limit: limit as usize,
            });
        }
    }
    let cost = crate::graph::frame::chain_cost(passes.iter().zip(steps), limit)?;
    resources.admit_filter_chain(cost.work, cost.subpasses, 0)
}
