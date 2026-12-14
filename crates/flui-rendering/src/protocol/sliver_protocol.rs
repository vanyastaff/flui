//! Sliver protocol for scrollable viewport layout: [`SliverProtocol`]
//! (`SliverConstraints` in, `SliverGeometry` out, hit-tested at a
//! [`MainAxisPosition`]), its typed layout and hit-test contexts, the erased
//! layout context the pipeline drives them through, and what a sliver parent
//! learns about the children it builds and measures ([`ChildLayout`],
//! [`BoxChildSize`]).

use flui_foundation::Arity;
use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    parent_data::{ParentData, SliverParentData},
    protocol::{
        box_protocol::BoxChildIntrinsicCallback,
        context_api::{HitTestContextApi, LayoutContextApi},
        protocol::{Protocol, sealed},
    },
    storage::IntrinsicDimension,
};

// ============================================================================
// SLIVER PROTOCOL
// ============================================================================

/// Sliver protocol for scrollable viewport children.
///
/// Slivers are laid out along a single scrolling axis with viewport
/// constraints. Used by scrollable widgets: ListView, GridView,
/// CustomScrollView, etc.
#[derive(Debug, Clone, Copy, Default)]
pub struct SliverProtocol;

impl sealed::Sealed for SliverProtocol {
    fn entry(node: &crate::storage::RenderNode) -> Option<&crate::storage::RenderEntry<Self>> {
        node.as_sliver()
    }

    fn entry_mut(
        node: &mut crate::storage::RenderNode,
    ) -> Option<&mut crate::storage::RenderEntry<Self>> {
        node.as_sliver_mut()
    }
}

impl Protocol for SliverProtocol {
    type Constraints = SliverConstraints;
    type Geometry = SliverGeometry;
    type CacheKey = SliverConstraintsCacheKey;
    type LayoutContext<'ctx, A: Arity, PD: ParentData + Default>
        = RawSliverLayoutContext<'ctx, A, PD>
    where
        Self: 'ctx;

    type Position = MainAxisPosition;
    type HitResult = SliverHitTestResult;
    type HitEntry = SliverHitTestEntry;
    type HitTestContext<'ctx, A: Arity, PD: ParentData>
        = RawSliverHitTestContext<'ctx, A, PD>
    where
        Self: 'ctx;

    type DefaultParentData = SliverParentData;

    // Protocol-layout-erasure — sanctioned erased layout-context boundary
    type ErasedLayoutContext<'ctx> = dyn ErasedSliverLayoutContext + 'ctx;

    // No sliver layout cache yet: no sliver object exposes intrinsic
    // queries, so invalidation never needs the cache-driven escalation.
    type LayoutCache = ();

    // Out of line: a sliver record would size every slab slot.
    type LayoutRecord = crate::storage::SliverLayoutRecord;

    fn name() -> &'static str {
        "sliver"
    }

    fn default_geometry() -> SliverGeometry {
        SliverGeometry::ZERO
    }

    fn validate_constraints(constraints: &SliverConstraints) -> bool {
        constraints.is_normalized()
    }

    fn cache_key(constraints: &SliverConstraints) -> Option<SliverConstraintsCacheKey> {
        SliverConstraintsCacheKey::from_constraints(constraints)
    }

    fn normalize_constraints(constraints: SliverConstraints) -> SliverConstraints {
        constraints.round_for_cache()
    }

    fn debug_assert_layout_output(constraints: &SliverConstraints, geometry: &SliverGeometry) {
        let _ = constraints;
        geometry.debug_assert_valid();
    }

    fn validate_layout_output(
        render_object: &'static str,
        constraints: &SliverConstraints,
        geometry: &SliverGeometry,
    ) -> crate::error::RenderResult<()> {
        let _ = constraints;
        if let Some(reason) = geometry.validation_error() {
            return Err(crate::error::RenderError::invalid_geometry(
                render_object,
                reason,
            ));
        }
        if let Some(reason) = geometry.content_contract_violation() {
            // A content bug, not a pipeline hazard: commit and consume the
            // geometry, as a release build would for a debug-only assert.
            // Rejecting it instead leaves the previous committed geometry
            // in place on every retry — a silent, permanent viewport
            // freeze.
            tracing::warn!(
                render_object,
                reason,
                "sliver geometry violates its content contract; committed as-is"
            );
        }
        Ok(())
    }

    /// Sliver counterpart to
    /// [`BoxProtocol::with_leaf_erased_ctx`](super::BoxProtocol::with_leaf_erased_ctx).
    /// Wraps the given `SliverConstraints` in a typed
    /// `RawSliverLayoutContext::<Leaf, SliverParentData>::new(constraints)` and
    /// hands an erased `&mut dyn ErasedSliverLayoutContext` view to `f`.
    fn with_leaf_erased_ctx<R>(
        constraints: SliverConstraints,
        _text: crate::pipeline::TextSource<'_>,
        f: impl FnOnce(&mut Self::ErasedLayoutContext<'_>) -> R,
    ) -> R {
        let mut typed =
            RawSliverLayoutContext::<flui_foundation::Leaf, SliverParentData>::new(constraints);
        // Protocol-layout-erasure — sanctioned erased layout-context boundary
        let erased: &mut dyn ErasedSliverLayoutContext = &mut typed;
        f(erased)
    }
}

/// Cache key for SliverConstraints.
///
/// Keys on the exact bit pattern of each extent, like
/// [`BoxConstraintsCacheKey`](super::BoxConstraintsCacheKey): `0.0` and
/// `-0.0` give different keys, which costs a recomputation and never
/// aliases a wrong cached value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SliverConstraintsCacheKey {
    axis_direction: u8,
    growth_direction: u8,
    user_scroll_direction: u8,
    cross_axis_direction: u8,
    cross_axis_extent_bits: u64,
    viewport_main_axis_extent_bits: u64,
    scroll_offset_bits: u64,
    remaining_paint_extent_bits: u64,
    overlap_bits: u64,
    remaining_cache_extent_bits: u64,
    cache_origin_bits: u64,
    preceding_scroll_extent_bits: u64,
}

