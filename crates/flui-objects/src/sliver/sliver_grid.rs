//! `RenderSliverGrid`: a lazily built two-dimensional grid sliver.
//!
//! # Design
//!
//! Combines the lazily built children of `RenderSliverList` with
//! **delegate-windowed geometry**: layout geometry (tile size, row count,
//! cross-axis column positions) comes from a [`SliverGridDelegate`], while
//! child construction and eviction are owned by the element tree (ADR-0053).
//!
//! Because the delegate makes scroll extent deterministic
//! (`compute_max_scroll_offset`), no virtualizer or estimate is needed.  The
//! visible+cache window is computed directly from the delegate's grid layout.
//!
//! **Parent-data type is `SliverMultiBoxAdaptorParentData`** (not a
//! grid-specific type) to route through the lazy-build backend, which
//! hardcodes that seed type.  The cross-axis offset is recomputed from the
//! delegate each pass; storing it in parent data is not load-bearing (paint
//! and hit-test read from `RenderState.offset`, not from parent data).
//!
//! ## Unbounded main axis + undefined item count
//!
//! An infinite window end (a shrink-wrapping viewport in an unbounded parent)
//! means "no upper bound", which could be served by looping until the
//! builder returns nothing. That loop would call the builder mid-layout; this
//! render object cannot: it names the children it wants, which the element tree builds
//! before a later pass, so it has no way to discover the builder's end within the
//! frame that must commit a size. A count past
//! [`MAX_UNBOUNDED_WINDOW_CHILDREN`] is therefore read as that sentinel and
//! served a small bounded window ([`UNBOUNDED_SENTINEL_WINDOW`]) instead,
//! reporting the extent it actually covers rather than the declared one and
//! logging the shortfall once. The threshold separates a sentinel from a
//! length, not a large grid from a small one: every count at or below it lays
//! out in full, and it is set above every count that can render at all.
//!
//! ## Non-finite scroll-window edges
//!
//! `NaN` / `+∞` leading edges and `NaN` / `−∞` trailing edges are rejected
//! before float→index conversion can saturate to `usize::MAX`. Shared
//! policy with `RenderSliverFixedExtentList`; ledger entry in
//! [`ARCHITECTURE.md`](../../ARCHITECTURE.md) §Mapping decisions.
//!
//! # Lifecycle
//!
//! The owning multi-box-adaptor element builds the tiles the grid's demand
//! names, through its `ChildManager`. A standalone render tree must provide
//! children or read [`RenderSliverGrid::demand_mut`] itself;
//! the render object never constructs views during layout.

use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};

use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry, grid_child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    delegates::{SliverGridDelegate, SliverGridLayout},
    lazy::{IndexBand, LazyDemand, MAX_ABSENT_KEYS, MAX_BUILT_PER_SERVICE},
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    protocol::ChildLayout,
    traits::RenderSliver,
};

use super::announced_set::AnnouncedSet;
use super::item_effect::{ItemEffect, ItemEffects, ItemsLaidOut};
use super::key_slots::KeySlots;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::{PlacedChild, Placement, PlacementTrack};
use crate::shown::{PartsBuilder, SliverParts};

// ============================================================================
// RENDER OBJECT
// ============================================================================

/// The count above which a declared `item_count` is read as an undefined-count
/// stand-in rather than a real data-source length, when the window end is
/// unbounded.
///
/// This separates a sentinel from a length. It is deliberately NOT a "large
/// grids are too slow" budget: every count at or below it is laid out in full,
/// however large. The hazard it guards is specific — with no finite window end
/// the layout walks `first..=last` in a single pass, so a declared
/// `usize::MAX` (the conventional stand-in for an undefined item count)
/// would name ~2^64 tiles before the frame could
/// return.
///
/// The value sits above every count that can render at all. Measured on the
/// headless host with a 4-column shrink-wrapped grid: 10 001 items settle in
/// ~0.3 s, 40 000 in ~1.5 s, 160 000 in ~10 s — a grid an order of magnitude
/// past that is already unusable for reasons this constant has no part in,
/// while `usize::MAX` is thirteen orders of magnitude beyond it.
pub(super) const MAX_UNBOUNDED_WINDOW_CHILDREN: usize = 1_000_000;

