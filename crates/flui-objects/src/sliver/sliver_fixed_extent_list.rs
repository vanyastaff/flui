//! `RenderSliverFixedExtentList` — lazily built Box children that all share one
//! main-axis extent.
//!
//! The fixed extent makes every offset a multiplication: the first and last
//! index of the window, the layout offset of any child, and the total scroll
//! extent are all index arithmetic, so the sliver never needs to measure a
//! child it has not built and never needs an estimate. That is the whole
//! reason this type exists beside [`RenderSliverList`](super::RenderSliverList),
//! whose extents are measured and virtualized.
//!
//! Children are built on demand, as the list's and the grid's are: the sliver
//! lays out the residents inside its window, names the absent ones it wants and
//! commits the window as the region it keeps (`flui_rendering::lazy`). The
//! element tree builds the named children and evicts the ones outside the
//! region; the sliver never disposes a child itself.
//!
//! # Mapping decisions
//!
//! The index math (first and last index for a scroll offset, layout offset of
//! an index, max scroll offset), the geometry (paint and cache extent from the
//! leading and trailing layout offsets, visual overflow from the last painted
//! index) and the empty / past-the-end arms follow directly from the fixed
//! extent. Design notes:
//!
//! - **No scroll-offset correction.** A viewport teleport when a *leading*
//!   child fails to build mid-layout is not needed: the sliver never builds
//!   mid-layout, so an absent index is one it wants and not a
//!   failure; a data source that shrinks is reported by the builder to the
//!   element tree, which clamps the item count, and the next pass reports the
//!   real extent and the viewport clamps its pixels. A non-monotone builder
//!   therefore truncates at its first `None`.
//! - **The precision tolerance.** Offsets are `f64`, so
//!   `PRECISION_ERROR_TOLERANCE` is `1e-10` px (ADR-0098): wide enough for the
//!   division's rounding, narrow enough that an edge `1e-4` px past a boundary
//!   reaches the next child.
//! - **An unbounded window is bounded here.** With an infinite
//!   `remaining_cache_extent` this sliver lays out to the end of the data for
//!   a real count (shrink-wrap materialises everything), but a `usize::MAX`
//!   "unknown" count is read as the sentinel
//!   it is and served as a small bounded window, exactly as the lazy grid does
//!   (`MAX_UNBOUNDED_WINDOW_CHILDREN`, `UNBOUNDED_SENTINEL_WINDOW`).
//! - **Non-finite scroll-window inputs never reach `as usize`.** Rust's
//!   float-to-int cast saturates on an infinite or NaN input
//!   (`+∞ → usize::MAX`, `NaN → 0`), which is worse operationally: a poisoned
//!   band can freeze the viewport without a crisp
//!   error. Index helpers and `window` reject `NaN` and `+∞` leading edges
//!   (and `NaN`/`−∞` trailing edges) with a `tracing::error!` and an empty
//!   window; `−∞` on the leading edge still clamps to `0` via `.max(0.0)`,
//!   matching a negative finite offset. Only a positive-infinite trailing
//!   cache extent keeps the intentional unbounded-window meaning. The grid
//!   applies the same leading/trailing policy. Cross-object ledger:
//!   [`ARCHITECTURE.md`](../../ARCHITECTURE.md) §Mapping decisions.

use std::ops::Range;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};

use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry, child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    lazy::{IndexBand, LazyDemand},
    parent_data::SliverMultiBoxAdaptorParentData,
    protocol::ChildLayout,
    traits::RenderSliver,
};

use super::announced_set::AnnouncedSet;
use super::item_effect::{ItemEffect, ItemEffects, ItemsLaidOut};
use super::key_slots::KeySlots;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::PlacedChild;
use super::sliver_grid::{MAX_UNBOUNDED_WINDOW_CHILDREN, UNBOUNDED_SENTINEL_WINDOW};
use crate::shown::{PartsBuilder, SliverParts};

