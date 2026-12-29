//! Layers that draw their contents into one target (ADR-0429 §4).
//!
//! A layer that fades costs a pass for its content and a part of one for its composite. The contents
//! of layers that share no pixel lie side by side as they do on the screen, so they draw in one pass
//! over one target, as one segment, and each layer shows its part of that target with an opacity and
//! a clip of its own: a page of cards that fade in comes to two passes, whatever their number.

use std::ops::Range;

use flui_foundation::geometry::Rect;

use crate::record::{
    backdrop_share::STARTING_PIXELS,
    batches::SegmentPool,
    clip_table::MAX_SEGMENT_CLIPS,
    command_ir::{
        DrawItem, LayerQuad, Onto, OwnedQuad, PendingOpacityLayer, SealedSegment, SharedTarget,
    },
    content_place::place_contents,
    ink::PixelBox,
};
use crate::shaders::keys::BlendSources;

/// How many items a layer is held against, the latest first. With the boxes a segment is held apart by,
/// these bound the work of a page whose layers do not join.
const HELD_AGAINST: usize = 32;

/// Most quads of one target that shapes cut, which leaves the table of the segment that draws them
/// room for its own.
const MAX_SHAPES: usize = MAX_SEGMENT_CLIPS / 2;

/// A run of items that draw into one attachment.
pub(crate) struct Part<'a> {
    pub(crate) items: &'a mut Range<usize>,
    /// The pixels its draws can change: what they reach past them shows nowhere.
    pub(crate) pixels: PixelBox,
}

/// Joins the layers of `items` that may share a target and has the segments around them draw what they
/// show ([`place_contents`]), those of nested groups and surfaces included, once the frame is recorded:
/// what the list of a scene part that faults takes back is told by its place in the order. A layer
/// goes past no end of `parts`, which are the rects of a partial frame in their order, or the whole,
/// and then name the items left.
pub(crate) fn share_targets<'a>(
    items: &mut Vec<DrawItem>,
    parts: impl IntoIterator<Item = Part<'a>>,
    sources: BlendSources,
    pool: &mut SegmentPool,
) {
    let mut sharing = Sharing {
        sources,
        pool,
        shown: 0,
    };
    // How many places the parts before took or gave back.
    let mut moved = 0;
    for part in parts {
        let shift = |place: usize| {
            place
                .checked_add_signed(moved)
                .expect("BUG: parts are in order")
        };
        let held = shift(part.items.start)..shift(part.items.end);

        let end = sharing.list(items, held.clone(), None, part.pixels);
        moved += end as isize - held.end as isize;
        *part.items = held.start..end;
    }
}

/// [`share_targets`] of `items` that draw into one attachment, `on`.
pub(crate) fn share_all(items: &mut Vec<DrawItem>, on: Onto, pool: &mut SegmentPool) {
    let mut whole = 0..items.len();
    let part = Part {
        items: &mut whole,
        pixels: on.pixels,
    };
    share_targets(items, [part], on.sources, pool);
}

struct Sharing<'a> {
    sources: BlendSources,
    pool: &'a mut SegmentPool,
    /// How many layers, filters and path shadows of the frame have their quads in a segment.
    shown: u32,
}

impl Sharing<'_> {
    /// Shares the layers in the range `held` of `items` and those inside them, and answers where the
    /// range ends then. `tail` is the segment drawn after `items`, and `pixels` those the attachment
    /// holds.
    fn list(
        &mut self,
        items: &mut Vec<DrawItem>,
        held: Range<usize>,
        tail: Option<&mut SealedSegment>,
        pixels: PixelBox,
    ) -> usize {
        let on = Onto {
            pixels,
            sources: self.sources,
        };
        // What lies inside a layer first: with nothing between its segments it is one, which may share.
        for item in &mut items[held.clone()] {
            self.inside(item, pixels);
            if let DrawItem::OpacityLayer(layer) = item {
                layer.color_in_its_quad(on);
            }
        }
        let end = share_in(items, held.clone(), on, self.pool);
        let (pool, shown) = (&mut *self.pool, &mut self.shown);
        place_contents(items, held.start..end, tail, on, pool, shown)
    }

    fn inside(&mut self, item: &mut DrawItem, pixels: PixelBox) {
        match item {
            DrawItem::OpacityLayer(layer) => {
                let pixels = pixels_of(layer.target()).cut_to(pixels);
                self.whole(&mut layer.items, &mut layer.final_segment, pixels);
            }
            DrawItem::Filter(op) => {
                let (x, y) = (op.fb_origin.x as f32, op.fb_origin.y as f32);
                let pixels = PixelBox::of_size(op.fb_dim).offset(x, y);
                self.whole(&mut op.items, &mut op.input, pixels);
            }
            DrawItem::Spatial(op) => {
                for surface in op.payload.surfaces_mut() {
                    let pixels = PixelBox::of_size((surface.width, surface.height));
                    self.whole(&mut surface.items, &mut surface.final_segment, pixels);
                }
            }
            DrawItem::Segment(_)
            | DrawItem::Backdrop(_)
            | DrawItem::AdvancedShape(_)
            | DrawItem::PathShadow(_) => {}
        }
    }

    fn whole(&mut self, items: &mut Vec<DrawItem>, tail: &mut SealedSegment, pixels: PixelBox) {
        let held = 0..items.len();
        self.list(items, held, Some(tail), pixels);
    }
}