impl SliverConstraintsCacheKey {
    /// Creates a cache key from constraints.
    ///
    /// Returns `None` if any float value is NaN.
    #[must_use]
    pub fn from_constraints(c: &SliverConstraints) -> Option<Self> {
        // NaN check helper
        let is_nan = |v: f64| v.is_nan();

        if is_nan(c.cross_axis_extent)
            || is_nan(c.viewport_main_axis_extent)
            || is_nan(c.scroll_offset)
            || is_nan(c.remaining_paint_extent)
            || is_nan(c.overlap)
            || is_nan(c.remaining_cache_extent)
            || is_nan(c.cache_origin)
            || is_nan(c.preceding_scroll_extent)
        {
            return None;
        }

        Some(Self {
            axis_direction: c.axis_direction as u8,
            growth_direction: c.growth_direction as u8,
            user_scroll_direction: c.user_scroll_direction as u8,
            cross_axis_direction: c.cross_axis_direction as u8,
            cross_axis_extent_bits: c.cross_axis_extent.to_bits(),
            viewport_main_axis_extent_bits: c.viewport_main_axis_extent.to_bits(),
            scroll_offset_bits: c.scroll_offset.to_bits(),
            remaining_paint_extent_bits: c.remaining_paint_extent.to_bits(),
            overlap_bits: c.overlap.to_bits(),
            remaining_cache_extent_bits: c.remaining_cache_extent.to_bits(),
            cache_origin_bits: c.cache_origin.to_bits(),
            preceding_scroll_extent_bits: c.preceding_scroll_extent.to_bits(),
        })
    }
}

// ============================================================================
// CHILD STATE
// ============================================================================

/// Per-child layout-time state held by [`RawSliverLayoutContext`].
#[derive(Debug)]
pub struct SliverChildState<P: ParentData + Default> {
    /// Render ID of this child.
    pub id: RenderId,
    /// Computed sliver geometry after layout.
    pub geometry: SliverGeometry,
    /// Position offset set by parent.
    pub offset: Offset,
    /// Whether the parent laid this child out during this pass — see the box
    /// protocol's `ChildState::laid_out_this_pass`, which this mirrors.
    pub laid_out_this_pass: bool,
    /// Parent data for this child.
    pub parent_data: P,
}

impl<P: ParentData + Default> SliverChildState<P> {
    /// Creates a new child state with default values.
    #[must_use]
    pub fn new(id: RenderId) -> Self {
        Self {
            id,
            geometry: SliverGeometry::ZERO,
            offset: Offset::ZERO,
            laid_out_this_pass: false,
            parent_data: P::default(),
        }
    }
}

/// Callback type for synchronous sliver child layout, driven by a sliver parent's layout or,
/// across protocols, by a box parent's `layout_sliver_child()`: it drives leaf layout on the
/// child through the pre-acquired pipeline subtree-borrow pool.
pub type SliverChildLayoutCallback<'a> =
    &'a dyn Fn(RenderId, SliverConstraints) -> crate::error::RenderResult<SliverGeometry>;

/// Callback type for synchronous box child layout, driven by a box parent's `layout_child()` or,
/// across protocols, by a sliver parent.
///
/// Called when parent's `layout_child()` is invoked. The callback receives
/// the child's `RenderId` and constraints, performs layout on the child via
/// the RenderTree, and returns the child's size.
///
/// # Thread confinement
///
/// Layout invokes its borrowed callback synchronously on the owner thread.
/// The trait object has no [`Sync`] bound, so its reference cannot be sent
/// to another thread. The private `SubtreeArena`, `LayoutFrame` and `EnteredNode` types have
/// separate `assert_not_impl_any!(...: Send, Sync)` assertions in
/// `pipeline::owner::subtree_arena` and `storage::node_slab`; these examples exercise the public
/// callback boundary.
///
/// `tests/compile_fail/box_child_layout_callback_stays_on_its_thread.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// Invoking the same closure on the owner thread is allowed:
///
/// ```
/// use flui_foundation::RenderId;
/// use flui_rendering::constraints::BoxConstraints;
/// use flui_rendering::protocol::BoxChildLayoutCallback;
/// use flui_foundation::geometry::Size;
///
/// fn callback(_id: RenderId, _constraints: BoxConstraints) -> flui_rendering::RenderResult<Size> {
///     Ok(Size::ZERO)
/// }
///
/// let cb: BoxChildLayoutCallback<'_> = &callback;
/// (move || { let _ = cb(RenderId::new(1), BoxConstraints::tight(Size::ZERO)); })();
/// ```
pub type BoxChildLayoutCallback<'a> =
    &'a dyn Fn(RenderId, BoxConstraints) -> crate::error::RenderResult<Size>;

/// The walk's box-child layout callback: like [`BoxChildLayoutCallback`],
/// and it also says whether the walk substituted the size (see
/// [`BoxChildSize`]).
pub(crate) type ErasedBoxChildLayoutCallback<'a> =
    &'a dyn Fn(RenderId, BoxConstraints) -> crate::error::RenderResult<BoxChildSize>;

/// Outcome of an on-demand child-build request (the request strategy — see
/// `request_child_build` on the sliver layout context).
///
/// - [`Scheduled`](ChildLayout::Scheduled) — the request was recorded and will
///   be serviced by the element tree's child manager between layout passes,
///   inside the same frame's layout↔build fixpoint. The consumer uses the
///   item's *estimate* this pass; the real geometry arrives once the child is
///   built and a later pass lays it out.
/// - [`NoChild`](ChildLayout::NoChild) — the builder declined (no item at this
///   index): the end of an unknown-length data source. The consumer stops.
/// - [`Unwired`](ChildLayout::Unwired) — this context has no request sink (a
///   leaf/test context, or a not-yet-wired path). **Distinct from `NoChild` on
///   purpose**: a production consumer treats `Unwired` as a bug, because folding
///   it into "end of data" is exactly how a wiring regression silently renders an
///   empty list.
///
/// `#[non_exhaustive]` — the outcome taxonomy may yet gain a state (e.g. a
/// partial/retry result); a contract whose reason to exist is "do not ossify"
/// must not foreclose that with an exhaustive enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChildLayout {
    /// Queued to be built before a later pass, inside the frame's fixpoint.
    Scheduled,
    /// The builder declined — no item at this index (end of the data source).
    NoChild,
    /// No request sink is wired in this context (a bug if reached in production).
    Unwired,
}

