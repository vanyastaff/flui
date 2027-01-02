//! What a layout decided to show of its children, kept as one answer that paint, hit testing,
//! the semantics visit and the reported clip read instead of computing their own; the semantics
//! and input-region walks read the reported clip.
//!
//! [`OverflowClip`] is the answer of a box that clips its children to its own size only while
//! one of them lies outside it (`RenderSingleChildViewport`, `RenderToolbarItems`,
//! `RenderToolbarPages`). A box written as its
//! configuration (ADR-0521) keeps none: its node keeps where the child lies, or whether it holds the
//! several it shows (`Kept`), and its hook
//! `clip` answers from that through [`clip_to_box`]. [`SliverParts`] is the answer of a sliver
//! that shows some of the children it lays out, whole or each under a clip of its own
//! (`RenderSliverList`, `RenderSliverVariedExtentList`, `RenderSliverFixedExtentList`,
//! `RenderSliverGrid`, `RenderSliverCarousel`, `RenderSliverWheel`, `RenderSliverResizingHeader`). [`InlineParts`] is
//! the answer of a text that places the children its spans embed on its lines
//! (`RenderParagraph`, `RenderEditable`, ADR-0452 §5): shown whole or absent. A sliver written as
//! its configuration keeps no record either: its node keeps the layout (`Through<Kept>`), and the
//! hook `clip_in_paint` answers from it (`sliver/sliver_clip.rs`).
//!
//! # The overflow clip
//!
//! - **One writer, on every exit.** `perform_layout` begins with [`OverflowClip::begin`], runs
//!   the object's own `lay_out`, which returns its size together with whether a child lies
//!   outside it, and ends with [`OverflowClip::commit`] of
//!   that result. An early `return Ok(..)` inside `lay_out` (no children) gives
//!   an answer as the last line does. A layout that returns `Err`, or panics and is caught by the
//!   pipeline, leaves what `begin` wrote: the box clips to the size it keeps, because the failed
//!   pass may already have moved children and no earlier answer is true of them. A box that keeps
//!   more records of the pass clears beside `begin` the ones paint, hit testing and the semantics
//!   visit read, and states in its own documentation what a failure leaves in the others.
//! - **No answer from a stand-in.** A descendant whose layout failed hands the box a stand-in
//!   size, a size this pass did not compute: zero in the pass where its layout fails, its last
//!   committed size in a later pass that skips it as poisoned. A pass that the walk reports as
//!   degraded therefore commits no answer either: the box keeps clipping as `begin` left it until
//!   it lays out again in a pass that is not degraded. A descendant that recovers below a relayout
//!   boundary lays the box out again in the frame it recovers in, since the pipeline lays out
//!   every degraded node above a recovered relayout root. A pass whose size the walk refuses once
//!   `perform_layout` returns commits no answer either, since the box keeps its old geometry.
//! - **The answer is the geometry.** A box that places children by offset answers whether a
//!   child's rectangle leaves its own ([`OverflowClip::leaves`]), every child it shows, not a
//!   proxy such as a target size or whether the child is positioned, which disagree with where
//!   the child lies on the exits that do not reach them.
//! - **Readers delegate.** `paint` pushes a clip only when [`OverflowClip::clip`] is `Some`, and
//!   `describe_approximate_paint_clip` returns that same value for every child, so the semantics
//!   walk and the input-region walk cut a child where paint cuts it. Hit testing needs no read:
//!   a box hit test rejects a point outside the box's own size, clipped or not.
//! - **Pure.** The readers are functions of the record and the size handed to them and run no
//!   user code, as the pipeline's walks require of these hooks.
//!
//! The record is a bool, not a rectangle: the rectangle is the box's size, which the hooks are
//! handed, and a stored copy would go stale on a size change committed without the record
//! (ADR-0224).
//!
//! # The shown children
//!
//! A child of a sliver that keeps [`SliverParts`] is in one of three states, and the record is
//! the only place that says which:
//!
//! - *shown*: it has a part ([`PartsBuilder::show`]); it is painted under the part's clip, hit only
//!   inside that clip, and published;
//! - *announced*: its slot was announced ([`PartsBuilder::announce`]) and it has no part; it is laid
//!   out and published, neither painted nor hit. A lazy sliver's pinned child is announced
//!   (ADR-0265): it lies outside the band, where a viewport under `Clip::None` would draw it;
//! - *absent*: neither; it is not painted, hit or published, though the pass may have laid it
//!   out.
//!
//! Contract:
//!
//! - **One writer, on every exit.** `perform_layout` is four statements: [`SliverParts::begin`]
//!   under the pass's constraints, the object's own `lay_out`, which fills the [`PartsBuilder`]
//!   it is handed and returns it with the geometry, and [`SliverParts::commit`] of that result,
//!   which hands the geometry on. A layout that returns `Err`, or panics and is caught by the
//!   pipeline, leaves the record empty as `begin` left it: no child is hit or published until a
//!   layout succeeds. The failed pass may already have laid children out and moved them, so no
//!   earlier answer is true of them. An error ends the frame, and the picture stays the last one
//!   painted, since paint skips a node that still needs layout. A panic poisons the sliver, and
//!   the record stays empty until the sliver or a descendant is marked as needing layout: in
//!   the pass that panics the walk hands its parent a zero stand-in geometry, clears the
//!   sliver's need for layout and paints it, and a later pass that skips the sliver as poisoned
//!   serves its parent the last geometry it committed. The sliver then paints a blank band of
//!   that extent, in which no child is hit or published, and the slivers after it keep their
//!   places. The record does not keep the last good pass for that band, since the failed pass
//!   may have moved the children it laid out. A pass whose
//!   geometry the walk refuses once `perform_layout` returns commits nothing either. A pass in
//!   which a child's layout failed and was handed a stand-in returns `Ok` and is committed:
//!   while the child remains unpoisoned, the pipeline keeps the sliver unsettled
//!   (`RenderFlags::LAYOUT_UNSETTLED`) so paint, hit testing and semantics all skip it; once the
//!   child poisons, the sliver settles and its other children stay shown.
//! - **Readers delegate.** [`SliverParts::paint`] draws the parts in the order the pass showed
//!   them, each under its clip; [`SliverParts::hit_test`] walks them in reverse and reaches a
//!   child only where its part's clip holds the point; `visits_child_for_semantics` is
//!   [`SliverParts::publishes`], and `describe_approximate_paint_clip` is
//!   [`SliverParts::clip_of`].
//! - **A sliver's hit position.** A sliver's hit test is handed a position along and across its
//!   scroll axis, not a point in its paint coordinates, and its context has neither the
//!   constraints nor the sliver's size. The record therefore keeps the axis and growth directions
//!   the layout saw and the paint extent of the geometry it committed with ([`SliverFrame`]),
//!   and the hit test maps the position to paint coordinates by the inverse of the rule
//!   `child_paint_offset` places a child by. The paint extent is not a second owner of the
//!   geometry: it is stored by the commit that hands the geometry on, only when the walk will
//!   accept it, and the walk stores that geometry unchanged, so the two are written by one pass.
//! - **Finite.** A part whose clip is not finite is refused: the child is not shown.
//! - **Read-only.** The readers decide from the record and what the hook is handed alone, and
//!   take `&self`: only a layout writes the record, so a child's hit test that the walk runs
//!   cannot change it.
//!
//! A child's offset is not in the record, nor the transform a wheel places it under: both are its
//! placement, which the pipeline commits (ADR-0544 §1). A part's opacity is, since it moves nothing and
//! paint alone reads it.
//!
//! # The placed inline children
//!
//! A child whose placeholder an ellipsis stands for, or a line cut drops, has no place on a line.
//! It is laid out, since its size decided how the lines broke, and [`InlineParts`] leaves it out:
//! not painted, not hit, not published.
//!
//! - **One writer, on every exit.** `perform_layout` begins with [`InlineParts::begin`] and
//!   commits the rectangles its painter answers once the text is laid out. A layout that returns
//!   `Err`, or panics and is caught by the pipeline, shows no child until one succeeds.
//! - **No answer from a stand-in.** A pass that was handed a stand-in size for a child broke its
//!   lines around a box no child has, so it commits nothing: the text shows and no child does
//!   until the object lays out again, in the frame the child recovers in.
//! - **Readers delegate.** Paint, hit testing and `visits_child_for_semantics` read
//!   [`InlineParts::shows`].
//! - **No rectangle.** A shown child's place is its parent data's committed offset, which the same
//!   pass writes; a field's readers take its scroll off it. What a child that is not shown holds
//!   there means nothing, and the transform to it answers it all the same: whoever reads one asks
//!   first whether the child is shown.

