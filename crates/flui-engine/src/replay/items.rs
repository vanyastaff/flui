//! Replay of a run of draw items onto one target.
//!
//! A frame's top-level items and an opacity layer's items are the same
//! Command IR, so they replay through one loop: a new `DrawItem` variant is
//! one arm here, and a rule of an arm (what a segment parks, which load an
//! item takes) holds for the frame and for every layer alike. Items replay in
//! the order they were recorded; that order is the compositing order.

use flui_painting::paint::BlendMode;

use crate::{
    device::RenderTarget,
    error::Result,
    record::{
        batches::SegmentPool,
        command_ir::{DrawItem, DrawSegment},
    },
    replay::scene3d::ScenesAhead,
    replay::{GpuReplay, ReplayContext},
};

/// One damage rect of a partial frame and the slice of top-level `DrawItem`s
/// recorded for it (ADR-0454 §3, ADR-0464 §4).
#[derive(Debug, Clone)]
pub(crate) struct PartialRectRun {
    pub(crate) rect: flui_layer::DamageRect,
    pub(crate) clear: crate::device::clear::ClearColor,
    pub(crate) items: std::ops::Range<usize>,
}

/// Mutable replay state for one damage rect of a partial frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PartialRectState {
    pub(crate) rect: flui_layer::DamageRect,
    pub(crate) clear: crate::device::clear::ClearColor,
    /// `true` until either the rect's first four-sample pass clears its
    /// rect-sized attachment or a one-sample background clear writes `rect`
    /// into the retained image (ADR-0464 §4).
    pub(crate) needs_clear: bool,
}

/// Where a run of draw items replays and what it owns besides its items.
pub(crate) struct ItemRun<'t, 'p> {
    /// The attachment every item of the run draws into.
    pub(crate) target: RenderTarget<'t>,
    /// How the run's first pass loads `target`. A clear is taken by the
    /// run's first segment, or by a pass of its own when an item that is not
    /// a segment draws first; every later pass loads.
    pub(crate) first_load: wgpu::LoadOp<wgpu::Color>,
    /// Where replayed segments and path shadow buffers go back for the next frame's
    /// recording; `None` drops them.
    pub(crate) pool: Option<&'p mut SegmentPool>,
    /// The frame's 3D scenes recorded on the encode worker, keyed by item
    /// index: only the frame's top-level run has them (ADR-0432).
    pub(crate) ahead: Option<&'p mut ScenesAhead>,
    /// Present when replaying one damage rect of a partial frame into the
    /// retained image (ADR-0454 §3, ADR-0464 §4).
    pub(crate) partial_rect: Option<PartialRectState>,
}

impl GpuReplay {
    /// Replays a partial frame's damage rects in order, each with its own
    /// [`PartialRectState`] so a rect whose first pass draws at four samples
    /// clears its rect-sized attachment without a one-sample clear pass or
    /// seed copy, while any other rect clears its region in place first
    /// (ADR-0454 §3, ADR-0464 §4).
    pub(crate) fn replay_partial_rects(
        &mut self,
        items: &mut Vec<DrawItem>,
        partial_rects: &[PartialRectRun],
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        mut pool: Option<&mut SegmentPool>,
        mut ahead: Option<&mut ScenesAhead>,
    ) -> Result<()> {
        let mut drained = items.drain(..).enumerate();
        let mut cursor = 0_usize;
        for rect_run in partial_rects {
            // Replay any stray items preceding this rect's range without a
            // partial rect override (should be empty in practice).
            while cursor < rect_run.items.start {
                if let Some((index, item)) = drained.next() {
                    let mut run = ItemRun {
                        target,
                        first_load: wgpu::LoadOp::Load,
                        pool: pool.as_deref_mut(),
                        ahead: ahead.as_deref_mut(),
                        partial_rect: None,
                    };
                    self.replay_item(index, item, ctx, &mut run)?;
                }
                cursor += 1;
            }
            let mut run = ItemRun {
                target,
                first_load: wgpu::LoadOp::Load,
                pool: pool.as_deref_mut(),
                ahead: ahead.as_deref_mut(),
                partial_rect: Some(PartialRectState {
                    rect: rect_run.rect,
                    clear: rect_run.clear,
                    needs_clear: true,
                }),
            };
            while cursor < rect_run.items.end {
                if let Some((index, item)) = drained.next() {
                    self.replay_item(index, item, ctx, &mut run)?;
                }
                cursor += 1;
            }
            if let Some(pr) = run.partial_rect.as_mut()
                && pr.needs_clear
            {
                self.draw_background_clear_for_rect(
                    ctx.device,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.viewport_size,
                    ctx.encoder,
                    target,
                    pr.rect,
                    pr.clear,
                );
                pr.needs_clear = false;
            }
        }
        for (index, item) in drained {
            let mut run = ItemRun {
                target,
                first_load: wgpu::LoadOp::Load,
                pool: pool.as_deref_mut(),
                ahead: ahead.as_deref_mut(),
                partial_rect: None,
            };
            self.replay_item(index, item, ctx, &mut run)?;
        }
        Ok(())
    }