/// How many children the sentinel case actually lays out.
///
/// Deliberately a SEPARATE number from [`MAX_UNBOUNDED_WINDOW_CHILDREN`], since
/// conflating the two is a bug. The threshold has to be high, since no
/// genuine data-source length may fall past it; the window served once it
/// trips has to be small, because layout runs EVERY FRAME. Serving a
/// threshold-sized window meant wanting a million tiles per frame
/// — survivable once, an out-of-memory kill after a few, which is how this
/// was found.
///
/// There is no correct extent for "infinite content in an infinitely tall
/// box", so the requirements that remain are that the answer be bounded,
/// stable across frames, and large enough to fill any viewport it is asked to
/// fill. A thousand tiles clears the last by a wide margin, and it converges:
/// one service builds them and every later frame finds them resident.
pub(super) const UNBOUNDED_SENTINEL_WINDOW: usize = 1_000;

// One service of a host builds the window an undefined count gets whole, and a demand holds
// every tile of the largest window a real count lays out.
const _: () = assert!(UNBOUNDED_SENTINEL_WINDOW <= MAX_BUILT_PER_SERVICE);
const _: () = assert!(MAX_UNBOUNDED_WINDOW_CHILDREN <= MAX_ABSENT_KEYS);

/// Classification of the cache-extended scroll window before any float→index
/// conversion. Shared policy with `RenderSliverFixedExtentList` — see
/// [`ARCHITECTURE.md`](../../ARCHITECTURE.md) §Mapping decisions.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CacheWindow {
    /// `NaN` or `+∞` leading edge: an empty band.
    PoisonLeading,
    /// Finite leading and trailing edges.
    Bounded { cache_start: f64, cache_end: f64 },
    /// Finite leading, intentional `+∞` trailing (shrink-wrap / unbounded).
    UnboundedTrailing { cache_start: f64 },
    /// Finite leading, but `NaN` / `−∞` trailing — not an unbounded window.
    PoisonTrailing { cache_start: f64 },
}

/// Classify the cache-extended window without converting floats to indices.
fn classify_cache_window(constraints: &SliverConstraints) -> CacheWindow {
    let leading = constraints.scroll_offset + constraints.cache_origin;
    if leading.is_nan() || (leading.is_infinite() && leading.is_sign_positive()) {
        return CacheWindow::PoisonLeading;
    }
    let cache_start = leading.max(0.0);
    let cache_end = cache_start + constraints.remaining_cache_extent;
    if cache_end.is_finite() {
        CacheWindow::Bounded {
            cache_start,
            cache_end,
        }
    } else if cache_end.is_infinite() && cache_end.is_sign_positive() {
        CacheWindow::UnboundedTrailing { cache_start }
    } else {
        CacheWindow::PoisonTrailing { cache_start }
    }
}

/// Where the pinned tile `index` goes: its own cell, row and column.
fn pinned_place(
    index: usize,
    tile_layout: &SliverGridLayout,
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
) -> PinnedPlace {
    let extent = tile_layout.child_main_axis_extent;
    let layout_offset = tile_layout.scroll_offset_of_child(index);
    let cross = tile_layout.cross_axis_offset_of_child(index);
    PinnedPlace {
        constraints: constraints.as_box_constraints(
            extent,
            extent,
            Some(tile_layout.child_cross_axis_extent),
        ),
        layout_offset,
        paint_offset: grid_child_paint_offset(constraints, geometry, layout_offset, extent, cross),
    }
}

/// The indices of the tiles the paint window covers, of a window that ends with tile `last`.
fn shown_run(
    tile_layout: &SliverGridLayout,
    constraints: &SliverConstraints,
    last: usize,
) -> Range<usize> {
    let start = tile_layout.min_child_index_for_scroll_offset(constraints.scroll_offset);
    let end = constraints.scroll_offset + constraints.remaining_paint_extent;
    if end.is_finite() {
        start
            ..tile_layout
                .max_child_index_for_scroll_offset(end)
                .saturating_add(1)
    } else {
        start..last.saturating_add(1)
    }
}

