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
//! - A known count of at most [`EAGER_EXTENT_LIMIT`](crate::EAGER_EXTENT_LIMIT): every item not yet answered, so all of
//!   them in the first layout and after an invalidation. The scroll extent is exact from that
//!   layout on, so a scrollbar's thumb stays put and a jump to an offset lands exactly.
//! - A count above the limit, or an unknown or endless one (`usize::MAX`): the items its band
//!   reaches. The rest are estimated at the mean of the band's answers, the scroll extent is
//!   provisional until every item is asked, and an answer above the first visible item that
//!   differs from its estimate is returned as a scroll-offset correction, so the visible items
//!   keep their place. The band spans at most a thousand items, so a run of zero extents
//!   builds a bounded window.
//!
//! # Every writer of the offset index
//!
//! - **The walk's `set_count`** at the start of each pass repeats the count the lazy element
//!   last told [`set_item_count`](RenderSliverVariedExtentList::set_item_count), the count's
//!   one source. An index whose builder answers no child truncates the count there, and the
//!   count the element reports next is the truth.
//! - **An answer** is stored with `set_measured` the first time the walk reaches its index (or
//!   the eager pass asks it), against the walk's anchor.
//! - **The first visible item** is stored again each pass at its stored extent, which changes
//!   no extent and hands the walk's anchor to the index.
//! - **The adaptive estimate** re-hints only the items not yet asked.
//! - **An invalidation** (a delegate whose `should_relayout` answers true, one of another type,
//!   or new dimensions while the delegate reads them) forgets every answer. The change it makes
//!   to the anchored item's offset is returned alone, as the correction of a pass that does
//!   nothing else, before the next walk queries; that walk asks again against the same anchor,
//!   so the first visible item keeps its place across a resize.
//!
//! Extents known only by laying an item out are `RenderSliverList`'s.

use std::collections::BTreeMap;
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

use super::item_extent::{ItemExtentDelegate, ItemExtentDimensions};
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::{Placed, Placement, PlacementTrack};
use super::virtualized_band::{AuthoredExtents, BandExtents, stored_extent, walk_virtualizer_band};
use crate::shown::{PartsBuilder, SliverParts};

/// The extent an item not yet asked is estimated at before the band has an answer to adapt
/// to, in logical pixels. The walk replaces it with the mean of the band's answers in the
/// first layout, so it decides only how many items that layout's first query covers.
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
///         if index % 2 == 0 { 40.0 } else { 80.0 }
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
/// let list = RenderSliverVariedExtentList::new(Alternating, 1_000);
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
    logical_to_slot: BTreeMap<usize, usize>,
    /// The walk's anchor correction not yet returned to the viewport.
    pending_correction: f64,
    /// The change an invalidation made to the anchored item's offset, returned alone by the
    /// next layout before its walk queries.
    invalidation_correction: f64,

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
}

impl RenderSliverVariedExtentList {
    /// A list of `item_count` items whose extents `delegate` gives.
    #[must_use]
    pub fn new(delegate: impl ItemExtentDelegate, item_count: usize) -> Self {
        Self::with_shared_delegate(Rc::new(delegate), item_count)
    }

    /// [`Self::new`] over a delegate its view shares across rebuilds.
    #[must_use]
    pub fn with_shared_delegate(delegate: Rc<dyn ItemExtentDelegate>, item_count: usize) -> Self {
        Self {
            item_count,
            collection: None,
            collection_label: None,
            delegate,
            dimensions: None,
            virtualizer: Virtualizer::new(item_count, FIRST_ESTIMATE),
            logical_to_slot: BTreeMap::new(),
            pending_correction: 0.0,
            invalidation_correction: 0.0,
            shown: SliverParts::new(),
            warned_unbounded: None,
            placement: PlacementTrack::default(),
            placed: Vec::new(),
            pinned: PinnedChildren::default(),
        }
    }

    /// The known item count (the data source's length as last told).
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// The delegate that gives each item its extent.
    #[must_use]
    pub fn delegate(&self) -> &dyn ItemExtentDelegate {
        &*self.delegate
    }