use flui_foundation::ShortSort as _;
use std::ops::Range;

use flui_foundation::geometry::{Offset, PRECISION_ERROR_TOLERANCE, Point, Rect, Size};
use flui_foundation::{Arity, Variable};
use flui_layer::StaysWithin;
use flui_painting::paint::Clip;
use flui_rendering::constraints::{
    AxisDirection, GrowthDirection, SliverConstraints, SliverFrame, SliverGeometry,
};
use flui_rendering::context::{PaintContext, SliverHitTestContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::traits::{PaintClip, PaintOpacity};
use flui_rendering::{
    BoxLayoutContext, BoxProtocol, ParentData, Protocol, RenderResult, RenderUpdateImpact,
};

/// Whether a box must clip its children to its size: `true` until a layout that returned `Ok`,
/// from a pass with no stand-in and with a size the walk accepts, says no child lies outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverflowClip {
    clips: bool,
}

impl OverflowClip {
    /// A record no layout has written: the box clips.
    pub(crate) const fn new() -> Self {
        Self { clips: true }
    }

    /// Starts a layout: the box clips until [`Self::commit`] says otherwise.
    pub(crate) fn begin(&mut self) {
        self.clips = true;
    }

    /// Ends a layout. `Ok((size, overflows))` stores `overflows` and hands `size` on when the
    /// pass is one the walk accepts: no descendant's layout in it was degraded to a stand-in, and
    /// `size` passes the walk's own check of a box's output
    /// ([`Protocol::validate_layout_output`]), which runs after `perform_layout` returns and
    /// fails the pass otherwise. `Err` stores nothing. In each of those cases the box keeps
    /// clipping as [`Self::begin`] left it.
    pub(crate) fn commit<A, PD>(
        &mut self,
        ctx: &BoxLayoutContext<'_, A, PD>,
        laid_out: RenderResult<(Size, bool)>,
    ) -> RenderResult<Size>
    where
        A: Arity,
        PD: ParentData + Default,
    {
        let (size, overflows) = laid_out?;
        let accepted = <BoxProtocol as Protocol>::validate_layout_output(
            "OverflowClip",
            ctx.constraints(),
            &size,
        )
        .is_ok();
        if accepted && !ctx.descendant_layout_degraded() {
            self.clips = overflows;
        }
        Ok(size)
    }