/// The size a box child answered to its sliver parent, and whether the child
/// itself produced it.
///
/// - [`Measured`](BoxChildSize::Measured): the child's own layout ran in this
///   call, or a clean child answered with the geometry its last layout committed.
///   A child laid out over a failed descendant is measured too: that is the size
///   it paints at (ADR-0054 decision 2).
/// - [`StandIn`](BoxChildSize::StandIn): the walk substituted this value for
///   the child's own layout. The child's layout failed and the parent got
///   `Size::ZERO`, the child is layout-poisoned and served its stand-in, or
///   there is no child at that index. The value positions this pass's children
///   and is not the child's size to keep.
///
/// A parent that keeps a child's size beyond the pass (a lazy list's measured
/// extents) records only `Measured`. Exhaustive on purpose: a third case would
/// change what every such parent may keep, so it has to fail to compile there.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use = "a stand-in is not a measurement; match on it or call size()"]
#[expect(
    clippy::exhaustive_enums,
    reason = "a child's size is measured or a stand-in, and a caller must tell them apart"
)]
pub enum BoxChildSize {
    /// The child produced this size.
    Measured(Size),
    /// The walk substituted this size for the child's own layout.
    StandIn(Size),
}

impl BoxChildSize {
    /// The size to position the child with in this pass, whichever case it is.
    #[must_use]
    pub fn size(self) -> Size {
        match self {
            Self::Measured(size) | Self::StandIn(size) => size,
        }
    }
}

/// Sliver layout context implementation.
///
/// Carries two storage modes mirroring [`super::box_protocol::RawBoxLayoutContext`]:
///
/// 1. `Direct` (constructor [`RawSliverLayoutContext::new`]): owns constraints and a
///    local geometry slot. This is the production path created by
///    [`SliverProtocol::with_leaf_erased_ctx`] and the pipeline.
/// 2. `Proxy` (constructor `RawSliverLayoutContext::from_erased`): wraps
///    `&mut dyn ErasedSliverLayoutContext` so the
///    `RenderObject<SliverProtocol>` blanket impl can reconstruct a typed
///    `RawSliverLayoutContext<T::Arity, T::ParentData>` from the erased GAT
///    boundary and call `RenderSliver::perform_layout`. Child layout and
///    child-geometry reads delegate directly to the underlying erased context.
pub struct RawSliverLayoutContext<'ctx, A: Arity, P: ParentData + Default> {
    storage: SliverLayoutContextStorage<'ctx, P>,
    _phantom: std::marker::PhantomData<(A, P)>,
}

impl<A: Arity, P: ParentData + Default> std::fmt::Debug for RawSliverLayoutContext<'_, A, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Storage holds live driver callbacks / an erased pipeline context;
        // report the storage mode and the (Copy) constraints only.
        let (mode, constraints) = match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. } => ("Direct", constraints),
            SliverLayoutContextStorage::Proxy { constraints, .. } => ("Proxy", constraints),
        };
        f.debug_struct("RawSliverLayoutContext")
            .field("storage", &mode)
            .field("constraints", constraints)
            .finish_non_exhaustive()
    }
}

/// Internal storage variants for [`RawSliverLayoutContext`].
enum SliverLayoutContextStorage<'ctx, P: ParentData + Default> {
    /// Production / pipeline path: owns constraints, geometry slot, and
    /// optional child layout access.
    Direct {
        constraints: SliverConstraints,
        children: Option<&'ctx mut Vec<SliverChildState<P>>>,
        child_ids: Option<&'ctx [RenderId]>,
        layout_child_callback: Option<SliverChildLayoutCallback<'ctx>>,
        layout_box_child_callback: Option<BoxChildLayoutCallback<'ctx>>,
        box_child_intrinsic_callback: Option<BoxChildIntrinsicCallback<'ctx>>,
    },
    /// Bridge path: wraps the erased context from the pipeline boundary.
    ///
    /// Constraints are eagerly cached (`SliverConstraints` is `Copy`) so
    /// [`LayoutContextApi::constraints`] can return `&SliverConstraints`
    /// against a stable storage slot rather than an ephemeral owned value;
    /// child layout and geometry queries forward directly to `erased`.
    // Protocol-layout-erasure (the sliver leaf bridge)
    Proxy {
        constraints: SliverConstraints,
        erased: &'ctx mut dyn ErasedSliverLayoutContext,
    },
}

