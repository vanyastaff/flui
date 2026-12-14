//! `RenderSliverVariedExtentList`: a request-strategy lazy list whose items take the extent
//! a delegate gives each of them.
//!
//! The list walks the band of `RenderSliverList` ([`super::virtualized_band`]) with the
//! authored extent source: an item's extent is its [`ItemExtentDelegate`]'s answer for its
//! index and the list's [`ItemExtentDimensions`], asked once, stored in the offset index and
//! read back as stored, and its child is laid out tight on the main axis at exactly that
//! extent, whatever size the child would take. Offsets are sums of stored extents, so a layout
//! after the answers are known costs `O(log n)` in the item count plus the band.
//!
//! # How much one layout asks
//!
//! - A count of at most [`EAGER_EXTENT_LIMIT`](crate::EAGER_EXTENT_LIMIT): every item not yet
//!   answered, so all of them in the first layout and after an invalidation. The scroll extent
//!   is exact from that layout on, so a scrollbar's thumb stays put and a jump to an offset
//!   lands exactly.
//! - A count above the limit, the endless one (`usize::MAX`) included: the items its band
//!   reaches. The rest are estimated at the mean of the band's answers, the scroll extent is
//!   provisional until every item is asked, and an answer above the first visible item that
//!   differs from its estimate is returned as a scroll-offset correction, so the visible items
//!   keep their place. The band spans at most a thousand items that take room, counted from
//!   the first visible item, and one walk asks at most a thousand answers it did not hold.
//!
//! An item whose answer is zero takes no room, so it is never built: a run of zero extents of
//! any length, wherever it lies, leaves the visible rows past it built.
//!
//! # Every writer of the offset index
//!
//! - **The walk's `set_count`** at the start of each pass repeats the count the lazy element
//!   last told [`set_item_count`](RenderSliverVariedExtentList::set_item_count), the count's
//!   one source. An index whose builder answers no child truncates the count there, and the
//!   count the element reports next is the truth.
//! - **An answer the walk asks** is stored with `set_measured` the first time the walk reaches
//!   its index, against the first item visible at that layout's scroll offset.
//! - **The adaptive estimate** re-hints only the items not yet asked, in a layout that asked
//!   something; a layout that leaves every item answered sets it to the mean of every answer,
//!   for the items a larger count adds.
//! - **A change of answers** is the [`AnswerSettlement`]'s: an invalidation (a delegate whose
//!   `should_relayout` answers true, one of another type, or new dimensions while the delegate
//!   reads them) marks the answers stale, and the next layout forgets them. Every layout takes
//!   the point the viewport shows before the first answer moves and returns how far the
//!   answers moved it, alone, as the correction of a pass that does nothing else. Its module
//!   documentation states the rules for a refusal, a panic and a list not yet shown.
//!
//! A pinned row outside the band adds no stored answer: one the index holds none for is asked
//! once and its answer kept by the settlement beside the index, since a pin moves no offset
//! (ADR-0265 §2), and a band that reaches it later stores that answer without asking again.
//!
//! With [`StickyRows`] the header of the section at the leading edge is painted there over the
//! rows until the next header pushes it off (`super::band_parts`); a header the band has left is
//! asked once like any item, kept built through [`RenderSliverVariedExtentList::kept_outside_band`]
//! and laid out at its answer. Its extent is the list's scroll obstruction, and
//! [`RenderSliverVariedExtentList::reveal_offset`] reveals an item below it.
//!
//! Extents known only by laying an item out are `RenderSliverList`'s.

use std::fmt;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};