/// How far a layout offset may miss an exact multiple of the item extent and
/// still count as that multiple, in pixels.
pub const PRECISION_ERROR_TOLERANCE: f64 = flui_foundation::geometry::PRECISION_ERROR_TOLERANCE;

/// A sliver that places lazily built Box children one after another along the
/// scroll axis, each with the same main-axis extent.
///
/// The element tree owns the children: the sliver names the absent indices its
/// window needs and keeps the window as its region. Layout of a child is a
/// tight constraint on the main axis (`item_extent`) and the sliver's cross
/// axis; its position is `index × item_extent`.
#[derive(Debug)]
pub struct RenderSliverFixedExtentList {
    item_extent: f64,
    item_count: usize,
    /// What the children are announced as.
    announced: AnnouncedSet,
    /// Logical index → dense slot of every attached child, rebuilt each pass
    /// from the children's parent data.
    slots: KeySlots<usize>,
    /// The children the last layout positioned in its window, shown, and the
    /// pinned residents it laid out outside it, announced. Paint, hit testing
    /// and the semantics visit read it.
    shown: SliverParts,
    /// The count the unbounded-window truncation last warned about, so the
    /// warning fires once per count rather than once per frame.
    warned_truncation_for: Option<usize>,
    /// The pinned residents outside the window (`set_pinned`).
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
    /// How an item is shown by its place in the viewport (`set_item_effect`).
    effects: ItemEffects,
}

impl Clone for RenderSliverFixedExtentList {
    fn clone(&self) -> Self {
        Self {
            item_extent: self.item_extent,
            item_count: self.item_count,
            announced: self.announced.clone(),
            slots: KeySlots::new(), // transient: reset each pass
            shown: self.shown.clone(),
            warned_truncation_for: self.warned_truncation_for,
            pinned: self.pinned.clone(),
            demand: LazyDemand::new(), // transient: stated by each pass
            effects: self.effects.clone(),
        }
    }
}

impl RenderSliverFixedExtentList {
    /// The indices of the pinned residents outside the window, ascending. Each is
    /// laid out after the window at `index × item_extent`, adds nothing to the
    /// geometry, and is announced: semantics keeps it, and paint and hit
    /// testing do not reach it.
    pub fn set_pinned(&mut self, indices: &[usize]) -> flui_rendering::RenderUpdateImpact {
        self.pinned.set(indices)
    }

    /// Shows each item through `effect`, or as it is laid out with `None` ([`ItemEffect`]). The
    /// pinned residents outside the window are shown without it.
    pub fn set_item_effect(
        &mut self,
        effect: Option<&Rc<dyn ItemEffect>>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.effects.set(effect)
    }