    /// Replay `items`, then `tail` when it holds draws, onto `run.target`.
    ///
    /// `items` is drained on every exit. Text is a batch of its segment, so
    /// it renders wherever the segment does, with no pass of its own.
    pub(crate) fn replay_items(
        &mut self,
        items: &mut Vec<DrawItem>,
        tail: Option<&DrawSegment>,
        ctx: &mut ReplayContext<'_>,
        mut run: ItemRun<'_, '_>,
    ) -> Result<()> {
        let tail = tail.filter(|segment| !segment.is_empty());
        if matches!(run.first_load, wgpu::LoadOp::Clear(_)) && !first_pass_is_a_segment(items, tail)
        {
            let _clear = run.target.begin_single_sample_pass(
                ctx.encoder,
                "FLUI Item Run Clear Pass",
                run.first_load,
            );
            run.first_load = wgpu::LoadOp::Load;
        }
        for (index, item) in items.drain(..).enumerate() {
            self.replay_item(index, item, ctx, &mut run)?;
        }
        if let Some(tail) = tail {
            let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
            ctx.in_debug_group(ItemGroup::Segment, |ctx| {
                self.flush_segment(
                    tail,
                    ctx.viewport_size,
                    ctx.device,
                    ctx.queue,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.replay_resources,
                    ctx.path_cache,
                    ctx.encoder,
                    run.target,
                    load,
                    run.partial_rect.as_mut(),
                )
            })?;
        }
        Ok(())
    }

    /// Replays `item` inside the debug group of its kind ([`ItemGroup`]).
    fn replay_item(
        &mut self,
        index: usize,
        item: DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        ctx.in_debug_group(ItemGroup::of(&item), |ctx| {
            self.replay_item_in_group(index, item, ctx, run)
        })
    }

    fn replay_item_in_group(
        &mut self,
        index: usize,
        item: DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        let target = run.target;
        if !matches!(item, DrawItem::Segment(_))
            && let Some(pr) = run.partial_rect.as_mut()
            && pr.needs_clear
        {
            self.draw_background_clear_for_rect(
                ctx.device,
                ctx.pipelines,
                ctx.resources,
                ctx.viewport_size,
                ctx.encoder,
                target,
                pr.rect,
                pr.clear,
            );
            pr.needs_clear = false;
        }
        match item {
            DrawItem::Segment(segment) => {
                let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
                self.flush_segment(
                    &segment,
                    ctx.viewport_size,
                    ctx.device,
                    ctx.queue,
                    ctx.pipelines,
                    ctx.resources,
                    ctx.replay_resources,
                    ctx.path_cache,
                    ctx.encoder,
                    target,
                    load,
                    run.partial_rect.as_mut(),
                )?;
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_segment(segment.into_boxed());
                }
            }
            DrawItem::Backdrop(op) => self.replay_backdrop(
                &op,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.replay_resources,
                ctx.encoder,
                target,
            )?,
            DrawItem::OpacityLayer(layer) => self.flush_opacity_layer(
                layer,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.replay_resources,
                ctx.path_cache,
                ctx.encoder,
                target,
                run.pool.as_deref_mut(),
            )?,
            DrawItem::AdvancedShape(op) => {
                if let Some(backdrop) = target.texture {
                    self.flush_advanced_shape(
                        &op,
                        backdrop,
                        target,
                        ctx.viewport_size,
                        ctx.surface_format,
                        ctx.device,
                        ctx.queue,
                        ctx.pipelines,
                        ctx.resources,
                        ctx.replay_resources,
                        ctx.path_cache,
                        ctx.encoder,
                    )?;
                    tracing::trace!(
                        mode = ?op.mode,
                        bounds = ?op.device_bounds,
                        "GpuReplay: advanced shape blended onto its target"
                    );
                } else {
                    // Every pool and frame-graph texture is sampleable, so
                    // only a caller's view-only window target lands here.
                    tracing::warn!(
                        mode = ?op.mode,
                        "an advanced shape blend reached a target it cannot read; \
                         drawn as SrcOver"
                    );
                    self.flush_segment(
                        &op.segment,
                        ctx.viewport_size,
                        ctx.device,
                        ctx.queue,
                        ctx.pipelines,
                        ctx.resources,
                        ctx.replay_resources,
                        ctx.path_cache,
                        ctx.encoder,
                        target,
                        wgpu::LoadOp::Load,
                        run.partial_rect.as_mut(),
                    )?;
                }
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_segment(op.segment.into_boxed());
                }
            }
            DrawItem::PathShadow(op) => {
                self.render_path_shadow(&op, ctx, target)?;
                if let Some(pool) = run.pool.as_deref_mut() {
                    pool.park_path_shadow_buffers(op.vertices, op.indices);
                }
            }
            DrawItem::ShaderFill(op) => self.replay_shader_fill(&op, ctx, target)?,
            DrawItem::Spatial(mut op) => {
                let prepared = run
                    .ahead
                    .as_deref_mut()
                    .and_then(|ahead| ahead.take_prepared(index));
                self.replay_spatial(&mut op, prepared, run.pool.as_deref_mut(), ctx, target)?;
            }
            DrawItem::Filter(mut op) => self.replay_filter(
                &mut op,
                ctx.viewport_size,
                ctx.surface_format,
                ctx.device,
                ctx.queue,
                ctx.pipelines,
                ctx.resources,
                ctx.replay_resources,
                ctx.path_cache,
                ctx.encoder,
                target,
                run.pool.as_deref_mut(),
            )?,
        }
        Ok(())
    }
}