/// Geometry returned on a poisonous window: extent from the declared count,
/// matching `max_paint_extent`, zero paint otherwise.
fn poison_window_geometry(tile_layout: &SliverGridLayout, item_count: usize) -> SliverGeometry {
    let scroll_extent = tile_layout.compute_max_scroll_offset(item_count);
    SliverGeometry::new(scroll_extent, 0.0, 0.0).with_max_paint_extent(scroll_extent)
}

/// A lazily built two-dimensional grid sliver.
///
/// Layout geometry is delegated to a [`SliverGridDelegate`]; children are
/// built by the element tree's `ChildManager` from the demand each layout
/// states ([`demand_mut`](Self::demand_mut)).
///
/// # Construction
///
/// ```
/// use flui_objects::RenderSliverGrid;
/// use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
///
/// let grid = RenderSliverGrid::new(SliverGridDelegateWithFixedCrossAxisCount::new(2), 50);
/// assert_eq!(grid.item_count(), 50);
/// ```
pub struct RenderSliverGrid {
    /// Grid layout delegate — controls tile sizes and cross-axis count.
    grid_delegate: Rc<dyn SliverGridDelegate>,
    /// Total known item count.
    item_count: usize,
    /// What the children are announced as.
    announced: AnnouncedSet,
    /// Logical-index → dense-slot map rebuilt each pass from parent-data.
    /// Kept as a field to reuse its buffer across passes.
    slots: KeySlots<usize>,
    /// The tiles the last layout positioned in its window, shown, and the
    /// pinned residents it laid out outside it, announced. Paint, hit testing
    /// and the semantics visit read it.
    shown: SliverParts,
    /// The `item_count` the unbounded-window truncation warning has already
    /// been emitted for, if any.
    ///
    /// Layout runs every frame, so an ungated warning there would repeat at
    /// frame rate for a misconfiguration that is static — the same
    /// once-per-misconfiguration frequency `flui_painting`'s decoration
    /// warnings take, scoped per render object rather than per process so two
    /// misconfigured grids each report, and so a count that CHANGES to another
    /// over-cap value reports again.
    warned_truncation_for: Option<usize>,
    /// Animates the tiles of an animated grid into their new cells.
    placement: PlacementTrack,
    /// The tiles the last pass positioned. Kept to reuse the allocation.
    placed_children: Vec<PlacedChild>,
    /// The pinned residents outside the window (`set_pinned`).
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
    /// How an item is shown by its place in the viewport (`set_item_effect`).
    effects: ItemEffects,
}

impl RenderSliverGrid {
    /// The indices of the pinned residents outside the window, ascending. Each is
    /// laid out after the window in its own cell, adds nothing to the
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
    /// Creates a new lazy grid sliver driven by `grid_delegate` over
    /// `item_count` items.
    #[must_use]
    pub fn new(grid_delegate: impl SliverGridDelegate + 'static, item_count: usize) -> Self {
        Self::with_shared_delegate(Rc::new(grid_delegate), item_count)
    }

    /// [`Self::new`] over a delegate its view already shares, so a later
    /// [`set_grid_delegate`](Self::set_grid_delegate) with the same handle
    /// keeps its identity.
    #[must_use]
    pub fn with_shared_delegate(
        grid_delegate: Rc<dyn SliverGridDelegate>,
        item_count: usize,
    ) -> Self {
        Self {
            grid_delegate,
            item_count,
            slots: KeySlots::new(),
            announced: AnnouncedSet::of_items(flui_semantics::SemanticsCollectionKind::Grid),
            shown: SliverParts::new(),
            warned_truncation_for: None,
            placement: PlacementTrack::default(),
            placed_children: Vec::new(),
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
            effects: ItemEffects::default(),
        }
    }

    /// Updates the known item count.  Call when the data source length changes.
    pub fn set_item_count(&mut self, count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.item_count == count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.item_count = count;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Current effective item count used for delegate scroll extent.
    #[inline]
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Replaces the grid delegate. A concrete delegate type change always
    /// requires layout; otherwise `should_relayout` is authoritative.
    pub fn set_grid_delegate(
        &mut self,
        new_delegate: Rc<dyn SliverGridDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        let type_changed =
            !crate::dynamic_type::same_concrete_type(&*new_delegate, &*self.grid_delegate);
        let impact = if type_changed || new_delegate.should_relayout(&*self.grid_delegate) {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        };
        self.grid_delegate = new_delegate;
        impact
    }

    /// Returns the current grid delegate.
    #[must_use]
    pub fn grid_delegate(&self) -> &dyn SliverGridDelegate {
        &*self.grid_delegate
    }

    /// Animate tiles into new cells after the owner changes its roster (see
    /// [`Placement`]); `None` places them at once.
    pub fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.placement.set(placement)
    }
}