use flui_rendering::{
    constraints::{SliverGeometry, child_paint_offset, grid_child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    protocol::ChildLayout,
    traits::RenderSliver,
    virtualization::Virtualizer,
};

use super::answer_settlement::{AnswerSettlement, Settled};
use super::band_parts::{BandParts, add_correction};
use super::item_extent::{ItemAnswers, ItemExtentDelegate, ItemExtentDimensions};
use super::logical_slot_map::LogicalSlotMap;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::{Placed, Placement, PlacementTrack};
use super::sticky_rows::{StickyRows, replace_sticky_rows, sticky_obstruction_before};
use super::virtualized_band::{
    AuthoredExtents, BandExtents, constraints_to_scroll_window, walk_virtualizer_band,
};
use crate::shown::{PartsBuilder, SliverParts};

/// The extent an item not yet asked is estimated at before the band has an answer to adapt
/// to, in logical pixels. The first layout replaces it with the mean of its answers, so it
/// decides only how many items that layout's first query covers.
const FIRST_ESTIMATE: f64 = 50.0;

/// A request-strategy lazy list whose items take the extent a delegate gives each of them
/// (see the module documentation).
///
/// The element tree builds the children: `SliverAdaptorElement<RenderSliverVariedExtentList>`
/// in `flui-view` services the build requests this object emits for the absent items of its
/// band and evicts the children outside the band it retains.
///
/// # Construction
///
/// ```
/// use flui_objects::{ItemExtentDelegate, ItemExtentDimensions, RenderSliverVariedExtentList};
///
/// /// Even rows 40 px, odd rows 80 px.
/// #[derive(Debug)]
/// struct Alternating;
///
/// impl ItemExtentDelegate for Alternating {
///     fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
///         if index.is_multiple_of(2) { 40.0 } else { 80.0 }
///     }
///
///     fn depends_on_dimensions(&self) -> bool {
///         false
///     }
///
///     fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
///         false
///     }
/// }
///
/// let list = RenderSliverVariedExtentList::new(std::rc::Rc::new(Alternating), 1_000);
/// assert_eq!(list.item_count(), 1_000);
/// ```
pub struct RenderSliverVariedExtentList {
    /// Total known item count, as the element last told it.
    item_count: usize,
    collection: Option<flui_semantics::SemanticsCollection>,
    /// The collection's accessible name, published on its list node.
    collection_label: Option<std::sync::Arc<str>>,

    /// What gives each item its extent.
    delegate: Rc<dyn ItemExtentDelegate>,
    /// The dimensions the stored answers were asked under; `None` before the first layout.
    dimensions: Option<ItemExtentDimensions>,

    /// The offset index: the stored answers, and estimates for the items not yet asked.
    virtualizer: Virtualizer,
    /// Logical → dense-slot map rebuilt from parent data on every pass; a field to reuse the
    /// allocation.
    logical_to_slot: LogicalSlotMap,
    /// What a change of answers owes the viewport: stale answers, whether a layout has shown
    /// the list, and the point a layout that has not returned took.
    settlement: AnswerSettlement,

    /// The children the last layout positioned in the band, shown, and the pinned residents it
    /// laid out outside it, announced. Paint, hit testing and the semantics visit read it.
    shown: SliverParts,
    /// The item count already warned about for an unbounded main axis.
    warned_unbounded: Option<usize>,

    /// Animates the children of an animated list into their new positions.
    placement: PlacementTrack,
    /// The children the last pass positioned; a field to reuse the allocation.
    placed: Vec<Placed>,
    /// The pinned residents outside the band (`set_pinned_indices`).
    pinned: PinnedChildren,
    /// The headers of the list's sections, when its rows stick (`set_sticky_rows`).
    sticky: Option<Rc<StickyRows>>,
    /// The stuck header the last layout wants built outside its band.
    kept_outside_band: Option<usize>,
}

impl RenderSliverVariedExtentList {
    /// A list of `item_count` items whose extents `delegate` gives. The delegate is shared, so
    /// the view that configures the list hands the same one on across rebuilds.
    #[must_use]
    pub fn new(delegate: Rc<dyn ItemExtentDelegate>, item_count: usize) -> Self {
        Self {
            item_count,
            collection: None,
            collection_label: None,
            delegate,
            dimensions: None,
            virtualizer: Virtualizer::new(item_count, FIRST_ESTIMATE),
            logical_to_slot: LogicalSlotMap::new(),
            settlement: AnswerSettlement::new(),
            shown: SliverParts::new(),
            warned_unbounded: None,
            placement: PlacementTrack::default(),
            placed: Vec::new(),
            pinned: PinnedChildren::default(),
            sticky: None,
            kept_outside_band: None,
        }
    }

    /// The known item count (the data source's length as last told).
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Where item `index` starts, in logical pixels from the list's start: the sum of the
    /// extents stored before it. Once a count of at most
    /// [`EAGER_EXTENT_LIMIT`](crate::EAGER_EXTENT_LIMIT) is laid out every one of them is an
    /// answer, so the offset is exact; above it the items not yet asked count at their
    /// estimate. `None` at or past the count the last layout held.
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn item_offset(&self, index: usize) -> Option<f64> {
        (index < self.virtualizer.len()).then(|| self.virtualizer.offset_of(index))
    }

    /// The scroll obstruction, in logical pixels, that this list's sticky header paints in front
    /// of item `index`: `0.0` when the list has no sticky rows, `index` precedes the first
    /// header, or `index` is itself the header.
    ///
    /// Complexity: `O(log n)` in the number of headers.
    #[must_use]
    pub fn obstruction_before_item(&self, index: usize) -> f64 {
        sticky_obstruction_before(self.sticky.as_deref(), &self.virtualizer, index)
    }

    /// The scroll offset, in logical pixels from the list's start, that reveals item `index` at
    /// the leading edge: [`item_offset`](Self::item_offset), less
    /// [`obstruction_before_item`](Self::obstruction_before_item), so the item lands below its
    /// section's stuck header rather than behind it. Not below zero.
    ///
    /// Complexity: `O(log n)` in the item count and in the number of headers.
    #[must_use]
    pub fn reveal_offset(&self, index: usize) -> Option<f64> {
        let offset = self.item_offset(index)?;
        Some((offset - self.obstruction_before_item(index)).max(0.0))
    }

    /// Sticks the header of the section at the leading edge, or none with `None`: the header
    /// of the first visible item is painted at the leading edge over the rows until the next
    /// header pushes it off, stays built while the band has left it
    /// ([`kept_outside_band`](Self::kept_outside_band)), and its extent is the list's scroll
    /// obstruction. Headers equal to the ones held, shared or not, are no change.
    pub fn set_sticky_rows(
        &mut self,
        sticky: Option<&Rc<StickyRows>>,
    ) -> flui_rendering::RenderUpdateImpact {
        replace_sticky_rows(&mut self.sticky, sticky)
    }

    /// The stuck header the last layout wants built though it lies outside the band it
    /// retained, which the element keeps beside the children a keep-alive lease holds.
    #[must_use]
    pub fn kept_outside_band(&self) -> Option<usize> {
        self.kept_outside_band
    }

    /// Replaces the delegate. Every answer is forgotten and asked again when the new delegate
    /// is of another type or its `should_relayout` answers true; otherwise the stored answers
    /// stand and nothing is laid out again. The delegate the list holds already, handed on
    /// through the shared `Rc`, is no change and is not asked.
    pub fn set_delegate(
        &mut self,
        delegate: Rc<dyn ItemExtentDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        if Rc::ptr_eq(&delegate, &self.delegate) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let replaced = !crate::dynamic_type::same_concrete_type(&*delegate, &*self.delegate)
            || delegate.should_relayout(&*self.delegate);
        // The old delegate's `Drop` is user code: it runs once the list's state is committed.
        let old = std::mem::replace(&mut self.delegate, delegate);
        let impact = if replaced {
            self.settlement.invalidate();
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        };
        drop(old);
        impact
    }

    /// Names the collection for assistive technology: the label of the list node this sliver
    /// publishes.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.collection_label.as_ref() == label {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.collection_label = label.cloned();
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Overrides the declared accessible member count independently of logical slots and
    /// residency. `None` declares an unknown total.
    pub fn set_semantic_set_size(
        &mut self,
        count: Option<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        let collection = SemanticsCollection::new(SemanticsCollectionKind::List, count);
        if self.collection == Some(collection) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.collection = Some(collection);
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Updates the known item count, which the next layout's walk hands the offset index. The
    /// answers of the items that stay are kept; an item added is asked in the next layout when
    /// the count is at most the eager limit, and when a layout reaches it otherwise. An item a
    /// smaller count removed is asked again when a larger one adds it back.
    pub fn set_item_count(&mut self, count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = count;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Animate children into new positions after the owner changes its roster (see
    /// [`Placement`]); `None` places them at once.
    pub fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.placement.set(placement)
    }

    /// The logical indices of pinned residents outside the band. Each is laid out after the
    /// band at its offset and its answer (one the index holds, or one asked once and kept
    /// beside the index), adds nothing to the geometry or the anchor, and is
    /// announced: semantics keeps it, and paint and hit testing do not reach it.
    pub fn set_pinned_indices(
        &mut self,
        pinned: &std::collections::BTreeSet<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.pinned.set(pinned)
    }

    /// Marks the answers stale when the dimensions changed and the delegate reads them, then
    /// records the dimensions this layout asks under.
    fn adopt_dimensions(&mut self, dimensions: ItemExtentDimensions) {
        let Some(previous) = self.dimensions else {
            self.dimensions = Some(dimensions);
            return;
        };
        if previous != dimensions {
            if self.delegate.depends_on_dimensions() {
                self.settlement.invalidate();
            }
            self.dimensions = Some(dimensions);
        }
    }

    /// Readies the answers through the settlement and returns the correction it owes alone, or
    /// walks the band, shows every child it positions and announces the pinned residents it
    /// lays out outside the band.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let dimensions = ItemExtentDimensions::of(&constraints);
        self.adopt_dimensions(dimensions);
        let delegate = Rc::clone(&self.delegate);
        let answers = ItemAnswers(&*delegate);
        self.virtualizer.set_count(self.item_count);
        let window = constraints_to_scroll_window(&constraints);
        // The point the viewport shows is taken before any answer changes, and kept until
        // this layout returns: one that fails leaves it for the next.
        self.settlement.begin(&self.virtualizer, window.offset);
        self.settlement
            .ask(&mut self.virtualizer, &answers, dimensions)?;
        if let Settled::Alone(correction) = self.settlement.settle(&self.virtualizer, window.offset)
        {
            return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
        }

        let mut requested = false;
        let extents = BandExtents::Authored(AuthoredExtents::new(
            &answers,
            dimensions,
            self.settlement.held(),
        ));
        // The walk measures its moves against the first item it shows, and returns them on its
        // geometry; the settlement's measure replaces that once a layout has shown the rows.
        let mut walk_moves = 0.0;
        let (mut geometry, cache_first, cache_last) = walk_virtualizer_band(
            &mut self.virtualizer,
            &mut self.logical_to_slot,
            &mut self.item_count,
            &mut walk_moves,
            &mut self.warned_unbounded,
            &constraints,
            ctx,
            &extents,
            // Absent strategy: a request the element tree services between layout passes of
            // this frame's fixpoint.
            &mut |logical_i, _dense_count, _box_constraints, ctx| {
                let outcome = ctx.request_child_build(logical_i);
                requested |= matches!(outcome, ChildLayout::Scheduled);
                outcome
            },
            &mut self.placed,
        )?;
        // A list a layout has shown returns what the walk moved the point the settlement took,
        // which is the list's end when the viewport is scrolled past it: the walk measures
        // nothing there. A list no layout has shown has no point, and keeps the first item
        // the walk shows in place.
        if self.settlement.has_shown() {
            let moved = self.settlement.moved(&self.virtualizer);
            geometry.scroll_offset_correction = (moved != 0.0).then_some(moved);
        }
        let sticky = self.sticky.as_deref().and_then(|rows| {
            rows.stuck(&self.virtualizer, &constraints)
                .map(|header| (rows, header))
        });
        // The stuck header's offset is the sticky rule's: it takes no part in placement,
        // and `BandParts` takes the placed children without it.
        if let Some((_, header)) = sticky {
            self.placed.retain(|child| child.logical != header);
        }
        if self.placement.is_active() {
            let settled = !requested && geometry.scroll_offset_correction.is_none();
            self.placement
                .place(&self.placed, settled, &constraints, |child, main, cross| {
                    ctx.position_child(
                        child.slot,
                        grid_child_paint_offset(&constraints, &geometry, main, child.extent, cross),
                    );
                });
        }
        let outside_band = self
            .pinned
            .indices()
            .iter()
            .copied()
            .filter(|index| !(cache_first..cache_last).contains(index));
        self.settlement
            .ask_pinned(&self.virtualizer, &answers, &dimensions, outside_band)?;
        let item_count = self.item_count;
        let settlement = &self.settlement;
        // The stuck header the band left is asked, or taken from the answers held, by the
        // walk's own rule; its moves are measured as the walk's are.
        let extents = BandExtents::Authored(AuthoredExtents::new(
            &answers,
            dimensions,
            settlement.held(),
        ));
        let mut sticky_moves = 0.0;
        let stuck = BandParts {
            constraints: &constraints,
            geometry: &geometry,
            band: cache_first..cache_last,
            placed: &self.placed,
            sticky,
        }
        .lay_out(
            &mut self.virtualizer,
            ctx,
            &mut pass,
            &self.pinned,
            |virtualizer, index| {
                (index < item_count).then(|| {
                    let layout_offset = virtualizer.offset_of(index);
                    let extent = settlement.pinned_extent(virtualizer, index);
                    PinnedPlace {
                        constraints: constraints.as_box_constraints(extent, extent, None),
                        layout_offset,
                        paint_offset: child_paint_offset(
                            &constraints,
                            &geometry,
                            layout_offset,
                            extent,
                        ),
                    }
                })
            },
            &extents,
            &mut sticky_moves,
        )?;
        if self.settlement.has_shown() {
            let moved = self.settlement.moved(&self.virtualizer);
            geometry.scroll_offset_correction = (moved != 0.0).then_some(moved);
        } else {
            add_correction(&mut geometry, sticky_moves);
        }
        self.kept_outside_band = stuck.kept_outside_band;
        ctx.emit_retain_band(cache_first, cache_last);
        // Nothing fails past this point: what the walk moved the point leaves on the geometry.
        self.settlement.close();
        Ok((
            geometry.with_max_scroll_obstruction(stuck.obstruction),
            pass,
        ))
    }
}

impl fmt::Debug for RenderSliverVariedExtentList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverVariedExtentList")
            .field("item_count", &self.item_count)
            .field("delegate", &self.delegate)
            .field("shown", &self.shown.shown_count())
            .finish_non_exhaustive()
    }
}