/// The debug group an item replays under, named for the pass kind it encodes
/// and, for a layer or an advanced shape, the blend it composites with.
#[derive(Clone, Copy, Debug)]
enum ItemGroup {
    Segment,
    Backdrop,
    Layer(BlendMode),
    AdvancedBlend(BlendMode),
    PathShadow,
    ShaderFill,
    Scene3d,
    Filter,
}

impl ItemGroup {
    fn of(item: &DrawItem) -> Self {
        match item {
            DrawItem::Segment(_) => Self::Segment,
            DrawItem::Backdrop(_) => Self::Backdrop,
            DrawItem::OpacityLayer(layer) => Self::Layer(layer.blend),
            DrawItem::AdvancedShape(op) => Self::AdvancedBlend(op.mode),
            DrawItem::PathShadow(_) => Self::PathShadow,
            DrawItem::ShaderFill(_) => Self::ShaderFill,
            DrawItem::Spatial(_) => Self::Scene3d,
            DrawItem::Filter(_) => Self::Filter,
        }
    }
}

impl std::fmt::Display for ItemGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Segment => f.write_str("FLUI Segment"),
            Self::Backdrop => f.write_str("FLUI Backdrop"),
            Self::Layer(blend) => write!(f, "FLUI Layer {blend:?}"),
            Self::AdvancedBlend(blend) => write!(f, "FLUI Advanced Blend {blend:?}"),
            Self::PathShadow => f.write_str("FLUI Path Shadow"),
            Self::ShaderFill => f.write_str("FLUI Shader Fill"),
            Self::Scene3d => f.write_str("FLUI 3D Scene"),
            Self::Filter => f.write_str("FLUI Filter"),
        }
    }
}

/// Whether the first pass of a run is a segment's, which then takes the run's
/// clear instead of a clear pass of its own: the first item is a segment, or
/// there is no item and the tail holds draws.
fn first_pass_is_a_segment(items: &[DrawItem], tail: Option<&DrawSegment>) -> bool {
    match items.first() {
        Some(DrawItem::Segment(_)) => true,
        Some(_) => false,
        None => tail.is_some_and(|segment| !segment.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::first_pass_is_a_segment;
    use crate::record::command_ir::{DrawItem, DrawSegment};

    #[test]
    fn a_runs_clear_folds_into_its_first_segment() {
        assert!(
            !first_pass_is_a_segment(&[], None),
            "a run with nothing to draw clears in a pass of its own"
        );
        let empty = DrawSegment::new();
        assert!(
            !first_pass_is_a_segment(&[], Some(&empty)),
            "a run whose tail holds no draws clears in a pass of its own"
        );
        let mut tail = DrawSegment::new();
        tail.vertices.push(
            &mut tail.budget,
            crate::record::vertex::Vertex {
                position: [0.0, 0.0],
                color: [1.0, 0.0, 0.0, 1.0],
                tex_coord: [0.0, 0.0],
            },
        );
        assert!(
            first_pass_is_a_segment(&[], Some(&tail)),
            "a run whose only draws are its tail folds the clear into the tail"
        );
        assert!(
            first_pass_is_a_segment(&[DrawItem::Segment(DrawSegment::new().seal())], None),
            "a run that opens with a segment folds the clear into it"
        );
    }
}
