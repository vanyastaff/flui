//! `RenderSliverGrid` — request-strategy lazily-virtualized 2-D grid sliver.
//!
//! # Design
//!
//! Combines the **request-strategy seam** of `RenderSliverList` with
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
//! render object cannot — it emits build *requests* the element tree services
//! on a later pass — so it has no way to discover the builder's end within the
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
//! The owning multi-box-adaptor element services `request_child_build`
//! through its `ChildManager` and mounts the requested tiles. A standalone
//! render tree must provide children or service those requests itself;
//! the render object never constructs views during layout.

use std::fmt;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};

use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry, grid_child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    delegates::{SliverGridDelegate, SliverGridLayout},
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    protocol::ChildLayout,
    traits::RenderSliver,
};

use super::logical_slot_map::LogicalSlotMap;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::{Placed, Placement, PlacementTrack};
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
/// the request loop runs `first..=last` in a single pass, so a declared
/// `usize::MAX` (the conventional stand-in for an undefined item count)
/// would enqueue ~2^64 build requests before the frame could
/// return.
///
/// The value sits above every count that can render at all. Measured on the
/// widget harness with a 4-column shrink-wrapped grid: 10 001 items settle in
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
/// threshold-sized window meant enqueueing a million build requests per frame
/// — survivable once, an out-of-memory kill after a few, which is how this
/// was found.
///
/// There is no correct extent for "infinite content in an infinitely tall
/// box", so the requirements that remain are that the answer be bounded,
/// stable across frames, and large enough to fill any viewport it is asked to
/// fill. A thousand tiles clears the last by a wide margin, and it converges:
/// the requests are serviced once and every later frame finds them resident.
pub(super) const UNBOUNDED_SENTINEL_WINDOW: usize = 1_000;

/// Classification of the cache-extended scroll window before any float→index
/// conversion. Shared policy with `RenderSliverFixedExtentList` — see
/// [`ARCHITECTURE.md`](../../ARCHITECTURE.md) §Mapping decisions.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CacheWindow {
    /// `NaN` or `+∞` leading edge — empty retain band.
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

/// Geometry returned on a poisonous window: extent from the declared count,
/// matching `max_paint_extent`, zero paint otherwise.
fn poison_window_geometry(tile_layout: &SliverGridLayout, item_count: usize) -> SliverGeometry {
    let scroll_extent = tile_layout.compute_max_scroll_offset(item_count);
    SliverGeometry::new(scroll_extent, 0.0, 0.0).with_max_paint_extent(scroll_extent)
}

/// A request-strategy lazily-virtualized 2-D grid sliver.
///
/// Layout geometry is delegated to a [`SliverGridDelegate`]; children are
/// built on demand by the element tree's `ChildManager` in
/// response to [`SliverLayoutContext::request_child_build`] calls emitted
/// during layout.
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
    collection: Option<flui_semantics::SemanticsCollection>,
    /// The collection's accessible name, published on its list or grid node.
    collection_label: Option<std::sync::Arc<str>>,
    /// Logical-index → dense-slot map rebuilt each pass from parent-data.
    /// Kept as a field to reuse its [`LogicalSlotMap`] buffer across passes.
    logical_to_slot: LogicalSlotMap,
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
    placed: Vec<Placed>,
    /// The pinned residents outside the window (`set_pinned_indices`).
    pinned: PinnedChildren,
}

impl RenderSliverGrid {
    /// The logical indices of pinned residents outside the window. Each is
    /// laid out after the window in its own cell, adds nothing to the
    /// geometry, and is announced: semantics keeps it, and paint and hit
    /// testing do not reach it.
    pub fn set_pinned_indices(
        &mut self,
        pinned: &std::collections::BTreeSet<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        self.pinned.set(pinned)
    }

    /// Names the collection for assistive technology: the label of the list
    /// or grid node this sliver publishes.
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