impl<'ctx, A: Arity, P: ParentData + Default> RawSliverLayoutContext<'ctx, A, P> {
    /// Creates a new sliver layout context with given constraints. Direct storage.
    #[must_use]
    pub fn new(constraints: SliverConstraints) -> Self {
        Self {
            storage: SliverLayoutContextStorage::Direct {
                constraints,
                children: None,
                child_ids: None,
                layout_child_callback: None,
                layout_box_child_callback: None,
                box_child_intrinsic_callback: None,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a new sliver layout context with children access.
    pub fn with_children(
        constraints: SliverConstraints,
        children: &'ctx mut Vec<SliverChildState<P>>,
    ) -> Self {
        Self {
            storage: SliverLayoutContextStorage::Direct {
                constraints,
                children: Some(children),
                child_ids: None,
                layout_child_callback: None,
                layout_box_child_callback: None,
                box_child_intrinsic_callback: None,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a new sliver layout context with synchronous child layout.
    pub fn with_layout_callback(
        constraints: SliverConstraints,
        children: &'ctx mut Vec<SliverChildState<P>>,
        child_ids: &'ctx [RenderId],
        layout_child_callback: SliverChildLayoutCallback<'ctx>,
        layout_box_child_callback: Option<BoxChildLayoutCallback<'ctx>>,
        box_child_intrinsic_callback: Option<BoxChildIntrinsicCallback<'ctx>>,
    ) -> Self {
        Self {
            storage: SliverLayoutContextStorage::Direct {
                constraints,
                children: Some(children),
                child_ids: Some(child_ids),
                layout_child_callback: Some(layout_child_callback),
                layout_box_child_callback,
                box_child_intrinsic_callback,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Constructs a Proxy-mode `RawSliverLayoutContext` that delegates child
    /// operations to the given erased context.
    ///
    /// Used by the `RenderObject<SliverProtocol>` blanket impl in
    /// [`crate::traits::RenderSliver`] to hand a typed
    /// `&mut RawSliverLayoutContext<T::Arity, T::ParentData>` to
    /// `RenderSliver::perform_layout`, given only
    /// `&mut dyn ErasedSliverLayoutContext` at the trait boundary.
    ///
    /// Constraints are eagerly cached from `erased.constraints()` (cheap —
    /// `SliverConstraints` is `Copy`) so
    /// [`LayoutContextApi::constraints`] can return `&SliverConstraints`
    /// against a stable slot.
    ///
    /// **Visibility** — `pub(crate)`. The only sanctioned consumer is the
    /// `RenderObject<SliverProtocol>` blanket impl in
    /// [`crate::traits::RenderSliver`].
    // Protocol-layout-erasure (the sliver leaf bridge)
    pub(crate) fn from_erased(erased: &'ctx mut dyn ErasedSliverLayoutContext) -> Self {
        let constraints = erased.constraints();
        debug_assert!(
            match erased.parent_data_type_id() {
                Some(id) => id == std::any::TypeId::of::<P>(),
                None => true,
            },
            "RawSliverLayoutContext::from_erased: ParentData type mismatch — \
             underlying erased ctx reports TypeId={:?}, typed wrapper \
             requested {:?} ({})",
            erased.parent_data_type_id(),
            std::any::TypeId::of::<P>(),
            std::any::type_name::<P>(),
        );
        Self {
            storage: SliverLayoutContextStorage::Proxy {
                constraints,
                erased,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    // ════════════════════════════════════════════════════════════════════════
    // SLIVER-SPECIFIC HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the scroll offset from constraints.
    #[must_use]
    pub fn scroll_offset(&self) -> f64 {
        match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. }
            | SliverLayoutContextStorage::Proxy { constraints, .. } => constraints.scroll_offset,
        }
    }

    /// Gets the remaining paint extent.
    #[must_use]
    pub fn remaining_paint_extent(&self) -> f64 {
        match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. }
            | SliverLayoutContextStorage::Proxy { constraints, .. } => {
                constraints.remaining_paint_extent
            }
        }
    }

    /// Gets the viewport main axis extent.
    #[must_use]
    pub fn viewport_main_axis_extent(&self) -> f64 {
        match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. }
            | SliverLayoutContextStorage::Proxy { constraints, .. } => {
                constraints.viewport_main_axis_extent
            }
        }
    }

    /// Gets the cross axis extent.
    #[must_use]
    pub fn cross_axis_extent(&self) -> f64 {
        match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. }
            | SliverLayoutContextStorage::Proxy { constraints, .. } => {
                constraints.cross_axis_extent
            }
        }
    }

    /// Lays out a Box-protocol child of this Sliver parent.
    pub fn layout_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        self.measure_box_child(index, constraints)
            .map(BoxChildSize::size)
    }

    /// Lays out a Box-protocol child of this Sliver parent and says whether
    /// the child produced its size or the walk substituted one.
    pub fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        match &mut self.storage {
            // A direct context runs no walk, so a size its callback answers
            // is the child's own.
            SliverLayoutContextStorage::Direct {
                child_ids,
                layout_box_child_callback,
                ..
            } => {
                if let (Some(child_ids), Some(callback)) =
                    (*child_ids, layout_box_child_callback.as_ref())
                    && let Some(&child_id) = child_ids.get(index)
                {
                    return callback(child_id, constraints).map(BoxChildSize::Measured);
                }
                Ok(BoxChildSize::StandIn(Size::ZERO))
            }
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.measure_box_child(index, constraints)
            }
        }
    }

    /// Queries one Box-protocol child's intrinsic dimension.
    pub fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct {
                child_ids,
                box_child_intrinsic_callback,
                ..
            } => {
                if let (Some(child_ids), Some(callback)) =
                    (*child_ids, box_child_intrinsic_callback.as_ref())
                    && let Some(&child_id) = child_ids.get(index)
                {
                    return callback(child_id, dimension, extent);
                }
                Ok(0.0)
            }
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.box_child_intrinsic(index, dimension, extent)
            }
        }
    }
}

impl<'ctx, A: Arity, P: ParentData + Default> LayoutContextApi<'ctx, SliverProtocol, A, P>
    for RawSliverLayoutContext<'ctx, A, P>
{
    fn constraints(&self) -> &SliverConstraints {
        match &self.storage {
            SliverLayoutContextStorage::Direct { constraints, .. }
            | SliverLayoutContextStorage::Proxy { constraints, .. } => constraints,
        }
    }

    fn child_count(&self) -> usize {
        match &self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => {
                children.as_ref().map_or(0, |c| c.len())
            }
            SliverLayoutContextStorage::Proxy { erased, .. } => erased.child_count(),
        }
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct {
                children,
                child_ids,
                layout_child_callback,
                ..
            } => {
                if let (Some(child_ids), Some(callback)) =
                    (*child_ids, layout_child_callback.as_ref())
                    && let Some(&child_id) = child_ids.get(index)
                {
                    let geometry = callback(child_id, constraints)?;
                    if let Some(children) = children.as_mut()
                        && let Some(child) = children.get_mut(index)
                    {
                        child.laid_out_this_pass = true;
                        child.geometry = geometry;
                    }
                    return Ok(geometry);
                }

                if let Some(children) = children.as_ref()
                    && let Some(child) = children.get(index)
                {
                    return Ok(child.geometry);
                }
                Ok(SliverGeometry::ZERO)
            }
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.layout_child(index, constraints)
            }
        }
    }

    fn position_child(&mut self, index: usize, offset: Offset) {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => {
                if let Some(children) = children.as_mut()
                    && let Some(child) = children.get_mut(index)
                {
                    child.laid_out_this_pass = true;
                    child.offset = offset;
                }
            }
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.position_child(index, offset);
            }
        }
    }

    fn child_geometry(&self, index: usize) -> Option<&SliverGeometry> {
        match &self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.geometry),
            // The erased context keeps the geometry its `layout_child` returned.
            SliverLayoutContextStorage::Proxy { erased, .. } => erased.child_geometry(index),
        }
    }

    fn child_parent_data(&self, index: usize) -> Option<&P> {
        match &self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.parent_data),
            SliverLayoutContextStorage::Proxy { erased, .. } => erased
                .child_parent_data_dyn(index)
                .and_then(|d| d.downcast_ref::<P>()),
        }
    }

    fn child_parent_data_mut(&mut self, index: usize) -> Option<&mut P> {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => children
                .as_mut()
                .and_then(|c| c.get_mut(index))
                .map(|child| &mut child.parent_data),
            SliverLayoutContextStorage::Proxy { erased, .. } => erased
                .child_parent_data_dyn_or_insert(index, &|| {
                    Box::new(P::default()) as Box<dyn ParentData>
                })
                .and_then(|d| d.downcast_mut::<P>()),
        }
    }
}