    /// What the last layout asked of the host that builds this sliver's children. It is the
    /// host's to read: a second reader takes the host's keys, and the next layout names them
    /// again.
    pub fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
        &mut self.demand
    }

    /// What the last layout asked of the host, to read: the region it keeps.
    #[must_use]
    pub const fn demand(&self) -> &LazyDemand<usize> {
        &self.demand
    }

    /// Names the collection for assistive technology: the label of the list
    /// or grid node this sliver publishes.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.announced.set_label(label)
    }

    /// Declares how many members the set of this sliver's children has, in place of the count of its
    /// items. `None` declares no set: the sliver has no node, and one above it says what the
    /// children are.
    pub fn set_semantic_set(
        &mut self,
        set: Option<flui_semantics::SetSize>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.announced.declare(set)
    }
    /// Creates a list of `item_count` children, each `item_extent` pixels along
    /// the main axis.
    ///
    /// # Panics
    ///
    /// Panics if `item_extent` is not finite or not greater than zero.
    #[inline]
    #[must_use]
    pub fn new(item_extent: f64, item_count: usize) -> Self {
        assert!(
            item_extent.is_finite() && item_extent > 0.0,
            "item_extent must be finite and greater than zero"
        );
        Self {
            item_extent,
            item_count,
            slots: KeySlots::new(),
            announced: AnnouncedSet::of_items(flui_semantics::SemanticsCollectionKind::List),
            shown: SliverParts::new(),
            warned_truncation_for: None,
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
            effects: ItemEffects::default(),
        }
    }

    /// The main-axis extent every child is laid out to.
    #[inline]
    #[must_use]
    pub const fn item_extent(&self) -> f64 {
        self.item_extent
    }

    /// Sets the per-child main-axis extent.
    ///
    /// # Panics
    ///
    /// Panics if `item_extent` is not finite or not greater than zero.
    #[inline]
    pub fn set_item_extent(&mut self, item_extent: f64) -> flui_rendering::RenderUpdateImpact {
        assert!(
            item_extent.is_finite() && item_extent > 0.0,
            "item_extent must be finite and greater than zero"
        );
        if self.item_extent == item_extent {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_extent = item_extent;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// The number of children the data source declares.
    #[inline]
    #[must_use]
    pub const fn item_count(&self) -> usize {
        self.item_count
    }

    /// Sets the declared child count. The element tree calls this when the
    /// builder declines an index below the count (the data source shrank).
    #[inline]
    pub fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == item_count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = item_count;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The first child index whose extent reaches `scroll_offset`.
    ///
    /// An offset within `PRECISION_ERROR_TOLERANCE` of an item boundary
    /// counts as that boundary, so accumulated rounding never pulls in the
    /// child that ends exactly there.
    ///
    /// # Non-finite offsets
    ///
    /// `NaN` and `+∞` are rejected: the helper returns `0` and emits a
    /// `tracing::error!`. Rust's `f64 as usize` would otherwise saturate `+∞`
    /// to [`usize::MAX`], which must never become an edge of the region or
    /// a key it wants. `−∞` is treated like any negative offset and
    /// selects index `0` without an error.
    #[must_use]
    pub fn min_child_index_for_scroll_offset(&self, scroll_offset: f64) -> usize {
        if is_poison_scroll_offset(scroll_offset) {
            tracing::error!(
                scroll_offset,
                item_extent = self.item_extent,
                render_object = "RenderSliverFixedExtentList",
                "min_child_index_for_scroll_offset rejected a NaN or +∞ scroll offset; \
                 returning 0 so index math cannot saturate to usize::MAX"
            );
            return 0;
        }
        if self.item_extent <= 0.0 {
            return 0;
        }
        let actual = scroll_offset / self.item_extent;
        let round = actual.round();
        let index = if ((actual - round) * self.item_extent).abs() < PRECISION_ERROR_TOLERANCE {
            round
        } else {
            actual.floor()
        };
        float_to_index(index)
    }

    /// The last child index that starts before `scroll_offset`: the child that
    /// starts exactly at the offset is not included.
    ///
    /// # Non-finite offsets
    ///
    /// Same contract as [`Self::min_child_index_for_scroll_offset`]: `NaN` /
    /// `+∞` return `0` with a `tracing::error!`; `−∞` selects index `0`.
    #[must_use]
    pub fn max_child_index_for_scroll_offset(&self, scroll_offset: f64) -> usize {
        if is_poison_scroll_offset(scroll_offset) {
            tracing::error!(
                scroll_offset,
                item_extent = self.item_extent,
                render_object = "RenderSliverFixedExtentList",
                "max_child_index_for_scroll_offset rejected a NaN or +∞ scroll offset; \
                 returning 0 so index math cannot saturate to usize::MAX"
            );
            return 0;
        }
        if self.item_extent <= 0.0 {
            return 0;
        }
        let actual = scroll_offset / self.item_extent - 1.0;
        let round = actual.round();
        let index = if ((actual - round) * self.item_extent).abs() < PRECISION_ERROR_TOLERANCE {
            round
        } else {
            actual.ceil()
        };
        float_to_index(index)
    }

    /// The layout offset of child `index`.
    #[inline]
    #[must_use]
    pub fn index_to_layout_offset(&self, index: usize) -> f64 {
        self.item_extent * index as f64
    }

    /// The scroll extent of `item_count` children.
    #[inline]
    #[must_use]
    pub fn compute_max_scroll_offset(&self, item_count: usize) -> f64 {
        self.item_extent * item_count as f64
    }

    /// The window `[first, last]` of logical indices the constraints ask for,
    /// and the count the reported extent covers, or `None` when the window
    /// starts past the last item or the leading edge is `NaN`/`+∞`.
    fn window(&mut self, constraints: &SliverConstraints) -> Option<(usize, usize, usize)> {
        let Some(cache_start) = finite_leading_cache_edge(constraints) else {
            tracing::error!(
                scroll_offset = constraints.scroll_offset,
                cache_origin = constraints.cache_origin,
                remaining_cache_extent = constraints.remaining_cache_extent,
                item_extent = self.item_extent,
                item_count = self.item_count,
                render_object = "RenderSliverFixedExtentList",
                "fixed-extent list received a NaN or +∞ leading cache/scroll edge; \
                 treating the window as empty so index math cannot saturate to usize::MAX"
            );
            return None;
        };
        let cache_end = cache_start + constraints.remaining_cache_extent;
        let first = self.min_child_index_for_scroll_offset(cache_start);
        let (last, effective_count) = if cache_end.is_finite() {
            let last = self
                .max_child_index_for_scroll_offset(cache_end)
                .min(self.item_count - 1);
            (last, self.item_count)
        } else if cache_end.is_infinite() && cache_end.is_sign_positive() {
            // Intentional unbounded trailing edge (shrink-wrap / unknown extent).
            if self.item_count > MAX_UNBOUNDED_WINDOW_CHILDREN {
                if self.warned_truncation_for != Some(self.item_count) {
                    self.warned_truncation_for = Some(self.item_count);
                    tracing::warn!(
                        item_count = self.item_count,
                        threshold = MAX_UNBOUNDED_WINDOW_CHILDREN,
                        window = UNBOUNDED_SENTINEL_WINDOW,
                        "fixed-extent list asked to fill an unbounded main axis declares \
                         more children than any real data source has; reading the count \
                         as an undefined-count stand-in and serving a small bounded window \
                         instead, so the committed extent is far short of the declared \
                         content"
                    );
                }
                (UNBOUNDED_SENTINEL_WINDOW - 1, UNBOUNDED_SENTINEL_WINDOW)
            } else {
                (self.item_count - 1, self.item_count)
            }
        } else {
            // NaN or −∞ trailing edge: not a meaningful unbounded window.
            tracing::error!(
                scroll_offset = constraints.scroll_offset,
                cache_origin = constraints.cache_origin,
                remaining_cache_extent = constraints.remaining_cache_extent,
                cache_end,
                item_extent = self.item_extent,
                item_count = self.item_count,
                render_object = "RenderSliverFixedExtentList",
                "fixed-extent list received a non-finite trailing cache edge that is not \
                 +∞; treating the window as empty so index math cannot saturate to usize::MAX"
            );
            return None;
        };
        (first <= last).then_some((first, last, effective_count))
    }

    /// The indices the paint window covers, of a window that ends with item `last`.
    fn shown_run(&self, constraints: &SliverConstraints, last: usize) -> Range<usize> {
        let start = self.min_child_index_for_scroll_offset(constraints.scroll_offset);
        let end = constraints.scroll_offset + constraints.remaining_paint_extent;
        if end.is_finite() {
            start
                ..self
                    .max_child_index_for_scroll_offset(end)
                    .saturating_add(1)
        } else {
            start..last.saturating_add(1)
        }
    }
}

/// Clamp a rounded index to `usize`: negative offsets (a cache origin above
/// the content) and any rounding below zero mean "the first child".
///
/// Non-finite values are a defensive second line: the public helpers and
/// [`RenderSliverFixedExtentList::window`] reject `NaN`/`+∞` first, but
/// `+∞ as usize` would otherwise silently become [`usize::MAX`].
fn float_to_index(index: f64) -> usize {
    if !index.is_finite() || index <= 0.0 {
        0
    } else {
        index as usize
    }
}

/// `NaN` or `+∞` — the values that must not reach float→index conversion.
///
/// `−∞` is intentionally excluded: like any negative offset it clamps to the
/// origin via `.max(0.0)` / [`float_to_index`].
#[inline]
fn is_poison_scroll_offset(value: f64) -> bool {
    value.is_nan() || (value.is_infinite() && value.is_sign_positive())
}

/// Leading edge of the cache-extended scroll window, or `None` when the sum
/// is `NaN` or `+∞`.
///
/// `−∞` and negative finites clamp to `0.0` — the pre-guard `.max(0.0)`
/// behaviour — so a pathological negative-infinite leading edge still lays
/// out from the origin instead of evicting the window. `NaN` is rejected
/// before `.max(0.0)` because Rust's `f64::max` would otherwise return `0.0`
/// and hide the contract violation.
fn finite_leading_cache_edge(constraints: &SliverConstraints) -> Option<f64> {
    let leading = constraints.scroll_offset + constraints.cache_origin;
    if is_poison_scroll_offset(leading) {
        return None;
    }
    Some(leading.max(0.0))
}

impl Inspect for RenderSliverFixedExtentList {
    fn kind(&self) -> &'static str {
        "RenderSliverFixedExtentList"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_extent", &self.item_extent)
            .unit(Unit::LogicalPx);
        out.field("item_count", &self.item_count);
    }
}