    /// Whether a child of `child_size` at `offset` leaves a box of `size` on any side by more
    /// than [`PRECISION_ERROR_TOLERANCE`]. A child aligned to the far edge sits at
    /// `size - child_size`, and adding `child_size` back can round past `size`: the tolerance
    /// keeps a child that fits from reading as one that overflows. It is absolute, 1e-10 px,
    /// more than one `f64` ulp of a side shorter than 2^19 px (524,288 px); on a longer side
    /// a child that fits can still read as leaving it by an ulp, and the box clips nothing of
    /// it.
    pub(crate) fn leaves(size: Size, offset: Offset, child_size: Size) -> bool {
        offset.dx < -PRECISION_ERROR_TOLERANCE
            || offset.dy < -PRECISION_ERROR_TOLERANCE
            || offset.dx + child_size.width - size.width > PRECISION_ERROR_TOLERANCE
            || offset.dy + child_size.height - size.height > PRECISION_ERROR_TOLERANCE
    }

    /// The box's rectangle when it must clip and `behavior` clips, else `None`.
    pub(crate) fn clip(&self, behavior: Clip, size: Size) -> Option<Rect> {
        (self.clips && behavior != Clip::None).then(|| Rect::from_origin_size(Point::ZERO, size))
    }
}

impl Default for OverflowClip {
    fn default() -> Self {
        Self::new()
    }
}

/// The impact of a change of how a child is seen that no layer carries (a matrix that may be a plain
/// move, a clip of the paint): the picture and what assistive technology is told.
pub(crate) fn seen_otherwise<T: PartialEq>(shown: &T, next: &T) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

/// The clip of a box of `size` that cuts what leaves it: by `behavior` where something `leaves`,
/// and no clip at all, so no layer for one, where nothing does.
pub(crate) fn clip_to_box(size: Size, behavior: Clip, leaves: bool) -> Option<PaintClip> {
    (leaves && behavior != Clip::None).then(|| PaintClip::Rect {
        rect: Rect::from_origin_size(Point::ZERO, size),
        behavior,
    })
}

/// What is drawn of a run of consecutive children: their slots and the clip they are drawn
/// under. Slots shown whole one after another share one part, so a band shown in slot order is
/// one part.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    /// Never empty.
    slots: Range<usize>,
    /// In the object's paint coordinates; `None` draws the children whole.
    clip: Option<Rect>,
    /// How opaque the children are drawn, from 0 to 1.
    opacity: f64,
    /// Where each keeps its place against the others that scroll, drawn in a space of its own
    /// ([`PaintContext::paint_child_in_own_space`]).
    stays: Option<StaysWithin>,
}

impl Part {
    /// Whether the part takes a hit at `at`, in the object's paint coordinates: everywhere
    /// without a clip, else inside the clip's half-open extent, as a box takes a hit inside its
    /// size. The extent is half-open in paint coordinates whatever the scroll direction: the
    /// clip's left and top edges take a hit, its right and bottom edges do not, as paint cuts it.
    fn takes(&self, at: Point) -> bool {
        self.clip.is_none_or(|clip| {
            at.x >= clip.left() && at.x < clip.right() && at.y >= clip.top() && at.y < clip.bottom()
        })
    }

    /// Whether the children are drawn whole and opaque, in the space of the sliver.
    fn is_plain(&self) -> bool {
        self.clip.is_none() && self.opacity == 1.0 && self.stays.is_none()
    }

    /// Paints the children in the order of their slots, under the clip and without the opacity.
    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let slots = self.slots.clone();
        let paint_child = |ctx: &mut PaintContext<'_, Variable>, slot| {
            if let Some(within) = self.stays {
                ctx.paint_child_in_own_space(slot, within);
            } else {
                ctx.paint_child(slot);
            }
        };
        match self.clip {
            Some(clip) => ctx.with_clip_rect(clip, Clip::HardEdge, |ctx| {
                slots.for_each(|slot| paint_child(ctx, slot));
            }),
            None => slots.for_each(|slot| paint_child(ctx, slot)),
        }
    }

    /// Takes `next` into this part when it shows the slot right after this part's last, whole,
    /// as opaque as this part does and in the same space, and says whether it did.
    fn absorb(&mut self, next: &Self) -> bool {
        let joins = self.clip.is_none()
            && next.clip.is_none()
            && self.opacity == next.opacity
            && self.stays == next.stays
            && self.slots.end == next.slots.start;
        if joins {
            self.slots.end = next.slots.end;
        }
        joins
    }
}