    /// Overrides the accessible member count independently of tile residency.
    /// `None` declares an unknown total.
    pub fn set_semantic_set_size(
        &mut self,
        count: Option<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        let collection = SemanticsCollection::new(SemanticsCollectionKind::Grid, count);
        if self.collection == Some(collection) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.collection = Some(collection);
        flui_rendering::RenderUpdateImpact::SEMANTICS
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
            collection: None,
            collection_label: None,
            logical_to_slot: LogicalSlotMap::new(),
            shown: SliverParts::new(),
            warned_truncation_for: None,
            placement: PlacementTrack::default(),
            placed: Vec::new(),
            pinned: PinnedChildren::default(),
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
            collection: self.collection,
            collection_label: self.collection_label.clone(),
            grid_delegate: self.grid_delegate.clone(),
            item_count: self.item_count,
            logical_to_slot: LogicalSlotMap::new(), // transient: reset each pass
            shown: self.shown.clone(),
            // Carried, not reset: it tracks a configuration, so a clone that
            // dropped it would re-report the same misconfiguration.
            warned_truncation_for: self.warned_truncation_for,
            placement: self.placement.clone(),
            placed: Vec::new(),
            pinned: self.pinned.clone(),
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
            ctx.emit_retain_band(0, 0);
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
                 emitting an empty retain band so index math cannot saturate to usize::MAX"
                );
                ctx.emit_retain_band(0, 0);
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
                 +∞; emitting an empty retain band so index math cannot saturate to usize::MAX"
                );
                ctx.emit_retain_band(0, 0);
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
                // request loop below is synchronous, so an
                // unbounded count would ask for ~2^64 build requests in a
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
            // Empty retain band tells the element tree to evict all off-window children.
            ctx.emit_retain_band(first_in_window, first_in_window);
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

        // ── 4. Reconcile logical-index → dense-slot from parent data ──────────
        // O(K) where K = currently attached child count (bounded by viewport).
        self.logical_to_slot.clear();
        let dense_child_count = ctx.child_count();
        for slot in 0..dense_child_count {
            if let Some(pd) = ctx.child_parent_data(slot) {
                let previous = self.logical_to_slot.insert(pd.index, slot);
                // Same invariant as the list's band walk: one attached child
                // per logical index, or one of them paints at a stale offset.
                debug_assert!(
                    previous.is_none(),
                    "BUG: lazy grid has two attached children stamped with logical index {} \
                 (dense slots {:?} and {slot})",
                    pd.index,
                    previous,
                );
            }
        }

        // ── 5. Tight tile box constraints ────────────────────────────────────
        // All tiles are constrained tightly by the delegate — they do not
        // choose their own size.
        let tile_constraints = constraints.as_box_constraints(
            tile_layout.child_main_axis_extent,
            tile_layout.child_main_axis_extent,
            Some(tile_layout.child_cross_axis_extent),
        );

        // ── 6. Layout pass: resident → re-layout; absent → request ───────────
        // This render object carries no owned child-source factory — the
        // element tree owns construction.
        let mut requested = false;
        for logical_index in first_in_window..=last_in_window {
            if let Some(slot) = self.logical_to_slot.get(logical_index) {
                ctx.layout_box_child(slot, tile_constraints)?;
            } else {
                // Absent — emit a build request.  The element tree's
                // `SliverAdaptorManager<RenderSliverGrid>::service` builds it between
                // layout passes of this frame's fixpoint.
                requested |= matches!(
                    ctx.request_child_build(logical_index),
                    ChildLayout::Scheduled
                );
            }
        }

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

        // ── 9. Position and show resident tiles ──────────────────────────────
        // Use the `logical_to_slot` map from step 4; no new arena children are
        // added during a request-strategy layout pass (the element tree inserts
        // them between frames).
        self.placed.clear();
        for logical_index in first_in_window..=last_in_window {
            if let Some(slot) = self.logical_to_slot.get(logical_index) {
                let tile_scroll_offset = tile_layout.scroll_offset_of_child(logical_index);
                let tile_cross_offset = tile_layout.cross_axis_offset_of_child(logical_index);
                self.placed.push(Placed {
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
                    pd.index = logical_index;
                    pd.layout_offset = tile_scroll_offset;
                }
                pass.show(slot, None);
            }
        }
        pass.order_by_slot();

        // ── 10. Emit retain band for element-side eviction ────────────────────
        // [first_in_window, last_in_window+1) is the half-open retained range.
        // `SparseChildren::retain_band` on the element side evicts any logical
        // index outside this band. The render side never disposes a child
        // itself, which is what avoids an ABA double-remove between the two.
        ctx.emit_retain_band(first_in_window, last_in_window + 1);

        if self.placement.is_active() {
            self.placement.place(
                &self.placed,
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
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        config.set_lazy_collection(self.collection.unwrap_or_else(|| {
            SemanticsCollection::new(SemanticsCollectionKind::Grid, Some(self.item_count))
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