impl RenderSliverFixedExtentList {
    /// Where the pinned row `index` goes: its own place in the list, or nowhere past the end.
    fn pinned_place(
        &self,
        index: usize,
        constraints: &SliverConstraints,
        geometry: &SliverGeometry,
    ) -> Option<PinnedPlace> {
        (index < self.item_count).then(|| {
            let layout_offset = self.index_to_layout_offset(index);
            PinnedPlace {
                constraints: constraints.as_box_constraints(
                    self.item_extent,
                    self.item_extent,
                    None,
                ),
                layout_offset,
                paint_offset: child_paint_offset(
                    constraints,
                    geometry,
                    layout_offset,
                    self.item_extent,
                ),
            }
        })
    }

    /// Lays the window out, shows every child it positions and announces the
    /// pinned residents it lays out outside the window.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();

        if self.item_count == 0 {
            let demand = ctx.demand_pass(&mut self.demand);
            ctx.retain(demand, IndexBand::default());
            return Ok((SliverGeometry::ZERO, pass));
        }

        let Some((first, mut last, effective_count)) = self.window(&constraints) else {
            // The window starts past the last item (scrolled beyond the end,
            // or the source shrank under the viewport), or the leading /
            // trailing cache edge was non-finite: report the extent the count
            // implies and let the viewport clamp. A non-finite leading edge must never be
            // converted to an index — that path saturates at `usize::MAX`.
            let scroll_extent = self.compute_max_scroll_offset(effective_count_for_past_end(
                self.item_count,
                &constraints,
            ));
            let start = finite_leading_cache_edge(&constraints);
            let first = start.map_or(0, |start| self.min_child_index_for_scroll_offset(start));
            let demand = ctx.demand_pass(&mut self.demand);
            ctx.retain(demand, IndexBand::new(first..first));
            let geometry =
                SliverGeometry::new(scroll_extent, 0.0, 0.0).with_max_paint_extent(scroll_extent);
            // A pinned row stays laid out at its own place, however far the list is behind.
            if start.is_some() {
                self.pinned.lay_out(first..first, ctx, &mut pass, |index| {
                    self.pinned_place(index, &constraints, &geometry)
                })?;
            }
            return Ok((geometry, pass));
        };
        let shown = self.shown_run(&constraints, last);