/// The parts and announced slots of one pass, in as little room as the common case needs. A
/// lazy sliver's render object is one heap block, which every frame that mounts one asks for
/// and the application start's heap baseline counts to the byte (`SliverParts` holds the size):
/// the first part, when it draws its slots whole and opaque and they fit in `u32`, lives inline, and only
/// a pass with another part or an announced slot spills into a block the record keeps from then
/// on.
#[derive(Debug, Clone, Default)]
struct Parts {
    /// The first part, drawn whole and opaque; empty when the first part is not or there is none.
    first: Range<u32>,
    /// The parts after `first` (all of them while `first` is empty), and the announced slots.
    spill: Option<Box<Spill>>,
}

/// Result of looking up a shown child slot in [`Parts`].
#[derive(Clone, Copy)]
struct ShownSlot {
    clip: Option<Rect>,
}

/// Threshold above which unordered spilled parts build a slot-sorted lookup
/// table on [`SliverParts::commit`] so `publishes` and `clip_of` stay `O(log P)`.
const UNORDERED_INDEX_THRESHOLD: usize = 8;

#[derive(Debug, Clone)]
struct Spill {
    parts: Vec<Part>,
    announced: Vec<usize>,
    /// True while `parts` are disjoint and strictly ascending by `slots.start`
    /// (and all come after `Parts::first`).
    slot_ordered: bool,
    /// Sorted `(slots, clip)` index built on commit when `!slot_ordered` and
    /// `parts.len() > UNORDERED_INDEX_THRESHOLD`.
    by_slot: Vec<(Range<usize>, Option<Rect>)>,
}

impl Default for Spill {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            announced: Vec::new(),
            slot_ordered: true,
            by_slot: Vec::new(),
        }
    }
}

impl Parts {
    /// Empties the parts and the announced slots, keeping the spill's capacity.
    fn clear(&mut self) {
        self.first = 0..0;
        if let Some(spill) = &mut self.spill {
            spill.parts.clear();
            spill.announced.clear();
            spill.slot_ordered = true;
            spill.by_slot.clear();
        }
    }

    fn spill(&mut self) -> &mut Spill {
        self.spill.get_or_insert_default()
    }

    /// The parts after `first`, in paint order.
    fn spilled(&self) -> &[Part] {
        self.spill.as_deref().map_or(&[], |spill| &spill.parts)
    }

    fn announced(&self) -> &[usize] {
        self.spill.as_deref().map_or(&[], |spill| &spill.announced)
    }

    /// The inline first part, if there is one.
    fn first(&self) -> Option<Part> {
        let slots = self.first.start as usize..self.first.end as usize;
        (!slots.is_empty()).then_some(Part {
            slots,
            clip: None,
            opacity: 1.0,
            stays: None,
        })
    }

    /// Every part, in paint order.
    fn iter(&self) -> impl DoubleEndedIterator<Item = Part> + '_ {
        self.first()
            .into_iter()
            .chain(self.spilled().iter().cloned())
    }

    /// Adds `part` after the others, joined to the last one when it continues it.
    fn push(&mut self, part: Part) {
        if self.spilled().is_empty()
            && part.is_plain()
            && let (Ok(start), Ok(end)) = (
                u32::try_from(part.slots.start),
                u32::try_from(part.slots.end),
            )
        {
            if self.first.is_empty() {
                self.first = start..end;
                return;
            }
            if self.first.end == start {
                self.first.end = end;
                return;
            }
        }
        let first_end = self.first.end as usize;
        let spill = self.spill();
        if !spill
            .parts
            .last_mut()
            .is_some_and(|last| last.absorb(&part))
        {
            let prev_end = spill.parts.last().map_or(first_end, |last| last.slots.end);
            if part.slots.start < prev_end {
                spill.slot_ordered = false;
            }
            spill.parts.push(part);
        }
    }

    /// Moves the inline first part to the front of the spill, where it keeps its place in paint
    /// order.
    fn spill_first(&mut self) {
        if let Some(first) = self.first() {
            self.first = 0..0;
            let spill = self.spill();
            if spill
                .parts
                .first()
                .is_some_and(|head| head.slots.start < first.slots.end)
            {
                spill.slot_ordered = false;
            }
            spill.parts.insert(0, first);
        }
    }

    /// Finalizes sorted lookup invariants on commit (`O(log P)` `publishes` and `clip_of`).
    fn prepare_lookup(&mut self) {
        let Some(spill) = self.spill.as_deref_mut() else {
            return;
        };
        if spill.announced.len() > 1 && !spill.announced.is_sorted() {
            spill.announced.sort_unstable();
            spill.announced.dedup();
        }
        spill.by_slot.clear();
        if !spill.slot_ordered && spill.parts.len() > UNORDERED_INDEX_THRESHOLD {
            spill
                .by_slot
                .extend(spill.parts.iter().map(|p| (p.slots.clone(), p.clip)));
            spill.by_slot.sort_unstable_by_key(|(slots, _)| slots.start);
        }
    }

    /// Looks up whether `slot` is shown in any part, and its clip if so.
    fn find_shown(&self, slot: usize) -> Option<ShownSlot> {
        if (self.first.start as usize..self.first.end as usize).contains(&slot) {
            return Some(ShownSlot { clip: None });
        }
        let spill = self.spill.as_deref()?;
        if spill.slot_ordered {
            let idx = spill.parts.partition_point(|part| part.slots.end <= slot);
            let part = spill.parts.get(idx)?;
            return part
                .slots
                .contains(&slot)
                .then_some(ShownSlot { clip: part.clip });
        }
        if !spill.by_slot.is_empty() {
            let idx = spill
                .by_slot
                .partition_point(|(slots, _)| slots.end <= slot);
            let (slots, clip) = spill.by_slot.get(idx)?;
            return slots.contains(&slot).then_some(ShownSlot { clip: *clip });
        }
        spill
            .parts
            .iter()
            .find(|part| part.slots.contains(&slot))
            .map(|part| ShownSlot { clip: part.clip })
    }

    fn is_announced(&self, slot: usize) -> bool {
        let announced = self.announced();
        announced.binary_search(&slot).is_ok()
    }
}

