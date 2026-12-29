//! Replay of a run of draw items onto one target.
//!
//! A frame's top-level items and an opacity layer's items are the same
//! Command IR, so they replay through one loop: a new `DrawItem` variant is
//! one arm here, and a rule of an arm (which load an item takes, what draws
//! onto a target it cannot read) holds for the frame and for every layer
//! alike. Items replay in the order they were recorded; that order is the
//! compositing order. A replay reads the items; the painter that recorded
//! them takes them back afterwards ([`SegmentPool`](crate::record::batches::SegmentPool)).

use flui_painting::paint::BlendMode;

use crate::{
    device::RenderTarget,
    error::Result,
    record::{
        command_ir::{DrawItem, DrawSegment},
        frame_text::FramePart,
        ink::PixelBox,
        layer_share::Part,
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

impl PartialRectRun {
    /// The rect as a part of its frame whose layers share targets among themselves.
    pub(crate) fn shared_part(&mut self) -> Part<'_> {
        let pixels = self.part().pixels;
        Part {
            items: &mut self.items,
            pixels,
        }
    }

    /// The rect as a part of its frame whose text is settled by itself: it is cleared and
    /// drawn anew.
    pub(crate) fn part(&self) -> FramePart {
        let [.., alpha] = self.clear.rgba();
        FramePart {
            items: self.items.clone(),
            pixels: PixelBox {
                left: self.rect.left() as f32,
                top: self.rect.top() as f32,
                right: self.rect.right() as f32,
                bottom: self.rect.bottom() as f32,
            },
            starts_opaque: alpha >= 1.0,
        }
    }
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
    /// The frame's 3D scenes recorded on the encode worker, keyed by item
    /// index: only the frame's top-level run has them (ADR-0432).
    pub(crate) ahead: Option<&'p mut ScenesAhead>,
}

impl GpuReplay {
    /// Replays a partial frame's damage rects in order, each with its own
    /// [`PartialRectState`] so a rect whose first pass draws at four samples
    /// clears its rect-sized attachment without a one-sample clear pass or
    /// seed copy, while any other rect clears its region in place first
    /// (ADR-0454 §3, ADR-0464 §4).
    pub(crate) fn replay_partial_rects(
        &mut self,
        items: &[DrawItem],
        partial_rects: &[PartialRectRun],
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
        ahead: Option<&mut ScenesAhead>,
    ) -> Result<()> {
        let mut run = ItemRun {
            target,
            first_load: wgpu::LoadOp::Load,
            ahead,
        };
        let mut replayed = 0;
        for rect_run in partial_rects {
            // An item before the rect's own belongs to no rect; a painter
            // records none.
            self.replay_range(items, replayed..rect_run.items.start, ctx, &mut run)?;
            let mut rect = PartialRectState {
                rect: rect_run.rect,
                clear: rect_run.clear,
                needs_clear: true,
            };
            let mut ctx = ctx.over_rect(&mut rect);
            self.replay_range(items, rect_run.items.clone(), &mut ctx, &mut run)?;
            ctx.clear_waiting_rect(target);
            replayed = rect_run.items.end;
        }
        self.replay_range(items, replayed..items.len(), ctx, &mut run)
    }

    /// Replays the items of `range`, each under its index in `items`.
    fn replay_range(
        &mut self,
        items: &[DrawItem],
        range: std::ops::Range<usize>,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        for (index, item) in items.iter().enumerate().take(range.end).skip(range.start) {
            self.replay_item(index, item, ctx, run)?;
        }
        Ok(())
    }

    /// Replay `items`, then `tail` when it holds draws, onto `run.target`.
    ///
    /// Text is a batch of its segment, so it renders wherever the segment
    /// does, with no pass of its own.
    pub(crate) fn replay_items(
        &mut self,
        items: &[DrawItem],
        tail: Option<&DrawSegment>,
        ctx: &mut ReplayContext<'_>,
        mut run: ItemRun<'_, '_>,
    ) -> Result<()> {
        let tail = tail.filter(|segment| !segment.is_empty());
        let waits = |item: &DrawItem| waits_for_a_segment(ctx, item);
        if matches!(run.first_load, wgpu::LoadOp::Clear(_))
            && !first_pass_is_a_segment(items, tail, &waits)
        {
            let _clear = run.target.begin_single_sample_pass(
                ctx.encoder,
                "FLUI Item Run Clear Pass",
                run.first_load,
            );
            run.first_load = wgpu::LoadOp::Load;
        }
        self.replay_range(items, 0..items.len(), ctx, &mut run)?;
        if let Some(tail) = tail {
            let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
            ctx.in_debug_group(ItemGroup::Segment, |ctx| {
                self.flush_segment(tail, ctx, run.target, load)
            })?;
        }
        Ok(())
    }

    /// Replays `item` inside the debug group of its kind ([`ItemGroup`]).
    fn replay_item(
        &mut self,
        index: usize,
        item: &DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        ctx.in_debug_group(ItemGroup::of(item), |ctx| {
            self.replay_item_in_group(index, item, ctx, run)
        })
    }

    fn replay_item_in_group(
        &mut self,
        index: usize,
        item: &DrawItem,
        ctx: &mut ReplayContext<'_>,
        run: &mut ItemRun<'_, '_>,
    ) -> Result<()> {
        let target = run.target;
        if !matches!(item, DrawItem::Segment(_)) && !waits_for_a_segment(ctx, item) {
            ctx.clear_waiting_rect(target);
        }
        match item {
            DrawItem::Segment(segment) => {
                let load = std::mem::replace(&mut run.first_load, wgpu::LoadOp::Load);
                self.flush_segment(segment, ctx, target, load)
            }
            DrawItem::Backdrop(op) => self.replay_backdrop(op, ctx, target),
            DrawItem::OpacityLayer(layer) => self.flush_opacity_layer(layer, ctx, target),
            DrawItem::AdvancedShape(op) => {
                if target.texture.is_some() {
                    self.flush_advanced_shape(op, ctx, target)?;
                    tracing::trace!(
                        mode = ?op.mode,
                        bounds = ?op.device_bounds,
                        "GpuReplay: advanced shape blended onto its target"
                    );
                    Ok(())
                } else {
                    // Every pool and frame-graph texture is sampleable, so
                    // only a caller's view-only window target lands here.
                    tracing::warn!(
                        mode = ?op.mode,
                        "an advanced shape blend reached a target it cannot read; \
                         drawn as SrcOver"
                    );
                    self.flush_segment(&op.segment, ctx, target, wgpu::LoadOp::Load)
                }
            }
            DrawItem::PathShadow(op) => self.render_path_shadow(op, ctx, target),
            DrawItem::Spatial(op) => {
                let prepared = run
                    .ahead
                    .as_deref_mut()
                    .and_then(|ahead| ahead.take_prepared(index));
                self.replay_spatial(op, prepared, ctx, target)
            }
            DrawItem::Filter(op) => self.replay_filter(op, ctx, target),
        }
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
            Self::Scene3d => f.write_str("FLUI 3D Scene"),
            Self::Filter => f.write_str("FLUI Filter"),
        }
    }
}

/// Whether `item` is a layer that a later segment composites, so its turn leaves the target as it is.
fn waits_for_a_segment(ctx: &ReplayContext<'_>, item: &DrawItem) -> bool {
    matches!(item, DrawItem::OpacityLayer(layer)
        if ctx.replay_resources.frame_graph().layer_is_beneath_a_segment(layer.stage))
}

/// Whether the first pass of a run is a segment's, which then takes the run's
/// clear instead of a clear pass of its own: the first item is a segment, or
/// there is no item and the tail holds draws. An item that `waits` for a segment is passed over.
fn first_pass_is_a_segment(
    items: &[DrawItem],
    tail: Option<&DrawSegment>,
    waits: &impl Fn(&DrawItem) -> bool,
) -> bool {
    match items.iter().find(|item| !waits(item)) {
        Some(DrawItem::Segment(_)) => true,
        Some(_) => false,
        None => tail.is_some_and(|segment| !segment.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use crate::record::command_ir::{DrawItem, DrawSegment};

    fn first_pass_is_a_segment(items: &[DrawItem], tail: Option<&DrawSegment>) -> bool {
        super::first_pass_is_a_segment(items, tail, &|_| false)
    }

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