        self.slots.rebuild(ctx);
        let item_extent = self.item_extent;
        let child_constraints = constraints.as_box_constraints(item_extent, item_extent, None);
        let mut effective_count = effective_count;
        let mut demand = ctx.demand_pass(&mut self.demand);
        for logical_index in first..=last {
            if let Some(slot) = self.slots.get(logical_index) {
                ctx.layout_box_child(slot, child_constraints)?;
                if let Some(pd) = ctx.child_parent_data_mut(slot) {
                    pd.layout_offset = item_extent * logical_index as f64;
                }
                continue;
            }
            match demand.want(logical_index) {
                ChildLayout::NoChild => {
                    // The data source ends here: the count follows so this
                    // pass already reports the real extent.
                    self.item_count = logical_index;
                    effective_count = effective_count.min(logical_index);
                    last = logical_index.saturating_sub(1);
                    break;
                }
                ChildLayout::Unwired => break,
                _ => {}
            }
        }
        if self.item_count == 0 || first > last {
            ctx.retain(demand, IndexBand::new(first..first));
            let scroll_extent = self.compute_max_scroll_offset(effective_count);
            return Ok((
                SliverGeometry::new(scroll_extent, 0.0, 0.0).with_max_paint_extent(scroll_extent),
                pass,
            ));
        }
        ctx.retain(demand, IndexBand::new(first..last + 1).showing(shown));