impl fmt::Debug for RenderSliverGrid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSliverGrid")
            .field("item_count", &self.item_count)
            .field("shown", &self.shown.shown_count())
            .field("grid_delegate", &self.grid_delegate)
            .finish_non_exhaustive()
    }
}

impl Clone for RenderSliverGrid {
    fn clone(&self) -> Self {
        Self {
            announced: self.announced.clone(),
            grid_delegate: self.grid_delegate.clone(),
            item_count: self.item_count,
            slots: KeySlots::new(), // transient: reset each pass
            shown: self.shown.clone(),
            // Carried, not reset: it tracks a configuration, so a clone that
            // dropped it would re-report the same misconfiguration.
            warned_truncation_for: self.warned_truncation_for,
            placement: self.placement.clone(),
            placed_children: Vec::new(),
            pinned: self.pinned.clone(),
            demand: LazyDemand::new(), // transient: stated by each pass
            effects: self.effects.clone(),
        }
    }
}

impl Inspect for RenderSliverGrid {
    fn kind(&self) -> &'static str {
        "RenderSliverGrid"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("item_count", &self.item_count);
    }
}

// ============================================================================
// RenderSliver impl
// ============================================================================

impl RenderSliverGrid {
    /// Lays the window out, shows every tile it positions and announces the
    /// pinned residents it lays out outside the window.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();

        // ── 1. Empty grid ─────────────────────────────────────────────────────
        if self.item_count == 0 {
            let demand = ctx.demand_pass(&mut self.demand);
            ctx.retain(demand, IndexBand::default());
            return Ok((SliverGeometry::ZERO, pass));
        }

        // ── 2. Grid layout from delegate ──────────────────────────────────────
        let tile_layout = self.grid_delegate.layout(constraints);