/// What one layout shows: its parts in paint order, the slots it lays out and publishes without
/// drawing, and the directions it was laid out in. Built by [`SliverParts::begin`] and stored
/// by [`SliverParts::commit`].
#[derive(Debug)]
pub(crate) struct PartsBuilder {
    parts: Parts,
    axis_direction: AxisDirection,
    growth_direction: GrowthDirection,
}

impl PartsBuilder {
    /// Shows the child in `slot`: painted, hit and published, cut to `clip` (in the object's
    /// paint coordinates) when there is one. A clip that is not finite is refused, and the child
    /// is not shown. Children paint in the order they are shown.
    pub(crate) fn show(&mut self, slot: usize, clip: Option<Rect>) {
        if clip.is_some_and(|clip| !clip.is_finite()) {
            return;
        }
        self.parts.push(Part {
            slots: slot..slot + 1,
            clip,
            opacity: 1.0,
            stays: None,
        });
    }

    /// Shows the child in `slot` whole, as one that moves against what is shown beside it: a header
    /// kept at the edge of the viewport while the rows scroll under it. It keeps its recording as it
    /// moves (ADR-0622 §5), and the raster side holds it over `within` of a scroll (ADR-0639 §4).
    pub(crate) fn show_in_own_space(&mut self, slot: usize, within: StaysWithin) {
        self.parts.push(Part {
            slots: slot..slot + 1,
            clip: None,
            opacity: 1.0,
            stays: Some(within),
        });
    }

    /// Shows the child in `slot` whole, at an opacity of 0 to 1. It moves nothing and hides
    /// nothing from a hit or a reader: at 0 the child is hit and published, and only not seen.
    pub(crate) fn show_faded(&mut self, slot: usize, opacity: f64) {
        self.parts.push(Part {
            slots: slot..slot + 1,
            clip: None,
            opacity,
            stays: None,
        });
    }

    /// Announces the child in `slot`: laid out and published, neither painted nor hit.
    pub(crate) fn announce(&mut self, slot: usize) {
        self.parts.spill().announced.push(slot);
    }

    /// Puts the children in the order of their slots, the order a lazy sliver paints its
    /// children in: the element tree attaches them in any order, not the order of their logical
    /// indices (`LazyChildren` in `flui-view` stamps each child's index and keeps no insertion
    /// cursor). The slivers that sort show each slot once, so the sort needs no
    /// stability and asks the heap for no scratch. Children shown in slot order already are one
    /// inline part, which needs nothing.
    pub(crate) fn order_by_slot(&mut self) {
        if self.parts.spilled().is_empty() {
            return;
        }
        self.parts.spill_first();
        let spill = self.parts.spill();
        spill.parts.sort_short_by_key(|part| part.slots.start);
        spill.parts.dedup_by(|next, last| last.absorb(next));
        spill.slot_ordered = true;
    }
}

/// Which children of a sliver the last committed layout shows, announces or leaves absent, or
/// nothing when no layout has committed since the last one began.
#[derive(Debug, Clone, Default)]
pub(crate) struct SliverParts {
    parts: Parts,
    /// The frame of the committed pass; `None` while the record is empty.
    frame: Option<SliverFrame>,
}

// A lazy sliver's render object is one heap block, and `perf/baseline/app_start.toml` counts
// the blocks of the slivers an application starts with to the byte: 32 bytes is the record's
// size that baseline was taken at, so a larger record raises it.
const _: () = assert!(std::mem::size_of::<SliverParts>() <= 32);

impl SliverParts {
    /// A record no layout has written: nothing is shown.
    pub(crate) const fn new() -> Self {
        Self {
            parts: Parts {
                first: 0..0,
                spill: None,
            },
            frame: None,
        }
    }