// ============================================================================
// SLIVER LAYOUT CTX ERASED (Sliver counterpart)
// ============================================================================

/// Sliver counterpart to
/// [`ErasedBoxLayoutContext`](super::box_protocol::ErasedBoxLayoutContext) — protocol-typed but
/// arity- and parent-data-erased view of a sliver layout context for use
/// at the `RenderObject<SliverProtocol>::perform_layout_raw` trait
/// boundary.
///
/// The trait surface mirrors the Box erased layout bridge: the pipeline
/// owns parent-data-erased child slots, while the blanket impl rebuilds a
/// typed `RawSliverLayoutContext<T::Arity, T::ParentData>` and delegates child
/// layout / parent-data access through this trait. It has no `Send` or
/// `Sync` supertrait, for the same reason as
/// [`ErasedBoxLayoutContext`](super::box_protocol::ErasedBoxLayoutContext).
pub trait ErasedSliverLayoutContext {
    /// Sliver constraints from parent.
    fn constraints(&self) -> SliverConstraints;

    /// Number of children visible to this context.
    fn child_count(&self) -> usize;

    /// Whether a descendant's layout was degraded during this node's pass
    /// (see `DegradationProbe`); contexts without a probe answer `false`.
    fn descendant_layout_degraded(&self) -> bool {
        false
    }

    /// Whether a descendant's layout or intrinsic query failed during this
    /// pass (distinct from a previously poisoned descendant serving its
    /// stand-in). When `true`, the walk keeps this node `NEEDS_LAYOUT` and
    /// paint skips it.
    fn descendant_layout_failed(&self) -> bool {
        false
    }

    /// Marks this sliver's layout pass as provisional (a layout builder whose
    /// child build is still pending in this frame's fixpoint).
    fn note_provisional_layout(&mut self) {}

    /// Whether a descendant (or this node) marked its layout provisional during
    /// this node's pass.
    fn descendant_layout_provisional(&self) -> bool {
        false
    }

    /// Performs synchronous layout on child at `index` with the given
    /// constraints; returns the child's computed [`SliverGeometry`].
    fn layout_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry>;

    /// The geometry child `index` committed in this pass, or `None` when out of
    /// range or not laid out yet.
    fn child_geometry(&self, index: usize) -> Option<&SliverGeometry>;

    /// When the walk served sliver child `index`'s last committed geometry
    /// instead of laying it out (because the child is layout-poisoned),
    /// returns the constraints that served geometry was computed under;
    /// returns `None` when the child laid out in this pass or never
    /// committed a layout.
    fn served_child_constraints(&self, _index: usize) -> Option<SliverConstraints> {
        None
    }

    /// Performs synchronous Box layout on child at `index` and says whether
    /// the child produced its size or the walk substituted one (see
    /// [`BoxChildSize`]).
    ///
    /// Required, with no default: a context that forwarded to
    /// [`layout_box_child`](Self::layout_box_child) could only answer
    /// `Measured`, and a lazy list would keep a stand-in as a child's extent.
    fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize>;

    /// Performs synchronous Box layout on child at `index`; the size to
    /// position it with in this pass.
    fn layout_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        self.measure_box_child(index, constraints)
            .map(BoxChildSize::size)
    }

    /// Performs a synchronous Box intrinsic query on child at `index`.
    fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64>;

    /// Records the paint offset for child at `index`.
    fn position_child(&mut self, index: usize, offset: Offset);

    /// Reads child `index`'s parent data as `&dyn ParentData`.
    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData>;

    /// Mutable counterpart to [`Self::child_parent_data_dyn`].
    fn child_parent_data_dyn_mut(&mut self, index: usize) -> Option<&mut dyn ParentData>;

    /// Mutable access to child `index`'s parent data, creating it when
    /// the erased storage has no slot yet.
    fn child_parent_data_dyn_or_insert(
        &mut self,
        index: usize,
        _create: &dyn Fn() -> Box<dyn ParentData>,
    ) -> Option<&mut dyn ParentData> {
        self.child_parent_data_dyn_mut(index)
    }

    /// `TypeId` of the underlying parent-data type when known.
    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        None
    }

    /// Records a child-build request for `logical_index` under this sliver
    /// — the producer half of the request-strategy seam.
    ///
    /// The caller does **not** supply a pre-built render object — the
    /// element tree decides what to build and at which dense slot to insert
    /// it. The request is parked in the arena's `pending_child_requests`
    /// sink; after the walk releases its borrows the pipeline moves it into
    /// `PipelineOwner::pending_child_requests` for the binding layer, which
    /// services it between layout passes of the same frame's fixpoint.
    ///
    /// Default: `Unwired` — Direct / test / leaf contexts that carry no sink
    /// are honestly inert rather than silently discarding the request.
    fn request_child_build(&mut self, logical_index: usize) -> ChildLayout {
        let _ = logical_index;
        ChildLayout::Unwired
    }

    /// Emit the element-owned retain band `[first, last)` for this sliver
    /// — the removal half of the request-strategy seam, drained by the
    /// binding layer between layout passes of the frame's fixpoint.
    ///
    /// Only `DriverSliverLayoutContext` (the pipeline-wired context) records the
    /// band; `Direct` / test / leaf contexts are honestly inert — they carry
    /// no `pending_retain_bands` sink.  The default is a no-op.
    fn emit_retain_band(&mut self, _first: usize, _last: usize) {}
}

