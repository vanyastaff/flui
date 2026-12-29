//! Layers that draw their contents into one target (ADR-0429 §4).
//!
//! A layer that fades costs a pass for its content and a part of one for its composite. The contents
//! of layers that share no pixel lie side by side as they do on the screen, so they draw in one pass
//! over one target, as one segment, and each layer shows its part of that target with an opacity and
//! a clip of its own: a page of cards that fade in comes to two passes, whatever their number.

use std::ops::Range;

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use crate::record::{
    backdrop_share::STARTING_PIXELS,
    batches::SegmentPool,
    command_ir::{DrawItem, DrawSegment, LayerQuad, OwnedQuad, PendingOpacityLayer, SharedTarget},
    ink::PixelBox,
};

/// How many items a layer is held against, the latest first: what bounds the work of a page whose
/// layers lie too far apart to share.
const HELD_AGAINST: usize = 32;

/// Joins the layers of `items` that may share a target, those of nested groups and surfaces included,
/// once the frame is recorded: what the list of a scene part that faults takes back is told by its
/// place in the order. A layer joins no other over the end of one of `parts`, the rects of a partial
/// frame in their order, which then name the items left.
pub(crate) fn share_targets<'a>(
    items: &mut Vec<DrawItem>,
    parts: impl Iterator<Item = &'a mut Range<usize>>,
    pool: &mut SegmentPool,
) {
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        share_in(items, 0..items.len(), pool);
    }
    let mut gone = 0;
    for part in parts {
        let held = part.start - gone..part.end - gone;
        let end = share_in(items, held.clone(), pool);
        gone += held.end - end;
        *part = held.start..end;
    }
    for item in items {
        match item {
            DrawItem::OpacityLayer(layer) => share_all(&mut layer.items, pool),
            DrawItem::Filter(op) => share_all(&mut op.items, pool),
            DrawItem::Spatial(op) => {
                for surface in op.payload.surfaces_mut() {
                    share_all(&mut surface.items, pool);
                }
            }
            DrawItem::Segment(_)
            | DrawItem::Backdrop(_)
            | DrawItem::AdvancedShape(_)
            | DrawItem::PathShadow(_) => {}
        }
    }
}

fn share_all(items: &mut Vec<DrawItem>, pool: &mut SegmentPool) {
    share_targets(items, std::iter::empty(), pool);
}

/// Joins the layers in the range `held` of `items`, and answers where it ends then.
fn share_in(items: &mut Vec<DrawItem>, held: Range<usize>, pool: &mut SegmentPool) -> usize {
    let may_join =
        |item: &&DrawItem| matches!(item, DrawItem::OpacityLayer(layer) if is_plain(layer));
    if items[held.clone()].iter().filter(may_join).count() < 2 {
        return held.end;
    }
    let after = items.split_off(held.end);
    let part = items.split_off(held.start);
    for item in part {
        match item {
            DrawItem::Segment(segment) => {
                items.push(DrawItem::Segment(segment));
                join_segments(items, held.start, items.len() - 1, pool);
            }
            item => {
                items.push(item);
                join_layers(items, held.start, pool);
            }
        }
    }
    let end = items.len();
    items.extend(after);
    end
}

/// Has the last item, where it is a layer, join an earlier one of those from `first` on. That one
/// has grown, so another may be near enough now: the last card of a row closes it, and the row joins
/// the one above.
fn join_layers(items: &mut Vec<DrawItem>, first: usize, pool: &mut SegmentPool) {
    let mut at = items.len() - 1;
    while let Some(with) = partner(&items[first..=at]).map(|with| first + with) {
        let (before, after) = items.split_at_mut(at);
        if let (DrawItem::OpacityLayer(one), Some(DrawItem::OpacityLayer(two))) =
            (&mut before[with], after.first_mut())
            && !join(one, two)
        {
            return;
        }
        pool.recycle_draw_items([items.remove(at)]);
        if at < items.len() {
            join_segments(items, first, at, pool);
        }
        at = with;
    }
}