        let scroll_extent = self.compute_max_scroll_offset(effective_count);
        let leading_scroll_offset = self.index_to_layout_offset(first);
        let trailing_scroll_offset = self.index_to_layout_offset(last + 1);
        let paint_extent = self.calculate_paint_offset(
            &constraints,
            leading_scroll_offset,
            trailing_scroll_offset,
        );
        let cache_extent = self.calculate_cache_offset(
            &constraints,
            leading_scroll_offset,
            trailing_scroll_offset,
        );
        let target_end_for_paint = constraints.scroll_offset + constraints.remaining_paint_extent;
        let overflows_paint_window = target_end_for_paint.is_finite()
            && last >= self.max_child_index_for_scroll_offset(target_end_for_paint);
        let geometry = SliverGeometry::new(scroll_extent, paint_extent, 0.0)
            .with_max_paint_extent(scroll_extent)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(overflows_paint_window || constraints.scroll_offset > 0.0);

        let items = ItemsLaidOut {
            constraints: &constraints,
            geometry: &geometry,
            item_cross_extent: constraints.cross_axis_extent,
            placement: None,
        };
        for logical_index in first..=last {
            if let Some(slot) = self.slots.get(logical_index) {
                let main = self.index_to_layout_offset(logical_index);
                ctx.position_child(
                    slot,
                    child_paint_offset(&constraints, &geometry, main, item_extent),
                );
                let item = PlacedChild {
                    slot,
                    logical: logical_index,
                    main,
                    cross: 0.0,
                    extent: item_extent,
                };
                self.effects.show(&item, &items, ctx, &mut pass);
            }
        }
        pass.order_by_slot();

        self.pinned
            .lay_out(first..last + 1, ctx, &mut pass, |index| {
                self.pinned_place(index, &constraints, &geometry)
            })?;

        Ok((geometry, pass))
    }
}

impl RenderSliver for RenderSliverFixedExtentList {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    /// What the last layout shows: the number of children it shows.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        self.announced.describe(self.item_count, config);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown
            .commit(laid_out)
            .map(|geometry| self.effects.over(geometry))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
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

/// The count whose extent a past-the-end window reports: the declared count,
/// unless the window is unbounded and the count is the undefined-count
/// sentinel, in which case the same truncated window the in-band arm serves.
fn effective_count_for_past_end(item_count: usize, constraints: &SliverConstraints) -> usize {
    let Some(cache_start) = finite_leading_cache_edge(constraints) else {
        return item_count;
    };
    let cache_end = cache_start + constraints.remaining_cache_extent;
    if cache_end.is_infinite()
        && cache_end.is_sign_positive()
        && item_count > MAX_UNBOUNDED_WINDOW_CHILDREN
    {
        UNBOUNDED_SENTINEL_WINDOW
    } else {
        item_count
    }
}