impl<A: Arity, P: ParentData + Default> ErasedSliverLayoutContext
    for RawSliverLayoutContext<'_, A, P>
{
    #[inline]
    fn descendant_layout_degraded(&self) -> bool {
        match &self.storage {
            // A direct context runs no walk, so nothing can have degraded.
            SliverLayoutContextStorage::Direct { .. } => false,
            SliverLayoutContextStorage::Proxy { erased, .. } => erased.descendant_layout_degraded(),
        }
    }

    #[inline]
    fn descendant_layout_failed(&self) -> bool {
        match &self.storage {
            SliverLayoutContextStorage::Direct { .. } => false,
            SliverLayoutContextStorage::Proxy { erased, .. } => erased.descendant_layout_failed(),
        }
    }

    #[inline]
    fn note_provisional_layout(&mut self) {
        if let SliverLayoutContextStorage::Proxy { erased, .. } = &mut self.storage {
            erased.note_provisional_layout();
        }
    }

    #[inline]
    fn descendant_layout_provisional(&self) -> bool {
        match &self.storage {
            SliverLayoutContextStorage::Direct { .. } => false,
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.descendant_layout_provisional()
            }
        }
    }

    #[inline]
    fn constraints(&self) -> SliverConstraints {
        // Both Direct and Proxy cache constraints as an owned `Copy` value.
        // Disambiguate via `LayoutContextApi` since both traits define `constraints`.
        *<Self as LayoutContextApi<'_, SliverProtocol, A, P>>::constraints(self)
    }

    #[inline]
    fn child_count(&self) -> usize {
        <Self as LayoutContextApi<'_, SliverProtocol, A, P>>::child_count(self)
    }

    #[inline]
    fn layout_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        <Self as LayoutContextApi<'_, SliverProtocol, A, P>>::layout_child(self, index, constraints)
    }

    #[inline]
    fn child_geometry(&self, index: usize) -> Option<&SliverGeometry> {
        <Self as LayoutContextApi<'_, SliverProtocol, A, P>>::child_geometry(self, index)
    }

    #[inline]
    fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints> {
        match &self.storage {
            SliverLayoutContextStorage::Direct { .. } => None,
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.served_child_constraints(index)
            }
        }
    }

    #[inline]
    fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        RawSliverLayoutContext::measure_box_child(self, index, constraints)
    }

    #[inline]
    fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        RawSliverLayoutContext::box_child_intrinsic(self, index, dimension, extent)
    }

    #[inline]
    fn position_child(&mut self, index: usize, offset: Offset) {
        <Self as LayoutContextApi<'_, SliverProtocol, A, P>>::position_child(self, index, offset);
    }

    #[inline]
    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData> {
        match &self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.parent_data as &dyn ParentData),
            SliverLayoutContextStorage::Proxy { erased, .. } => erased.child_parent_data_dyn(index),
        }
    }

    #[inline]
    fn child_parent_data_dyn_mut(&mut self, index: usize) -> Option<&mut dyn ParentData> {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct { children, .. } => children
                .as_mut()
                .and_then(|c| c.get_mut(index))
                .map(|child| &mut child.parent_data as &mut dyn ParentData),
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.child_parent_data_dyn_mut(index)
            }
        }
    }

    #[inline]
    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        match &self.storage {
            SliverLayoutContextStorage::Direct {
                children: Some(_), ..
            } => Some(std::any::TypeId::of::<P>()),
            SliverLayoutContextStorage::Direct { children: None, .. }
            | SliverLayoutContextStorage::Proxy { .. } => None,
        }
    }

    #[inline]
    fn request_child_build(&mut self, logical_index: usize) -> ChildLayout {
        match &mut self.storage {
            // Direct storage carries no request sink — honestly Unwired so the
            // caller knows no backend is wired.
            SliverLayoutContextStorage::Direct { .. } => ChildLayout::Unwired,
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.request_child_build(logical_index)
            }
        }
    }

    #[inline]
    fn emit_retain_band(&mut self, first: usize, last: usize) {
        match &mut self.storage {
            SliverLayoutContextStorage::Direct { .. } => {} // honestly inert
            SliverLayoutContextStorage::Proxy { erased, .. } => {
                erased.emit_retain_band(first, last);
            }
        }
    }
}

// ============================================================================
// ERASED DRIVER LAYOUT CONTEXT
// ============================================================================

/// Per-child layout state with parent-data-erased storage for the sliver
/// production layout walk.
#[derive(Debug)]
pub struct ErasedSliverChildState {
    /// Render ID of this child.
    pub id: RenderId,
    /// Computed sliver geometry after layout (`None` before `layout_child` runs).
    pub geometry: Option<SliverGeometry>,
    /// Position offset set by parent.
    pub offset: Offset,
    /// Whether the parent laid this child out during this pass — see the box
    /// protocol's `ErasedChildState::laid_out_this_pass`, which this mirrors.
    pub laid_out_this_pass: bool,
    /// Parent data, created on demand by the typed bridge.
    pub parent_data: Option<Box<dyn ParentData>>,
    /// The constraints this child last committed layout under, seeded before
    /// the parent lays it out so a served stand-in can report them.
    pub(crate) last_constraints: Option<SliverConstraints>,
    /// Set when `layout_child` served this child's last committed geometry
    /// instead of laying it out: holds `last_constraints` for that pass.
    pub(crate) served_constraints: Option<SliverConstraints>,
}

impl ErasedSliverChildState {
    /// Creates an empty child slot.
    #[must_use]
    pub fn new(id: RenderId) -> Self {
        Self {
            id,
            geometry: None,
            offset: Offset::ZERO,
            laid_out_this_pass: false,
            parent_data: None,
            last_constraints: None,
            served_constraints: None,
        }
    }
}

/// Walk-side callback for laying out a sliver child, returning both the
/// geometry and whether the walk served the child's last committed geometry
/// instead of laying it out.
pub(crate) type DriverSliverChildLayoutCallback<'a> =
    &'a dyn Fn(RenderId, SliverConstraints) -> crate::error::RenderResult<(SliverGeometry, bool)>;

