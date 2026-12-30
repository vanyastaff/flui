//! Layers that draw their contents into one target (ADR-0429 §4).
//!
//! A layer that fades costs a pass for its content and a part of one for its composite. The contents
//! of layers that share no pixel lie side by side as they do on the screen, so they draw in one pass
//! over one target, as one segment. Each layer shows its part of that target where it stands among the
//! draws around it, with an opacity and a clip of its own: a page of cards that fade in comes to two
//! passes, up to 256 of them, whatever is drawn between them. The layers inside layers share by the same rule
//! once the ones around them do: a page of cards that hold a layer each costs a pass for each depth.

use std::ops::Range;

use flui_foundation::geometry::Rect;
use smallvec::{SmallVec, smallvec};

use crate::record::{
    backdrop_share::STARTING_PIXELS,
    batches::SegmentPool,
    command_ir::{DrawItem, Onto, PendingOpacityLayer, SealedSegment, SharedTarget},
    content_place::place_contents,
    filter_sheet,
    ink::PixelBox,
    shadow_sheet,
};
use crate::shaders::keys::BlendSources;

/// How many targets a layer is held against, the latest. A row of cards joins the rows above it once its
/// last card closes it, so a page fills one or two at a time.
const MOST_NEAR: usize = 8;

/// Most layers of one target: each that comes is held against all of them.
const MOST_PARTS: usize = 256;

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
    /// How many layers, filters, path shadows and 3D scenes of the frame have their quads in a segment.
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
        share_in(items, held.clone(), on, None);
        for item in &mut items[held.clone()] {
            if let DrawItem::OpacityLayer(layer) = item {
                self.share_inside(layer, on);
            }
        }
        let (pool, shown) = (&mut *self.pool, &mut self.shown);
        place_contents(items, held, tail, on, pool, shown)
    }

    /// Shares the targets and the passes of what `layer` and those that draw in its target hold, which the segment
    /// of that target shows already.
    fn share_inside(&mut self, layer: &mut PendingOpacityLayer, on: Onto) {
        let holds_others =
            matches!(&layer.shared, Some(SharedTarget::Holds { parts, .. }) if parts.len() > 1);
        if !holds_others || layer.items.len() < 2 {
            return;
        }
        let around = on.pixels;
        let on = Onto {
            pixels: pixels_of(layer.target()).cut_to(on.pixels),
            ..on
        };
        let items = &mut layer.items;
        let all = 0..items.len();
        // The segment shows them all, so each is held until it is drawn, whatever joins it.
        let pixels = |item: &DrawItem| match item {
            DrawItem::OpacityLayer(inner) => pixels_of(inner.target()).area(),
            _ => 0.0,
        };
        let held: f64 = items.iter().map(pixels).sum();
        let spare = (on.pixels.area() - held).min(around.area() - texels_in(items, around));
        share_in(items, all, on, Some(spare));
        // From the last, so that what one shows for others goes along to the target it draws in itself.
        for at in (0..items.len()).rev() {
            let (before, after) = items.split_at_mut(at);
            let Some(DrawItem::OpacityLayer(drawn)) = after.first_mut() else {
                continue;
            };
            let Some(SharedTarget::Of(earlier)) = drawn.shared else {
                continue;
            };
            let Some(DrawItem::OpacityLayer(holder)) = before.get_mut(earlier) else {
                panic!("BUG: a target is of an earlier layer");
            };
            holder.shown_as.append(&mut drawn.shown_as);
            self.pool.recycle_draw_items([items.remove(at)]);
        }
        filter_sheet::share_passes(items, around.size());
        shadow_sheet::share_passes(items);
        for item in items {
            if let DrawItem::OpacityLayer(layer) = item {
                self.share_inside(layer, on);
            }
        }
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

/// Has the layers in the range `held` of `items` that may draw in a target of an earlier one do so. The
/// quad of each stays where it is, so what lies between two layers does not keep them apart.
///
/// A target is held until its last quad, whatever segments lie between. So those a layer may still join hold as
/// many pixels together as the attachment at the most, or are one.
/// Of `spare` pixels, where there is a bound, each join takes those it adds: one that needs more is not made.
fn share_in(items: &mut [DrawItem], held: Range<usize>, on: Onto, mut spare: Option<f64>) {
    let is_layer = |item: &&DrawItem| matches!(item, DrawItem::OpacityLayer(_));
    if items[held.clone()].iter().filter(is_layer).count() < 2 {
        return;
    }
    // The places of the targets a layer may still join, in their order.
    let mut near = SmallVec::<[usize; MOST_NEAR + 1]>::new();
    for at in held {
        let DrawItem::OpacityLayer(layer) = &mut items[at] else {
            continue;
        };
        if !may_share(layer, on) {
            continue;
        }
        let held = texels_in(&layer.items, on.pixels);
        let shared = layer.shared.get_or_insert_with(|| SharedTarget::Holds {
            bounds: layer.bounds,
            parts: smallvec![pixels_of(layer.bounds)],
            texels: held,
        });
        if let SharedTarget::Holds { texels, .. } = shared {
            // It may have been counted for a list around it that has joined others since.
            *texels = held;
        }
        near.push(at);
        // A target that has grown may be near enough to another now: the last card of a row closes it,
        // and the row joins the one above.
        let mut grown = near.len() - 1;
        while let Some(with) = (0..near.len())
            .rev()
            .filter(|with| *with != grown)
            .find(|with| {
                let (earlier, later) = (grown.min(*with), grown.max(*with));
                join(items, [near[earlier], near[later]], &mut spare, on)
            })
        {
            near.remove(grown.max(with));
            grown = grown.min(with);
        }
        let pixels = |at: &usize| match &items[*at] {
            DrawItem::OpacityLayer(layer) => pixels_of(layer.target()).cut_to(on.pixels).area(),
            _ => panic!("BUG: a target is of a layer"),
        };
        let mut together: f64 = near.iter().map(pixels).sum();
        while near.len() > 1 && (near.len() > MOST_NEAR || together > on.pixels.area()) {
            // The one that has just grown is the likeliest to go on.
            let oldest = usize::from(grown == 0);
            together -= pixels(&near.remove(oldest));
            grown = grown.saturating_sub(1);
        }
    }
}

/// Draws what the target of the layer at `earlier` and that of the one at `later` hold into the
/// first, and answers whether it does: they share no pixel, are cheaper together, add no more pixels than are
/// `spare`, and one segment has room for
/// both contents.
fn join(
    items: &mut [DrawItem],
    [earlier, later]: [usize; 2],
    spare: &mut Option<f64>,
    on: Onto,
) -> bool {
    let (before, after) = items.split_at_mut(later);
    let (DrawItem::OpacityLayer(one), Some(DrawItem::OpacityLayer(two))) =
        (&mut before[earlier], after.first_mut())
    else {
        panic!("BUG: a target is of a layer");
    };
    let (
        Some(SharedTarget::Holds {
            bounds,
            parts,
            texels,
        }),
        Some(SharedTarget::Holds {
            bounds: more_bounds,
            parts: more_parts,
            texels: more_texels,
        }),
    ) = (&mut one.shared, &two.shared)
    else {
        panic!("BUG: a target that others may draw in is held");
    };
    let area = |bounds: Rect<f64>| pixels_of(bounds).area();
    let added = area(bounds.union(more_bounds)) - area(*bounds) - area(*more_bounds);
    let are_apart = |one: &[PixelBox], two: &[PixelBox]| {
        !pixels_of(*bounds).meets(pixels_of(*more_bounds))
            || one.iter().all(|one| two.iter().all(|two| !one.meets(*two)))
    };
    if !(parts.len() + more_parts.len() <= MOST_PARTS
        && are_cheaper_together(*bounds, *more_bounds)
        && spare.is_none_or(|spare| added <= spare.max(0.0))
        && are_apart(parts, more_parts)
        && *texels + more_texels <= on.pixels.area()
        && one.final_segment.append(&two.final_segment))
    {
        return false;
    }
    if let Some(spare) = spare {
        *spare -= added;
    }
    *bounds = bounds.union(more_bounds);
    parts.extend_from_slice(more_parts);
    *texels += more_texels;
    one.items.append(&mut two.items);
    two.shared = Some(SharedTarget::Of(earlier));
    true
}

/// How many texels the textures hold that `items` make, inner layers, filters and path shadows, on an attachment of
/// `pixels`: all at once where one segment shows them.
fn texels_in(items: &[DrawItem], pixels: PixelBox) -> f64 {
    (items.iter())
        .map(|item| match item {
            DrawItem::Filter(op) => {
                let (width, height) = op.makes().size();
                f64::from(width) * f64::from(height)
            }
            DrawItem::PathShadow(op) => op.shown_texels(),
            DrawItem::OpacityLayer(inner) => pixels_of(inner.target()).cut_to(pixels).area(),
            _ => 0.0,
        })
        .sum()
}

/// Whether `layer` may draw with others: it is composited from its content alone,
/// which is one segment, by a quad the segment around it can draw, and that content stays in the
/// layer's bounds. A target of its own cuts what a layer draws past them, which a shared one would
/// show in a neighbour, save what lies outside `pixels`, which no target holds. A mask is of the whole
/// target. What lies inside it, whose quads that segment draws, goes along to the target it draws in, unless a layer is
/// wider than this layer, whose own target cuts it.
fn may_share(layer: &PendingOpacityLayer, on: Onto) -> bool {
    let own = pixels_of(layer.bounds);
    let parts = parts_of(layer, &own);
    let stays_in_one = |pixels: PixelBox| {
        let shown = pixels.cut_to(on.pixels);
        parts.iter().any(|part| shown.cut_to(*part) == shown)
    };
    let segment = &layer.final_segment;
    layer.placed_quads(on).is_some()
        && layer.filters.is_empty()
        && layer.items.iter().all(|item| match item {
            DrawItem::OpacityLayer(inner) => {
                let whole = pixels_of(inner.target());
                !inner.shown_as.is_empty()
                    && parts_of(inner, &whole)
                        .iter()
                        .all(|part| stays_in_one(*part))
            }
            // They share the passes of the others in the joined list (`filter_sheet`, `shadow_sheet`).
            DrawItem::Filter(op) => op.shown_as.is_some(),
            DrawItem::PathShadow(op) => op.shown_as.is_some(),
            _ => false,
        })
        && !segment.holds_a_mask()
        && segment
            .runs
            .iter()
            .all(|run| stays_in_one(run.ink.unwrap_or_else(|| segment.ink_of(&run.kind))))
}

/// The pixels the contents in the target of `layer` lie in: those of each that draws there, or `whole`, all of it.
fn parts_of<'a>(layer: &'a PendingOpacityLayer, whole: &'a PixelBox) -> &'a [PixelBox] {
    match &layer.shared {
        Some(SharedTarget::Holds { parts, .. }) => parts,
        _ => std::slice::from_ref(whole),
    }
}

pub(crate) fn pixels_of(bounds: Rect<f64>) -> PixelBox {
    PixelBox::of(bounds).rounded_out()
}

pub(super) fn are_cheaper_together(one: Rect<f64>, two: Rect<f64>) -> bool {
    let area = |rect: Rect<f64>| rect.width() * rect.height();
    area(one.union(&two)) <= area(one) + area(two) + STARTING_PIXELS
}