impl Inspect for RenderSliverVariedExtentList {
    fn kind(&self) -> &'static str {
        "RenderSliverVariedExtentList"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_count", &self.item_count);
    }
}

impl RenderSliver for RenderSliverVariedExtentList {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    /// What the last layout shows, the number of children it shows, whether its scroll extent
    /// is exact (every item answered), and the correction a layout that did not return left
    /// owed.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        out.field(
            "exact",
            &(self.virtualizer.measured_count() == self.virtualizer.len()),
        );
        out.field(
            "pending_correction",
            &self.settlement.moved(&self.virtualizer),
        )
        .unit(Unit::LogicalPx);
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        config.set_lazy_collection(self.collection.unwrap_or_else(|| {
            SemanticsCollection::new(SemanticsCollectionKind::List, Some(self.item_count))
        }));
        if let Some(label) = &self.collection_label {
            config.set_label(label.as_ref());
        }
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        self.kept_outside_band = None;
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown.commit(ctx.descendant_layout_failed(), laid_out)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.placement.attach(handle);
    }

    fn detach(&mut self) {
        self.placement.detach();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        self.shown.hit_test(ctx)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.publishes(child_slot)
    }

    fn describe_approximate_paint_clip(&self, child_slot: usize, _size: Size) -> Option<Rect> {
        self.shown.clip_of(child_slot)
    }
}