    /// Starts a layout under `constraints`: the record is empty until [`Self::commit`], and the
    /// pass reuses its buffers.
    pub(crate) fn begin(&mut self, constraints: &SliverConstraints) -> PartsBuilder {
        let mut parts = std::mem::take(&mut self.parts);
        parts.clear();
        self.frame = None;
        PartsBuilder {
            parts,
            axis_direction: constraints.axis_direction,
            growth_direction: constraints.growth_direction,
        }
    }

    /// Ends a layout. `Ok((geometry, pass))` stores the pass, with the geometry's paint extent,
    /// when the walk will accept the geometry (`SliverGeometry::validation_error`, the refusal of
    /// `SliverProtocol::validate_layout_output`, which runs after `perform_layout` returns), and
    /// hands the geometry on either way. Otherwise the record stays as [`Self::begin`] left it:
    /// empty, keeping the refused pass's buffers for the next one. On `Err` the pass is gone,
    /// and so are its buffers.
    pub(crate) fn commit(
        &mut self,
        laid_out: RenderResult<(SliverGeometry, PartsBuilder)>,
    ) -> RenderResult<SliverGeometry> {
        let (geometry, mut pass) = laid_out?;
        let accepted = geometry.validation_error().is_none();
        if accepted {
            pass.parts.prepare_lookup();
        } else {
            pass.parts.clear();
        }
        self.parts = pass.parts;
        self.frame = accepted.then_some(SliverFrame::new(
            pass.axis_direction,
            pass.growth_direction,
            geometry.paint_extent,
        ));
        Ok(geometry)
    }

    /// How many children the committed pass shows.
    pub(crate) fn shown_count(&self) -> usize {
        self.parts.iter().map(|part| part.slots.len()).sum()
    }

    /// Whether the child in `slot` is published: shown or announced.
    pub(crate) fn publishes(&self, slot: usize) -> bool {
        self.parts.find_shown(slot).is_some() || self.parts.is_announced(slot)
    }

    /// The clip the child in `slot` is drawn under, when it is shown under one.
    pub(crate) fn clip_of(&self, slot: usize) -> Option<Rect> {
        self.parts.find_shown(slot).and_then(|shown| shown.clip)
    }

    /// Paints the children in order, each part's under its clip as a hard edge. Consecutive parts
    /// of one opacity below 1 are composited as one group.
    pub(crate) fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let mut parts = self.parts.iter().peekable();
        while let Some(part) = parts.next() {
            if part.opacity == 1.0 {
                part.paint(ctx);
                continue;
            }
            ctx.with_opacity(PaintOpacity::new(part.opacity), |ctx| {
                part.paint(ctx);
                while let Some(next) = parts.next_if(|next| next.opacity == part.opacity) {
                    next.paint(ctx);
                }
            });
        }
    }

    /// Hit tests the children in reverse paint order, so a child painted over another takes the
    /// hit first. A child takes it only inside its part's clip; the child at its committed
    /// offset decides the rest.
    pub(crate) fn hit_test<PD: ParentData>(
        &self,
        ctx: &mut SliverHitTestContext<'_, Variable, PD>,
    ) -> bool {
        let Some(frame) = self.frame else {
            return false;
        };
        let at = frame.paint_position(ctx.main_axis(), ctx.cross_axis());
        for part in self.parts.iter().rev() {
            if !part.takes(at) {
                continue;
            }
            for slot in part.slots.rev() {
                if ctx.hit_test_child_at_layout_offset(slot) {
                    return true;
                }
            }
        }
        false
    }
}

/// The inline children a text object's layout placed on its lines: one answer per child, in
/// slot order.
#[derive(Debug, Clone, Default)]
pub(crate) struct InlineParts {
    /// `None` until a pass places children: a page holds a text object for each of its texts,
    /// and nearly all of them embed none.
    placed_children: Option<Box<PlacedChildren>>,
}

/// Whether the last committed pass placed each child; empty when none has committed since the
/// last one began.
#[derive(Debug, Clone, Default)]
struct PlacedChildren(Vec<bool>);

const _: () = assert!(std::mem::size_of::<InlineParts>() == std::mem::size_of::<usize>());

impl InlineParts {
    /// A record no layout has written: no child is shown.
    pub(crate) const fn new() -> Self {
        Self {
            placed_children: None,
        }
    }

    /// Starts a layout: no child is shown until [`Self::commit`].
    pub(crate) fn begin(&mut self) {
        if let Some(placed_children) = &mut self.placed_children {
            placed_children.0.clear();
        }
    }

    /// Keeps the children `rects` places, one entry per child. A pass that handed the object a
    /// stand-in size for a child commits nothing.
    pub(crate) fn commit(
        &mut self,
        ctx: &BoxLayoutContext<'_, Variable, BoxParentData>,
        rects: &[Option<Rect>],
    ) {
        if ctx.descendant_layout_degraded() || rects.is_empty() {
            return;
        }
        let placed = &mut self.placed_children.get_or_insert_default().0;
        placed.clear();
        placed.extend(rects.iter().map(Option::is_some));
    }