/// Driver-native, parent-data-erased implementation of
/// [`ErasedSliverLayoutContext`] used by the sliver subtree walk.
pub struct DriverSliverLayoutContext<'ctx> {
    constraints: SliverConstraints,
    children: &'ctx mut Vec<ErasedSliverChildState>,
    child_ids: &'ctx [RenderId],
    layout_child_callback: DriverSliverChildLayoutCallback<'ctx>,
    layout_box_child_callback: ErasedBoxChildLayoutCallback<'ctx>,
    box_child_intrinsic_callback: BoxChildIntrinsicCallback<'ctx>,
    /// Tree id of the sliver being laid out — the parent the producer sinks
    /// below record their requests against.
    node_id: RenderId,
    /// Sink for child-build requests from request-strategy slivers — the
    /// producer half of the request-strategy seam: `(sliver_id,
    /// logical_index)` pairs recorded when an absent in-band child is
    /// encountered.  No render object is pre-built here — the element tree
    /// decides what to build.  Drained by the binding layer via
    /// `PipelineOwner::take_pending_child_requests` between layout passes of
    /// the frame's fixpoint.
    pending_child_requests: &'ctx std::cell::RefCell<Vec<(RenderId, usize)>>,
    /// Sink for retain-band signals from element-owned slivers — the removal
    /// half of the request-strategy seam. `RenderSliverList::perform_layout`
    /// emits `(sliver_id, first, last)` after the band walk via
    /// `ctx.emit_retain_band(first, last)`; the dirty-root walk drains this
    /// into `PipelineOwner::pending_retain_bands` for the binding layer,
    /// which evicts everything outside the band on the element side. The
    /// render side never disposes a child itself, which is what avoids a
    /// double-remove ABA on the arena slot.
    pending_retain_bands: &'ctx std::cell::RefCell<Vec<(RenderId, usize, usize)>>,
    /// See [`DegradationProbe`](super::box_protocol::DegradationProbe): how
    /// this context learns of a degraded descendant. `None` in contexts the
    /// production walk did not build.
    degradation: Option<super::box_protocol::DegradationProbe<'ctx>>,
    /// See [`ProvisionalProbe`](super::box_protocol::ProvisionalProbe): how
    /// this context records and observes a provisional descendant layout.
    provisional: Option<super::box_protocol::ProvisionalProbe<'ctx>>,
    descendant_error: Option<&'ctx std::cell::Cell<bool>>,
}

impl std::fmt::Debug for DriverSliverLayoutContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Callbacks are live driver closures and the pending_* sinks are
        // never borrowed in fmt; report ids + child state.
        f.debug_struct("DriverSliverLayoutContext")
            .field("constraints", &self.constraints)
            .field("children", &self.children)
            .field("child_ids", &self.child_ids)
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl<'ctx> DriverSliverLayoutContext<'ctx> {
    /// Creates the walk-side context over pre-built child slots. `node_id` is
    /// the sliver being laid out; `pending_child_requests` and
    /// `pending_retain_bands` are the producer/removal sinks for the
    /// request-strategy seam.
    ///
    /// `pub(crate)`: the only constructor caller is the pipeline's sliver
    /// layout walk.
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per walk-side seam the constructor's only caller wires; grouping them would only move the list into a struct"
    )]
    pub(crate) fn new(
        constraints: SliverConstraints,
        children: &'ctx mut Vec<ErasedSliverChildState>,
        child_ids: &'ctx [RenderId],
        layout_child_callback: DriverSliverChildLayoutCallback<'ctx>,
        layout_box_child_callback: ErasedBoxChildLayoutCallback<'ctx>,
        box_child_intrinsic_callback: BoxChildIntrinsicCallback<'ctx>,
        node_id: RenderId,
        pending_child_requests: &'ctx std::cell::RefCell<Vec<(RenderId, usize)>>,
        pending_retain_bands: &'ctx std::cell::RefCell<Vec<(RenderId, usize, usize)>>,
        degradation: Option<super::box_protocol::DegradationProbe<'ctx>>,
    ) -> Self {
        Self {
            constraints,
            children,
            child_ids,
            layout_child_callback,
            layout_box_child_callback,
            box_child_intrinsic_callback,
            node_id,
            pending_child_requests,
            pending_retain_bands,
            degradation,
            provisional: None,
            descendant_error: None,
        }
    }

    /// Attaches the walk's provisional-layout probe.
    #[must_use]
    pub(crate) fn with_provisional(
        mut self,
        probe: super::box_protocol::ProvisionalProbe<'ctx>,
    ) -> Self {
        self.provisional = Some(probe);
        self
    }

    /// Attaches the walk's per-pass descendant-error flag.
    #[must_use]
    pub(crate) fn with_descendant_error(mut self, flag: &'ctx std::cell::Cell<bool>) -> Self {
        self.descendant_error = Some(flag);
        self
    }
}

impl ErasedSliverLayoutContext for DriverSliverLayoutContext<'_> {
    fn descendant_layout_degraded(&self) -> bool {
        self.degradation.is_some_and(|probe| probe.degraded())
    }

    fn descendant_layout_failed(&self) -> bool {
        self.descendant_error.is_some_and(std::cell::Cell::get)
    }

    fn note_provisional_layout(&mut self) {
        if let Some(probe) = self.provisional {
            probe.note();
        }
    }

    fn descendant_layout_provisional(&self) -> bool {
        self.provisional.is_some_and(|probe| probe.provisional())
    }

    fn constraints(&self) -> SliverConstraints {
        self.constraints
    }

    fn child_count(&self) -> usize {
        self.child_ids.len()
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(SliverGeometry::ZERO);
        };
        let (geometry, served) = (self.layout_child_callback)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.geometry = Some(geometry);
            slot.served_constraints = if served { slot.last_constraints } else { None };
        }
        Ok(geometry)
    }

    fn child_geometry(&self, index: usize) -> Option<&SliverGeometry> {
        self.children.get(index)?.geometry.as_ref()
    }

    fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints> {
        self.children.get(index)?.served_constraints
    }

    fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(BoxChildSize::StandIn(Size::ZERO));
        };
        // A box child of a sliver — `RenderSliverToBoxAdapter`'s child, a
        // persistent header's. It has no sliver geometry to record, but it was
        // still laid out this pass, and the paint gate cannot tell the two
        // reasons for an unmarked slot apart. A substituted size marks the slot
        // too: the child's last committed geometry is what paint shows.
        let size = (self.layout_box_child_callback)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
        }
        Ok(size)
    }

    fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(0.0);
        };
        (self.box_child_intrinsic_callback)(child_id, dimension, extent)
    }

    fn position_child(&mut self, index: usize, offset: Offset) {
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.offset = offset;
        }
    }

    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData> {
        self.children
            .get(index)
            .and_then(|slot| slot.parent_data.as_deref())
    }

    fn child_parent_data_dyn_mut(&mut self, index: usize) -> Option<&mut dyn ParentData> {
        self.children
            .get_mut(index)
            .and_then(|slot| slot.parent_data.as_deref_mut())
    }

    fn child_parent_data_dyn_or_insert(
        &mut self,
        index: usize,
        create: &dyn Fn() -> Box<dyn ParentData>,
    ) -> Option<&mut dyn ParentData> {
        let slot = self.children.get_mut(index)?;
        Some(slot.parent_data.get_or_insert_with(create).as_mut())
    }

    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        self.children
            .iter()
            .find_map(|slot| slot.parent_data.as_deref())
            .map(|pd| (pd as &dyn std::any::Any).type_id())
    }

    fn request_child_build(&mut self, logical_index: usize) -> ChildLayout {
        // Record the request so the binding layer can service it between
        // layout passes of this frame's fixpoint.  Returns `Scheduled`.
        // `self.node_id` is the sliver, giving the element tree enough
        // context to locate the right child manager without leaking any
        // view-layer type into this crate (H3 seam discipline).
        self.pending_child_requests
            .borrow_mut()
            .push((self.node_id, logical_index));
        ChildLayout::Scheduled
    }

    fn emit_retain_band(&mut self, first: usize, last: usize) {
        self.pending_retain_bands
            .borrow_mut()
            .push((self.node_id, first, last));
    }
}