/// Joins the layers in the range `held` of `items`, and answers where it ends then.
fn share_in(
    items: &mut Vec<DrawItem>,
    held: Range<usize>,
    on: Onto,
    pool: &mut SegmentPool,
) -> usize {
    let is_layer = |item: &&DrawItem| matches!(item, DrawItem::OpacityLayer(_));
    if items[held.clone()].iter().filter(is_layer).count() < 2 {
        return held.end;
    }
    let after = items.split_off(held.end);
    let mut part = std::mem::take(&mut pool.moved);
    part.extend(items.drain(held.start..));
    for mut item in part.drain(..) {
        if let DrawItem::OpacityLayer(layer) = &mut item
            && may_share(layer, on)
        {
            layer.shared = Some(SharedTarget {
                bounds: layer.bounds,
                others: Vec::new(),
            });
        }
        let at = items.len();
        let is_segment = matches!(item, DrawItem::Segment(_));
        items.push(item);
        if is_segment {
            join_segments(items, held.start, at, pool);
        } else {
            join_layers(items, held.start, pool);
        }
    }
    pool.moved = part;
    let end = items.len();
    items.extend(after);
    end
}

/// Has the last item, where it is a layer, join an earlier one of those from `first` on. That one
/// has grown, so another may be near enough now: the last card of a row closes it, and the row joins
/// the one above.
fn join_layers(items: &mut Vec<DrawItem>, first: usize, pool: &mut SegmentPool) {
    let mut at = items.len() - 1;
    while let Some(with) = partner(&mut items[first..=at]).map(|with| first + with) {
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
            (before.last_mut(), after.first_mut())
        && one.draws_tessellated_edges() == two.draws_tessellated_edges()
        && one.append(two)
    {
        pool.recycle_draw_items([items.remove(at)]);
    }
}

/// The layer of `items` that the last of them, where it is a layer, is cheaper together with and may
/// be drawn with: nothing between the two draws where it does or reads the target.
fn partner(items: &mut [DrawItem]) -> Option<usize> {
    let (DrawItem::OpacityLayer(layer), before) = items.split_last_mut()? else {
        return None;
    };
    layer.shared.as_ref()?;
    for (at, item) in before.iter_mut().enumerate().rev().take(HELD_AGAINST) {
        let is_apart = match item {
            // One that shares no target, or reads what is under it, reads its own pixels alone.
            DrawItem::OpacityLayer(other) => {
                let is_apart = are_apart(layer, other);
                if is_apart && other.shared.is_some() && are_cheaper_together(layer, other) {
                    return Some(at);
                }
                is_apart
            }
            DrawItem::Segment(segment) => {
                !segment.holds_a_mask()
                    && (layer.quads()).all(|quad| segment.is_apart_from(pixels_of(quad.bounds)))
            }
            _ => false,
        };
        if !is_apart {
            return None;
        }
    }
    None
}

/// Whether `layer` may draw with others: it is composited from its content alone,
/// which is one segment, by a quad the segment around it can draw (the quads of a target that could not
/// would leave what is around them all together, their colouring behind), and that content stays in the
/// layer's bounds. A target of its own cuts what a layer draws past them, which a shared one would
/// show in a neighbour, save what lies outside `pixels`, which no target holds. A mask is of the whole
/// target.
fn may_share(layer: &PendingOpacityLayer, on: Onto) -> bool {
    let own = pixels_of(layer.bounds);
    let segment = &layer.final_segment;
    layer.placed_quads(on).is_some()
        && layer.filters.is_empty()
        && layer.items.is_empty()
        && !segment.holds_a_mask()
        && segment.runs.iter().all(|run| {
            let ink = run.ink.unwrap_or_else(|| segment.ink_of(&run.kind));
            let shown = ink.cut_to(on.pixels);
            shown.cut_to(own) == shown
        })
}

pub(crate) fn pixels_of(bounds: Rect<f64>) -> PixelBox {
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

/// Draws the content of `two` with that of `one`; answers whether there is room for both.
fn join(one: &mut PendingOpacityLayer, two: &mut PendingOpacityLayer) -> bool {
    let quads = one.quads().chain(two.quads());
    if quads.filter(LayerQuad::takes_a_slot).count() > MAX_SHAPES {
        return false;
    }
    let bounds = one.target().union(&two.target());
    let Some(shared) = &mut one.shared else {
        return false;
    };
    if !one.final_segment.append(&two.final_segment) {
        return false;
    }
    shared.bounds = bounds;
    shared.others.push(OwnedQuad {
        bounds: two.bounds,
        opacity: two.opacity,
        blend: two.blend,
        never_clamps: two.half.is_some(),
        coloring: two.coloring.take(),
        clip: two.composite_clip.take(),
    });
    if let Some(more) = two.shared.take() {
        shared.others.extend(more.others);
    }
    true
}