    /// Whether the last committed pass placed the child at `slot`.
    pub(crate) fn shows(&self, slot: usize) -> bool {
        self.placed_children
            .as_ref()
            .and_then(|placed_children| placed_children.0.get(slot).copied())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use flui_foundation::geometry::Rect;
    use flui_rendering::constraints::{
        AxisDirection, GrowthDirection, SliverConstraints, SliverGeometry,
    };
    use flui_rendering::view::ScrollDirection;

    use super::SliverParts;

    /// The constraints of a sliver at the top of a 300×300 viewport that scrolls down.
    fn at_the_top() -> SliverConstraints {
        SliverConstraints::new(
            AxisDirection::TopToBottom,
            GrowthDirection::Forward,
            ScrollDirection::Idle,
            0.0,
            0.0,
            0.0,
            300.0,
            300.0,
            AxisDirection::LeftToRight,
            300.0,
            300.0,
            0.0,
        )
    }

    /// A part whose clip is not finite is not shown, painted, hit or published, and the
    /// record reports no clip for it; the finite part beside it is shown. No keeper's public
    /// API builds such a clip (every mask and box it clips by is finite), so the refusal is
    /// read here, on the record.
    #[test]
    fn harness_a_part_with_a_non_finite_clip_is_not_shown() {
        let finite = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
        let mut shown = SliverParts::new();
        for clip in [
            Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 10.0),
            Rect::from_ltrb(f64::NEG_INFINITY, 0.0, 10.0, 10.0),
            Rect::from_ltrb(0.0, f64::NAN, 10.0, 10.0),
        ] {
            let mut pass = shown.begin(&at_the_top());
            pass.show(0, Some(clip));
            pass.show(1, Some(finite));
            let geometry = shown
                .commit(Ok((SliverGeometry::new(10.0, 10.0, 0.0), pass)))
                .expect("the geometry is valid");
            assert_eq!(geometry, SliverGeometry::new(10.0, 10.0, 0.0));
            assert!(!shown.publishes(0), "{clip:?}: the part is not published");
            assert_eq!(shown.clip_of(0), None, "{clip:?}: no clip is reported");
            assert_eq!(
                shown
                    .parts
                    .iter()
                    .map(|part| part.slots)
                    .collect::<Vec<Range<usize>>>(),
                vec![1..2],
                "{clip:?}: only the finite part is painted and hit"
            );
            assert_eq!(shown.clip_of(1), Some(finite), "{clip:?}");
        }
    }

    /// A geometry the walk refuses (`SliverGeometry::validation_error`) is handed on for the
    /// walk to refuse, and the record stays empty: no lazy sliver's public API builds one, so
    /// the gate is read here, on the record.
    #[test]
    fn a_geometry_the_walk_refuses_leaves_the_record_empty() {
        let mut shown = SliverParts::new();
        let mut pass = shown.begin(&at_the_top());
        pass.show(0, None);
        pass.announce(1);
        let good = SliverGeometry::new(10.0, 10.0, 0.0);
        assert_eq!(shown.commit(Ok((good, pass))).expect("handed on"), good);
        assert!(shown.publishes(0) && shown.publishes(1), "precondition");

        let mut pass = shown.begin(&at_the_top());
        pass.show(0, None);
        pass.announce(1);
        let refused = SliverGeometry::new(-10.0, 10.0, 0.0);
        assert!(refused.validation_error().is_some(), "precondition");
        assert_eq!(
            shown.commit(Ok((refused, pass))).expect("handed on"),
            refused
        );
        assert!(
            shown.shown_count() == 0 && !shown.publishes(0) && !shown.publishes(1),
            "a refused geometry shows and announces nothing"
        );
    }

    /// Consecutive slots shown whole are one part, in the order shown or, after
    /// `order_by_slot`, in slot order; a gap or a clip starts a part of its own. The parts are
    /// how many blocks paint and hit testing walk, which no public API shows, so the count is
    /// read here, on the record.
    #[test]
    fn consecutive_slots_shown_whole_are_one_part() {
        let clip = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
        let mut shown = SliverParts::new();
        let mut pass = shown.begin(&at_the_top());
        for slot in [3, 4, 5, 7] {
            pass.show(slot, None);
        }
        pass.show(8, Some(clip));
        pass.show(9, Some(clip));
        pass.show(10, None);
        let geometry = SliverGeometry::new(10.0, 10.0, 0.0);
        shown.commit(Ok((geometry, pass))).expect("handed on");
        let parts: Vec<(Range<usize>, Option<Rect>)> = shown
            .parts
            .iter()
            .map(|part| (part.slots.clone(), part.clip))
            .collect();
        assert_eq!(
            parts,
            vec![
                (3..6, None),
                (7..8, None),
                (8..9, Some(clip)),
                (9..10, Some(clip)),
                (10..11, None)
            ]
        );
        assert_eq!(shown.shown_count(), 7);
        assert!(!shown.publishes(2) && !shown.publishes(6) && !shown.publishes(11));
        assert!((3..6).chain(7..11).all(|slot| shown.publishes(slot)));
        assert_eq!(shown.clip_of(4), None);
        assert_eq!(shown.clip_of(9), Some(clip));

        let mut pass = shown.begin(&at_the_top());
        for slot in [5, 2, 3, 4, 0] {
            pass.show(slot, None);
        }
        pass.order_by_slot();
        shown.commit(Ok((geometry, pass))).expect("handed on");
        let parts: Vec<Range<usize>> = shown.parts.iter().map(|part| part.slots).collect();
        assert_eq!(parts, vec![0..1, 2..6]);
        assert_eq!(shown.shown_count(), 5);
    }