/// Main axis position for sliver hit testing.
#[derive(Debug, Clone, Copy, Default)]
pub struct MainAxisPosition {
    /// Position along the main (scroll) axis.
    pub main_axis: f64,
    /// Position along the cross axis.
    pub cross_axis: f64,
}

impl MainAxisPosition {
    /// Creates a new main axis position.
    #[must_use]
    pub fn new(main_axis: f64, cross_axis: f64) -> Self {
        Self {
            main_axis,
            cross_axis,
        }
    }

    /// Creates from an offset assuming vertical scrolling.
    #[must_use]
    pub fn from_vertical_offset(offset: Offset) -> Self {
        Self::new(offset.dy, offset.dx)
    }

    /// Creates from an offset assuming horizontal scrolling.
    #[must_use]
    pub fn from_horizontal_offset(offset: Offset) -> Self {
        Self::new(offset.dx, offset.dy)
    }
}

/// Hit test result for sliver protocol.
#[derive(Debug, Default)]
pub struct SliverHitTestResult {
    /// Path of hit test entries.
    pub path: Vec<SliverHitTestEntry>,
}

impl SliverHitTestResult {
    /// Creates a new empty hit test result.
    #[must_use]
    pub fn new() -> Self {
        Self { path: Vec::new() }
    }

    /// Adds an entry to the hit test path.
    pub fn add(&mut self, entry: SliverHitTestEntry) {
        self.path.push(entry);
    }

    /// Returns whether any targets were hit.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.path.is_empty()
    }

    /// Returns the number of hit entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.path.len()
    }
}

/// Individual hit test entry for sliver protocol.
#[derive(Debug, Clone)]
pub struct SliverHitTestEntry {
    /// Target identifier.
    pub target_id: u64,
    /// Main axis position where hit occurred.
    pub main_axis_position: f64,
}

impl SliverHitTestEntry {
    /// Creates a new sliver hit test entry.
    #[must_use]
    pub fn new(target_id: u64, main_axis_position: f64) -> Self {
        Self {
            target_id,
            main_axis_position,
        }
    }
}

/// Driver-supplied child recursion for the sliver hit-test walk.
///
/// The third parameter mirrors the box protocol's
/// [`HitTestChildCallback`](super::HitTestChildCallback)
/// for signature uniformity with the shared `RenderObject::hit_test_raw`
/// trait method, but `RawSliverHitTestContext`'s own transform stack is a no-op
/// (see its `push_transform`/`pop_transform` impl below — main-axis
/// position covers the sliver protocol's needs), so this is always
/// `None` in practice.
pub type SliverHitTestChildCallback<'a> =
    &'a mut dyn FnMut(usize, Option<MainAxisPosition>, Option<Matrix4>) -> bool;

/// Sliver hit test context implementation.
pub struct RawSliverHitTestContext<'ctx, A: Arity, P: ParentData> {
    position: MainAxisPosition,
    result: SliverHitTestResult,
    child_callback: Option<SliverHitTestChildCallback<'ctx>>,
    _phantom: std::marker::PhantomData<(&'ctx (), A, P)>,
}

impl<A: Arity, P: ParentData> std::fmt::Debug for RawSliverHitTestContext<'_, A, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `child_callback` is the driver's live hit-test recursion.
        f.debug_struct("RawSliverHitTestContext")
            .field("position", &self.position)
            .field("result", &self.result)
            .finish_non_exhaustive()
    }
}

impl<'ctx, A: Arity, P: ParentData> RawSliverHitTestContext<'ctx, A, P> {
    /// Creates a new sliver hit test context.
    #[must_use]
    pub fn new(position: MainAxisPosition) -> Self {
        Self {
            position,
            result: SliverHitTestResult::new(),
            child_callback: None,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a context wired to the pipeline driver's child recursion.
    pub fn with_child_callback(
        position: MainAxisPosition,
        callback: SliverHitTestChildCallback<'ctx>,
    ) -> Self {
        Self {
            position,
            result: SliverHitTestResult::new(),
            child_callback: Some(callback),
            _phantom: std::marker::PhantomData,
        }
    }
}

impl<'ctx, A: Arity, P: ParentData> HitTestContextApi<'ctx, SliverProtocol, A, P>
    for RawSliverHitTestContext<'ctx, A, P>
{
    fn position(&self) -> &MainAxisPosition {
        &self.position
    }

    fn is_hit(&self, bounds: Rect) -> bool {
        // Sliver bounds are interpreted as cross-axis width by main-axis height.
        self.position.main_axis >= 0.0
            && self.position.main_axis < bounds.height()
            && self.position.cross_axis >= 0.0
            && self.position.cross_axis < bounds.width()
    }

    fn hit_test_child(&mut self, index: usize, position: MainAxisPosition) -> bool {
        match self.child_callback.as_mut() {
            Some(callback) => callback(index, Some(position), None),
            None => false,
        }
    }

    fn hit_test_child_at_layout_offset(&mut self, index: usize) -> bool {
        match self.child_callback.as_mut() {
            Some(callback) => callback(index, None, None),
            None => false,
        }
    }

    fn push_transform(&mut self, _transform: Matrix4) {
        // Slivers typically use main axis offset instead of full transforms
    }

    fn pop_transform(&mut self) {
        // No-op for basic sliver hit test
    }
}