/// Adds the segment at `at` to the one before it, where the layer between the two is gone.
fn join_segments(items: &mut Vec<DrawItem>, first: usize, at: usize, pool: &mut SegmentPool) {
    let (before, after) = items.split_at_mut(at);
    if at > first
        && let (Some(DrawItem::Segment(one)), Some(DrawItem::Segment(two))) =
            (before.last_mut(), after.first())
        && one.append(two)
    {
        pool.recycle_draw_items([items.remove(at)]);
    }
}

/// The layer of `items` that the last of them, where it is a layer, is cheaper together with and may
/// be drawn with: nothing between the two draws where it does or reads the target.
fn partner(items: &[DrawItem]) -> Option<usize> {
    let (DrawItem::OpacityLayer(layer), before) = items.split_last()? else {
        return None;
    };
    if !is_plain(layer) {
        return None;
    }
    for (at, item) in before.iter().enumerate().rev().take(HELD_AGAINST) {
        match item {
            DrawItem::OpacityLayer(other) if is_plain(other) => {
                if !are_apart(layer, other) {
                    return None;
                }
                if are_cheaper_together(layer, other) {
                    return Some(at);
                }
            }
            DrawItem::Segment(segment) => {
                let meets = |quad: LayerQuad<'_>| {
                    let quad = pixels_of(quad.bounds);
                    let mut runs = segment.runs.iter();
                    runs.any(|run| {
                        (run.ink.unwrap_or_else(|| segment.ink_of(&run.kind))).meets(quad)
                    })
                };
                if layer.quads().any(meets) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    None
}

/// Whether `layer` is composited over what is there from its content alone, which is one segment.
fn is_plain(layer: &PendingOpacityLayer) -> bool {
    layer.blend == BlendMode::SrcOver && layer.filters.is_empty() && layer.items.is_empty()
}

fn pixels_of(bounds: Rect<f64>) -> PixelBox {
    PixelBox::of(bounds).rounded_out()
}

fn are_apart(one: &PendingOpacityLayer, two: &PendingOpacityLayer) -> bool {
    if !pixels_of(one.target()).meets(pixels_of(two.target())) {
        return true;
    }
    one.quads().all(|one| {
        let one = pixels_of(one.bounds);
        two.quads().all(|two| !one.meets(pixels_of(two.bounds)))
    })
}

fn are_cheaper_together(one: &PendingOpacityLayer, two: &PendingOpacityLayer) -> bool {
    let area = |rect: Rect<f64>| rect.width() * rect.height();
    let (one, two) = (one.target(), two.target());
    area(one.union(&two)) <= area(one) + area(two) + STARTING_PIXELS
}

/// Draws the content of `two` with that of `one`; answers whether it may. A target of its own cuts
/// what a layer draws past its bounds, which a shared one would show in a neighbour.
fn join(one: &mut PendingOpacityLayer, two: &mut PendingOpacityLayer) -> bool {
    let stays_inside = |layer: &PendingOpacityLayer| {
        let segment = &layer.final_segment;
        layer.shared.is_some() || holds_all(pixels_of(layer.bounds), segment)
    };
    if !stays_inside(one) || !stays_inside(two) || !one.final_segment.append(&two.final_segment) {
        return false;
    }
    let bounds = one.target().union(&two.target());
    let shared = one.shared.get_or_insert_with(|| {
        Box::new(SharedTarget {
            bounds,
            others: Vec::new(),
        })
    });
    shared.bounds = bounds;
    shared.others.push(OwnedQuad {
        bounds: two.bounds,
        opacity: two.opacity,
        clip: two.composite_clip.take(),
    });
    if let Some(more) = two.shared.take() {
        shared.others.extend(more.others);
    }
    true
}

/// Whether every draw of `segment` stays in `pixels`.
fn holds_all(pixels: PixelBox, segment: &DrawSegment) -> bool {
    segment.runs.iter().all(|run| {
        let ink = run.ink.unwrap_or_else(|| segment.ink_of(&run.kind));
        ink.cut_to(pixels) == ink
    })
}