        // Cache-extended viewport window — classify before any float→index
        // conversion so NaN/+∞ cannot saturate at usize::MAX. Policy ledger:
        // `ARCHITECTURE.md` §Mapping decisions.
        let cache_window = classify_cache_window(&constraints);
        let (cache_start_offset, last_in_window, effective_item_count) = match cache_window {
            CacheWindow::PoisonLeading => {
                tracing::error!(
                    scroll_offset = constraints.scroll_offset,
                    cache_origin = constraints.cache_origin,
                    item_count = self.item_count,
                    render_object = "RenderSliverGrid",
                    "lazy grid received a NaN or +∞ leading cache/scroll edge; \
                 keeping no tile so index math cannot saturate to usize::MAX"
                );
                let demand = ctx.demand_pass(&mut self.demand);
                ctx.retain(demand, IndexBand::default());
                return Ok((poison_window_geometry(&tile_layout, self.item_count), pass));
            }
            CacheWindow::PoisonTrailing { .. } => {
                tracing::error!(
                    scroll_offset = constraints.scroll_offset,
                    cache_origin = constraints.cache_origin,
                    remaining_cache_extent = constraints.remaining_cache_extent,
                    item_count = self.item_count,
                    render_object = "RenderSliverGrid",
                    "lazy grid received a non-finite trailing cache edge that is not \
                 +∞; keeping no tile so index math cannot saturate to usize::MAX"
                );
                let demand = ctx.demand_pass(&mut self.demand);
                ctx.retain(demand, IndexBand::default());
                return Ok((poison_window_geometry(&tile_layout, self.item_count), pass));
            }
            CacheWindow::Bounded {
                cache_start,
                cache_end,
            } => {
                let last = tile_layout
                    .max_child_index_for_scroll_offset(cache_end)
                    .min(self.item_count - 1);
                (cache_start, last, self.item_count)
            }
            CacheWindow::UnboundedTrailing { cache_start } => {
                // An infinite window end means "no upper bound" and must not
                // reach the delegate: it divides infinity by the stride,
                // saturates the `f64 as usize` cast at `usize::MAX`, and
                // overflows the index product. A shrink-wrapped
                // `GridView::builder` under an unbounded parent hands down
                // exactly that window.
                //
                // Falling back to every child needs an extra bound here,
                // because `item_count` is whatever the caller declared rather
                // than a count of mounted children, and `usize::MAX` is the
                // conventional stand-in for an undefined item count. The
                // loop below is synchronous, so an
                // unbounded count would name ~2^64 tiles in a
                // single frame.
                //
                // [`MAX_UNBOUNDED_WINDOW_CHILDREN`] bounds that, and it draws
                // its line between a declared length and a sentinel rather
                // than between a large grid and a small one: a finite count
                // at or below it is laid out in full, and the constant is set
                // above every count that can render at all. Past it the tree
                // is asking for infinite content in an infinitely tall box,
                // which a loop until the builder returns nothing would never
                // finish serving for a builder that never does.
                //
                // Truncating also has to move the reported scroll extent with
                // it. `item_count` normally drives that extent so a bounded
                // viewport can scroll through content it has not built yet —
                // correct there, and left alone. But under an unbounded main
                // axis the shrink-wrapping viewport *sizes itself* to that
                // extent, and declaring content this frame never laid out
                // would commit a box no child of it fills. So a truncated
                // window reports the extent it actually covers.
                if self.item_count > MAX_UNBOUNDED_WINDOW_CHILDREN {
                    if self.warned_truncation_for != Some(self.item_count) {
                        self.warned_truncation_for = Some(self.item_count);
                        tracing::warn!(
                            item_count = self.item_count,
                            threshold = MAX_UNBOUNDED_WINDOW_CHILDREN,
                            window = UNBOUNDED_SENTINEL_WINDOW,
                            "lazy grid asked to fill an unbounded main axis declares \
                         more children than any real data source has; reading the \
                         count as an undefined-count stand-in and serving a small \
                         bounded window instead, so the committed extent is far \
                         short of the declared content"
                        );
                    }
                    (
                        cache_start,
                        UNBOUNDED_SENTINEL_WINDOW - 1,
                        UNBOUNDED_SENTINEL_WINDOW,
                    )
                } else {
                    (cache_start, self.item_count - 1, self.item_count)
                }
            }
        };

        let first_in_window = tile_layout.min_child_index_for_scroll_offset(cache_start_offset);

        // Guard: window is entirely past the last item (e.g. scrolled to end).
        if first_in_window > last_in_window {
            let scroll_extent = tile_layout.compute_max_scroll_offset(effective_item_count);
            // An empty region tells the element tree to evict every tile nothing holds.
            let demand = ctx.demand_pass(&mut self.demand);
            ctx.retain(demand, IndexBand::new(first_in_window..first_in_window));
            let geometry =
                SliverGeometry::new(scroll_extent, 0.0, 0.0).with_max_paint_extent(scroll_extent);
            // A pinned tile stays laid out in its own cell, however far the grid is behind.
            self.pinned
                .lay_out(first_in_window..first_in_window, ctx, &mut pass, |index| {
                    (index < effective_item_count)
                        .then(|| pinned_place(index, &tile_layout, &constraints, &geometry))
                })?;
            return Ok((geometry, pass));
        }

        // ── 4. The index → dense-slot table from parent data ──────────────────
        self.slots.rebuild(ctx);

        // ── 5. Tight tile box constraints ────────────────────────────────────
        // All tiles are constrained tightly by the delegate — they do not
        // choose their own size.
        let tile_constraints = constraints.as_box_constraints(
            tile_layout.child_main_axis_extent,
            tile_layout.child_main_axis_extent,
            Some(tile_layout.child_cross_axis_extent),
        );

        // ── 6. Layout pass: resident → re-layout; absent → wanted ─────────────
        // This render object carries no owned child-source factory — the
        // element tree owns construction.
        let mut requested = false;
        let mut demand = ctx.demand_pass(&mut self.demand);
        for logical_index in first_in_window..=last_in_window {
            if let Some(slot) = self.slots.get(logical_index) {
                ctx.layout_box_child(slot, tile_constraints)?;
            } else {
                // Absent. The element tree's
                // `SliverAdaptorManager<RenderSliverGrid>::service` builds it between
                // layout passes of this frame's fixpoint.
                requested |= matches!(demand.want(logical_index), ChildLayout::Scheduled);
            }
        }