    /// Replaces the delegate. Every answer is forgotten and asked again when the new delegate
    /// is of another type or its `should_relayout` answers true; otherwise the stored answers
    /// stand and nothing is laid out again.
    pub fn set_delegate(
        &mut self,
        delegate: Rc<dyn ItemExtentDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        let replaced = !crate::dynamic_type::same_concrete_type(&*delegate, &*self.delegate)
            || delegate.should_relayout(&*self.delegate);
        // The old delegate's `Drop` is user code: it runs once the list's state is committed.
        let old = std::mem::replace(&mut self.delegate, delegate);
        let impact = if replaced {
            self.forget_answers();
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

    /// Updates the known item count. The answers of the items that stay are kept; an item
    /// added is asked when a layout reaches it.
    pub fn set_item_count(&mut self, count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = count;
        self.virtualizer.set_count(count);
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
    /// band at its stored extent and offset (its estimate when it was never asked, since a
    /// pinned item is not asked for), adds nothing to the geometry or the anchor, and is
    /// announced: semantics keeps it, and paint and hit testing do not reach it.
    pub fn set_pinned_indices(
        &mut self,
        pinned: &std::collections::BTreeSet<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.pinned.set(pinned)
    }

    /// Forgets every answer. The anchored item, the first visible one of the last layout,
    /// moves from its offset under the old answers to its offset under the estimates; that
    /// change is held for the next layout to return before it asks again.
    fn forget_answers(&mut self) {
        let (anchor, _) = self.virtualizer.anchor_item();
        let before = (anchor < self.virtualizer.len()).then(|| self.virtualizer.offset_of(anchor));
        self.virtualizer.invalidate_from(0);
        if let Some(before) = before {
            self.invalidation_correction += self.virtualizer.offset_of(anchor) - before;
        }
    }

    /// Forgets the answers when the dimensions changed and the delegate reads them, then
    /// records the dimensions this layout asks under.
    fn adopt_dimensions(&mut self, dimensions: ItemExtentDimensions) {
        let Some(previous) = self.dimensions else {
            self.dimensions = Some(dimensions);
            return;
        };
        if previous != dimensions {
            if self.delegate.depends_on_dimensions() {
                self.forget_answers();
            }
            self.dimensions = Some(dimensions);
        }
    }

    /// Returns a pending invalidation's correction alone, or walks the band, shows every child
    /// it positions and announces the pinned residents it lays out outside the band.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let dimensions = ItemExtentDimensions::of(&constraints);
        self.adopt_dimensions(dimensions);
        if self.invalidation_correction != 0.0 {
            let correction = std::mem::take(&mut self.invalidation_correction);
            return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
        }

        let mut requested = false;
        let delegate = Rc::clone(&self.delegate);
        let extents = BandExtents::Authored(AuthoredExtents::new(&*delegate, dimensions));
        let (geometry, cache_first, cache_last) = walk_virtualizer_band(
            &mut self.virtualizer,
            &mut self.logical_to_slot,
            &mut self.item_count,
            &mut self.pending_correction,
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
        for child in &self.placed {
            pass.show(child.slot, None);
        }
        let item_count = self.item_count;
        let virtualizer = &self.virtualizer;
        self.pinned
            .lay_out(cache_first..cache_last, ctx, &mut pass, |index| {
                (index < item_count).then(|| {
                    let layout_offset = virtualizer.offset_of(index);
                    let extent = stored_extent(virtualizer, index);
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
            })?;
        ctx.emit_retain_band(cache_first, cache_last);
        Ok((geometry, pass))
    }
}

impl fmt::Debug for RenderSliverVariedExtentList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverVariedExtentList")
            .field("item_count", &self.item_count)
            .field("delegate", &self.delegate)
            .field("shown", &self.shown.shown_count())
            .field("pending_correction", &self.pending_correction)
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
    /// is exact (every item answered), and the anchor correction it holds for the next pass.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        out.field(
            "exact",
            &(self.virtualizer.measured_count() == self.virtualizer.len()),
        );
        out.field("pending_correction", &self.pending_correction)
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
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown.commit(laid_out)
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