    /// A band shown whole in slot order, sorted or not, is one inline part: the record asks the
    /// heap for nothing until a pass shows a second part or announces a slot. A slot past `u32`
    /// is shown from the spill.
    #[test]
    fn a_band_shown_in_slot_order_asks_the_heap_for_nothing() {
        let geometry = SliverGeometry::new(10.0, 10.0, 0.0);
        let mut shown = SliverParts::new();
        for sorts in [false, true] {
            let mut pass = shown.begin(&at_the_top());
            for slot in 0..40 {
                pass.show(slot, None);
            }
            if sorts {
                pass.order_by_slot();
            }
            shown.commit(Ok((geometry, pass))).expect("handed on");
            assert!(
                shown.parts.spill.is_none(),
                "sorted {sorts}: nothing spilled"
            );
            assert_eq!(shown.shown_count(), 40, "sorted {sorts}");
            assert!(
                shown.publishes(39) && !shown.publishes(40),
                "sorted {sorts}"
            );
        }

        #[cfg(target_pointer_width = "64")]
        {
            let far = u32::MAX as usize + 1;
            let mut pass = shown.begin(&at_the_top());
            pass.show(far - 1, None);
            pass.show(far, None);
            shown.commit(Ok((geometry, pass))).expect("handed on");
            let parts: Vec<Range<usize>> = shown.parts.iter().map(|part| part.slots).collect();
            assert_eq!(parts, vec![far - 1..far + 1], "one part, from the spill");
            assert!(shown.publishes(far) && shown.publishes(far - 1));
        }
    }

    /// Both slot-ordered spilled parts and unordered spilled parts past the
    /// index threshold answer `publishes` and `clip_of` via binary search
    /// (`by_slot` / `announced`) identically to a linear scan, while
    /// preserving paint order for unordered parts.
    #[test]
    fn spilled_ordered_and_unordered_parts_and_announcements_resolve_clips_and_publication() {
        let geometry = SliverGeometry::new(100.0, 100.0, 0.0);
        let mut shown = SliverParts::new();

        // 1. Unordered parts (> UNORDERED_INDEX_THRESHOLD = 8) + unsorted duplicate announcements.
        let mut pass = shown.begin(&at_the_top());
        let unordered_slots: Vec<usize> = (0..20).rev().map(|i| i * 3 + 1).collect();
        for &slot in &unordered_slots {
            let clip =
                (slot % 2 == 0).then(|| Rect::from_ltrb(0.0, slot as f64, 10.0, slot as f64 + 5.0));
            pass.show(slot, clip);
        }
        for announced in [90, 2, 44, 2, 90, 0] {
            pass.announce(announced);
        }
        shown.commit(Ok((geometry, pass))).expect("handed on");

        // Paint order must remain the exact reverse-slot show order.
        let paint_slots: Vec<usize> = shown.parts.iter().flat_map(|part| part.slots).collect();
        assert_eq!(paint_slots, unordered_slots);
        assert!(
            !shown
                .parts
                .spill
                .as_ref()
                .expect("spilled")
                .by_slot
                .is_empty(),
            "unordered parts above threshold build by_slot lookup table"
        );

        for slot in 0..100 {
            let in_unordered = unordered_slots.contains(&slot);
            let in_announced = [0, 2, 44, 90].contains(&slot);
            assert_eq!(
                shown.publishes(slot),
                in_unordered || in_announced,
                "unordered publishes({slot})"
            );
            let expected_clip = (in_unordered && slot % 2 == 0)
                .then(|| Rect::from_ltrb(0.0, slot as f64, 10.0, slot as f64 + 5.0));
            assert_eq!(
                shown.clip_of(slot),
                expected_clip,
                "unordered clip_of({slot})"
            );
        }

        // 2. Slot-ordered spilled parts (clipped, so they cannot merge into `first`).
        let mut pass = shown.begin(&at_the_top());
        for i in 0..16 {
            let slot = i * 2;
            let clip = Rect::from_ltrb(0.0, i as f64, 20.0, i as f64 + 10.0);
            pass.show(slot, Some(clip));
        }
        shown.commit(Ok((geometry, pass))).expect("handed on");
        let spill = shown.parts.spill.as_ref().expect("spilled");
        assert!(spill.slot_ordered && spill.by_slot.is_empty());
        for slot in 0..35 {
            if slot < 32 && slot % 2 == 0 {
                let i = slot / 2;
                assert!(shown.publishes(slot));
                assert_eq!(
                    shown.clip_of(slot),
                    Some(Rect::from_ltrb(0.0, i as f64, 20.0, i as f64 + 10.0))
                );
            } else {
                assert!(!shown.publishes(slot));
                assert_eq!(shown.clip_of(slot), None);
            }
        }
    }
}