        // Committed before a pinned tile can fail, and after every tile of the
        // window was laid out: a window that failed keeps the last region.
        ctx.retain(
            demand,
            IndexBand::new(first_in_window..last_in_window + 1).showing(shown_run(
                &tile_layout,
                &constraints,
                last_in_window,
            )),
        );

        // ── 7. Deterministic scroll extent ────────────────────────────────────
        // Unlike a list, the delegate gives exact extent from item_count — no
        // virtualizer or estimate needed.
        let scroll_extent = tile_layout.compute_max_scroll_offset(effective_item_count);

        // ── 8. Paint geometry ──────────────────────────────────────────────────
        let leading_row_offset = tile_layout.scroll_offset_of_child(first_in_window);
        let trailing_row_offset =
            tile_layout.scroll_offset_of_child(last_in_window) + tile_layout.child_main_axis_extent;

        // `from` clamps to the viewport start so partial leading rows don't
        // drive paint_extent negative (`min(scroll_offset, leading)`).
        let paint_start = constraints.scroll_offset.min(leading_row_offset);
        let paint_extent =
            self.calculate_paint_offset(&constraints, paint_start, trailing_row_offset);
        let cache_extent =
            self.calculate_cache_offset(&constraints, leading_row_offset, trailing_row_offset);

        let geometry = SliverGeometry::new(scroll_extent, paint_extent, 0.0)
            .with_max_paint_extent(scroll_extent)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(
                scroll_extent > paint_extent
                    || constraints.scroll_offset > 0.0
                    || constraints.overlap != 0.0,
            );

        // ── 9. Position the resident tiles, then show them ───────────────────
        // Use the `slots` map from step 4; no new arena children are
        // added during a layout pass (the element tree inserts
        // them between passes).
        self.placed_children.clear();
        for logical_index in first_in_window..=last_in_window {
            if let Some(slot) = self.slots.get(logical_index) {
                let tile_scroll_offset = tile_layout.scroll_offset_of_child(logical_index);
                let tile_cross_offset = tile_layout.cross_axis_offset_of_child(logical_index);
                self.placed_children.push(PlacedChild {
                    slot,
                    logical: logical_index,
                    main: tile_scroll_offset,
                    cross: tile_cross_offset,
                    extent: tile_layout.child_main_axis_extent,
                });

                ctx.position_child(
                    slot,
                    grid_child_paint_offset(
                        &constraints,
                        &geometry,
                        tile_scroll_offset,
                        tile_layout.child_main_axis_extent,
                        tile_cross_offset,
                    ),
                );

                if let Some(pd) = ctx.child_parent_data_mut(slot) {
                    pd.layout_offset = tile_scroll_offset;
                }
            }
        }

        if self.placement.is_active() {
            self.placement.place(
                &self.placed_children,
                !requested,
                &constraints,
                |tile, main, cross| {
                    ctx.position_child(
                        tile.slot,
                        grid_child_paint_offset(&constraints, &geometry, main, tile.extent, cross),
                    );
                },
            );
        }

        let items = ItemsLaidOut {
            constraints: &constraints,
            geometry: &geometry,
            item_cross_extent: tile_layout.child_cross_axis_extent,
            placement: Some(&self.placement),
        };
        for tile in &self.placed_children {
            self.effects.show(tile, &items, ctx, &mut pass);
        }
        pass.order_by_slot();

        // Pinned tiles go to their own cell, row and column, after the window.
        self.pinned.lay_out(
            first_in_window..last_in_window + 1,
            ctx,
            &mut pass,
            |index| {
                (index < effective_item_count)
                    .then(|| pinned_place(index, &tile_layout, &constraints, &geometry))
            },
        )?;

        Ok((geometry, pass))
    }
}

impl RenderSliver for RenderSliverGrid {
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

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.placement.attach(handle);
    }

    fn detach(&mut self) {
        self.placement.detach();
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

// ============================================================================
// UNIT TESTS
// ============================================================================
