//! Sliver protocol for scrollable viewport layout: [`SliverProtocol`]
//! (`SliverConstraints` in, `SliverGeometry` out, hit-tested at a
//! [`MainAxisPosition`]), what the layout walk answers a sliver with, and what a sliver parent
//! learns about the children it builds and measures ([`ChildLayout`], [`BoxChildSize`]).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Size};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    parent_data::ParentData,
    protocol::{
        box_protocol::BoxChildIntrinsicCallback,
        erased_layout::{
            DegradationProbe, ErasedLayoutContext, LazyHostRecord, LeafLayoutContext,
            ProvisionalProbe,
        },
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

    fn erase_leaf<'a, 'text: 'a>(
        leaf: &'a mut LeafLayoutContext<'text, Self>,
    ) -> &'a mut <Self as Protocol>::ErasedLayoutContext<'a> {
        leaf
    }
}

impl Protocol for SliverProtocol {
    type Constraints = SliverConstraints;
    type Geometry = SliverGeometry;
    type Position = MainAxisPosition;

    // Protocol-layout-erasure: sanctioned erased layout-context boundary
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
}

/// Callback type for synchronous sliver child layout, driven by a sliver parent's layout or,
/// across protocols, by a box parent's `layout_sliver_child()`: it drives leaf layout on the
/// child through the pre-acquired pipeline subtree-borrow pool.
pub(crate) type SliverChildLayoutCallback<'a> =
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
/// to another thread. `assert_not_impl_any!(...: Send, Sync)` holds that of it and of the private
/// `SubtreeArena`, `LayoutFrame` and `EnteredNode` in `pipeline::owner::subtree_arena` and
/// `storage::node_slab`.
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

/// What the layout walk answers a sliver with beyond [`ErasedLayoutContext`]: its box children,
/// and the children it asks for and lets go of.
///
/// [`SliverLayoutContext`](crate::context::SliverLayoutContext) is what a render object sees of
/// it.
pub trait ErasedSliverLayoutContext: ErasedLayoutContext<SliverProtocol> {
    /// When the walk served sliver child `index`'s last committed geometry
    /// instead of laying it out (because the child is layout-poisoned),
    /// returns the constraints that served geometry was computed under;
    /// returns `None` when the child laid out in this pass or never
    /// committed a layout.
    fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints>;

    /// Lays out box child `index` and says whether the child produced its size or the walk
    /// substituted one (see [`BoxChildSize`]).
    fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize>;

    /// Asks box child `index` for an intrinsic dimension.
    fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64>;

    /// Records a request to build the child of `logical_index`.
    ///
    /// The element tree decides what to build and at which dense slot to insert it. The request
    /// waits in the walk's sink; once the walk has released its borrows the pipeline moves it to
    /// `PipelineOwner::take_pending_child_requests`, which the binding layer serves between two
    /// layout passes of the same frame.
    fn request_child_build(&mut self, logical_index: usize) -> ChildLayout;

    /// Records the band `[first, last)` of children this sliver keeps; the element side evicts
    /// the rest between two layout passes of the frame.
    fn emit_retain_band(&mut self, first: usize, last: usize);
}

impl ErasedSliverLayoutContext for LeafLayoutContext<'_, SliverProtocol> {
    fn served_child_constraints(&self, _index: usize) -> Option<SliverConstraints> {
        None
    }

    fn measure_box_child(
        &mut self,
        _index: usize,
        _constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        Ok(BoxChildSize::StandIn(Size::ZERO))
    }

    fn box_child_intrinsic(
        &mut self,
        _index: usize,
        _dimension: IntrinsicDimension,
        _extent: f64,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// No sink is wired outside the pipeline's walk.
    fn request_child_build(&mut self, _logical_index: usize) -> ChildLayout {
        ChildLayout::Unwired
    }

    fn emit_retain_band(&mut self, _first: usize, _last: usize) {}
}

/// Per-child layout state with parent-data-erased storage for the sliver
/// production layout walk.
#[derive(Debug)]
pub(crate) struct ErasedSliverChildState {
    /// Render ID of this child.
    pub(crate) id: RenderId,
    /// Computed sliver geometry after layout (`None` before `layout_child` runs).
    pub(crate) geometry: Option<SliverGeometry>,
    /// Position offset set by parent.
    pub(crate) offset: Offset,
    /// Whether the parent laid this child out during this pass — see the box
    /// protocol's `ErasedChildState::laid_out_this_pass`, which this mirrors.
    pub(crate) laid_out_this_pass: bool,
    /// Parent data, created on demand by the typed bridge.
    pub(crate) parent_data: Option<Box<dyn ParentData>>,
    /// The constraints of the last committed layout, set when `layout_child`
    /// served that layout's geometry instead of laying the child out.
    pub(crate) served_constraints: Option<SliverConstraints>,
}

impl ErasedSliverChildState {
    /// Creates an empty child slot.
    #[must_use]
    pub(crate) fn new(id: RenderId) -> Self {
        Self {
            id,
            geometry: None,
            offset: Offset::ZERO,
            laid_out_this_pass: false,
            parent_data: None,
            served_constraints: None,
        }
    }
}

/// Walk-side callback for laying out a sliver child: its geometry, and, when
/// the walk served the geometry of the child's last committed layout instead
/// of laying it out, the constraints of that layout.
pub(crate) type DriverSliverChildLayoutCallback<'a> =
    &'a dyn Fn(
        RenderId,
        SliverConstraints,
    ) -> crate::error::RenderResult<(SliverGeometry, Option<SliverConstraints>)>;

/// What the layout walk answers a sliver with: the slots of its children, the walk's own routes
/// to them, and the sinks its requests go to.
pub(crate) struct DriverSliverLayoutContext<'ctx> {
    pub(crate) constraints: SliverConstraints,
    pub(crate) children: &'ctx mut [ErasedSliverChildState],
    pub(crate) degradation: DegradationProbe<'ctx>,
    pub(crate) provisional: ProvisionalProbe<'ctx>,
    pub(crate) lazy_host: LazyHostRecord<'ctx>,
    pub(crate) layout_child: DriverSliverChildLayoutCallback<'ctx>,
    pub(crate) layout_box_child: ErasedBoxChildLayoutCallback<'ctx>,
    pub(crate) box_child_intrinsic: BoxChildIntrinsicCallback<'ctx>,
    /// The sliver being laid out: the parent the two sinks record its requests under.
    pub(crate) node_id: RenderId,
    /// `(sliver, logical index)` of the children asked for in this walk.
    pub(crate) pending_child_requests: &'ctx std::cell::RefCell<Vec<(RenderId, usize)>>,
    /// `(sliver, first, last)` of the bands kept in this walk. The render side never disposes of
    /// a child itself: the element side evicts what lies outside the band, so a slot of the arena
    /// is not removed twice.
    pub(crate) pending_retain_bands: &'ctx std::cell::RefCell<Vec<(RenderId, usize, usize)>>,
}

impl std::fmt::Debug for DriverSliverLayoutContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The callbacks are live closures over the walk, and a sink may be borrowed; report ids
        // and child state.
        f.debug_struct("DriverSliverLayoutContext")
            .field("constraints", &self.constraints)
            .field("children", &self.children)
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl DriverSliverLayoutContext<'_> {
    fn child_id(&self, index: usize) -> Option<RenderId> {
        self.children.get(index).map(|slot| slot.id)
    }
}

impl ErasedLayoutContext<SliverProtocol> for DriverSliverLayoutContext<'_> {
    fn constraints(&self) -> SliverConstraints {
        self.constraints
    }

    fn child_count(&self) -> usize {
        self.children.len()
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(SliverGeometry::ZERO);
        };
        let (geometry, served_constraints) = (self.layout_child)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.geometry = Some(geometry);
            slot.served_constraints = served_constraints;
        }
        Ok(geometry)
    }

    fn child_geometry(&self, index: usize) -> Option<&SliverGeometry> {
        self.children.get(index)?.geometry.as_ref()
    }

    fn position_child(&mut self, index: usize, offset: Offset) {
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.offset = offset;
        }
    }

    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData> {
        self.children.get(index)?.parent_data.as_deref()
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
        // The slots of one node share its parent data type, so the first filled one answers.
        self.children
            .iter()
            .find_map(|slot| slot.parent_data.as_deref())
            .map(|pd| (pd as &dyn std::any::Any).type_id())
    }

    fn descendant_layout_degraded(&self) -> bool {
        self.degradation.degraded()
    }

    fn note_provisional_layout(&mut self) {
        self.provisional.note();
    }

    fn descendant_layout_provisional(&self) -> bool {
        self.provisional.provisional()
    }

    fn serves_lazy_children(&self) -> bool {
        true
    }

    fn note_lazy_demand(&mut self) {
        self.lazy_host.note();
    }
}

impl ErasedSliverLayoutContext for DriverSliverLayoutContext<'_> {
    fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints> {
        self.children.get(index)?.served_constraints
    }

    fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(BoxChildSize::StandIn(Size::ZERO));
        };
        // A box child has no sliver geometry to record, but it was laid out in this pass, and the
        // paint gate cannot tell the two reasons for an unmarked slot apart. A substituted size
        // marks the slot too: the child's last committed geometry is what paint shows.
        let size = (self.layout_box_child)(child_id, constraints)?;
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
        let Some(child_id) = self.child_id(index) else {
            return Ok(0.0);
        };
        (self.box_child_intrinsic)(child_id, dimension, extent)
    }

    fn request_child_build(&mut self, logical_index: usize) -> ChildLayout {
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
