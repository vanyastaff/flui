//! Sliver protocol for scrollable viewport layout: [`SliverProtocol`]
//! (`SliverConstraints` in, `SliverGeometry` out, hit-tested at a
//! [`MainAxisPosition`]), what the layout walk answers a sliver with, and what a sliver parent
//! learns about the children it builds and measures ([`ChildLayout`], [`BoxChildSize`]).

use flui_foundation::RenderId;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Size};

use super::box_protocol::ChildStanding;
use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    parent_data::ParentData,
    pipeline::TextSource,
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
#[expect(
    clippy::exhaustive_structs,
    reason = "the name of a protocol, with no state"
)]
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

/// What a lazy render object may assume of a child it lacks, as
/// [`DemandPass::want`](crate::lazy::DemandPass::want) answers it.
///
/// `#[non_exhaustive]`: an outcome may still be added, such as one for a child whose build is
/// under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChildLayout {
    /// The child is wanted. Its host builds it before a later pass, in this frame where the
    /// host's cap allows it, and the object uses its estimate until then.
    Scheduled,
    /// The host has no child for this key: its builder declined it. For a list that is the end
    /// of its data.
    NoChild,
    /// No pipeline lays the object out, so nothing serves what it asks for. It is no
    /// [`NoChild`](Self::NoChild): an object that took it for the end of the data would show an
    /// empty list where its wiring is at fault.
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

/// What the layout walk answers a sliver with beyond [`ErasedLayoutContext`]: its box children.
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

    /// The presentation's device pixel ratio; the read records the node, so a change of ratio
    /// lays it out again.
    fn device_pixel_ratio(&self) -> DevicePixelRatio;

    /// Positions child `index` as [`position_child`](ErasedLayoutContext::position_child) does,
    /// under `transform` about its own origin.
    fn place_child_under(&mut self, index: usize, offset: Offset, transform: Matrix4);

    /// Leaves child `index` unplaced by this pass, whatever the pass did with it before.
    fn unplace_child(&mut self, index: usize);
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

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        crate::pipeline::read_ratio(self.text)
    }

    fn place_child_under(&mut self, _index: usize, _offset: Offset, _transform: Matrix4) {}

    fn unplace_child(&mut self, _index: usize) {}
}

/// What a sliver's layout has decided so far about the transform one child is placed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StagedTransform {
    /// The pass has not positioned the child: it keeps the transform it is placed under, as it
    /// keeps its offset.
    Kept,
    /// The child is placed under no transform.
    Cleared,
    /// The child is placed under the transform the walk staged at this index.
    Staged(usize),
    /// The placement asked for was refused: the child is not placed by this pass.
    Unplaced,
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
    /// The transform set by parent beside the offset.
    pub(crate) transform: StagedTransform,
    /// Whether the parent shows this child: see the box
    /// protocol's `ErasedChildState::standing`, which this mirrors.
    pub(crate) standing: ChildStanding,
    /// Whether this pass laid the child out.
    pub(crate) is_sized: bool,
    /// Whether it did more than once (`RenderFlags::SIZED_AGAIN`).
    pub(crate) is_sized_again: bool,
    /// Parent data, created on demand by the typed bridge.
    pub(crate) parent_data: Option<Box<dyn ParentData>>,
    /// The constraints of the last committed layout, set when `layout_child`
    /// served that layout's geometry instead of laying the child out.
    pub(crate) served_constraints: Option<SliverConstraints>,
}

impl ErasedSliverChildState {
    /// Records a layout of the child in this pass.
    fn note_sized(&mut self) {
        self.is_sized_again |= self.is_sized;
        self.is_sized = true;
    }

    /// Creates an empty child slot.
    #[must_use]
    pub(crate) fn new(id: RenderId) -> Self {
        Self {
            id,
            geometry: None,
            offset: Offset::ZERO,
            transform: StagedTransform::Kept,
            standing: ChildStanding::Unmentioned,
            is_sized: false,
            is_sized_again: false,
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

/// What the layout walk answers a sliver with: the slots of its children, and the walk's own routes
/// to them.
pub(crate) struct DriverSliverLayoutContext<'ctx> {
    pub(crate) constraints: SliverConstraints,
    pub(crate) children: &'ctx mut [ErasedSliverChildState],
    /// The matrices of the children this pass staged a transform for, at the index each one's
    /// [`StagedTransform::Staged`] names.
    pub(crate) transforms: &'ctx mut Vec<Matrix4>,
    pub(crate) text: TextSource<'ctx>,
    pub(crate) degradation: DegradationProbe<'ctx>,
    pub(crate) provisional: ProvisionalProbe<'ctx>,
    pub(crate) lazy_host: LazyHostRecord<'ctx>,
    pub(crate) layout_child: DriverSliverChildLayoutCallback<'ctx>,
    pub(crate) layout_box_child: ErasedBoxChildLayoutCallback<'ctx>,
    pub(crate) box_child_intrinsic: BoxChildIntrinsicCallback<'ctx>,
}

impl std::fmt::Debug for DriverSliverLayoutContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The callbacks are live closures over the walk; report ids
        // and child state.
        f.debug_struct("DriverSliverLayoutContext")
            .field("constraints", &self.constraints)
            .field("children", &self.children)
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
            slot.standing = ChildStanding::Shown;
            slot.note_sized();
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
            slot.standing = ChildStanding::Shown;
            slot.offset = offset;
            slot.transform = StagedTransform::Cleared;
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

    fn descendant_failures(&self) -> u64 {
        self.degradation.count()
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
            slot.standing = ChildStanding::Shown;
            slot.note_sized();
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

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        crate::pipeline::read_ratio(self.text)
    }

    fn place_child_under(&mut self, index: usize, offset: Offset, transform: Matrix4) {
        let Some(slot) = self.children.get_mut(index) else {
            return;
        };
        slot.standing = ChildStanding::Shown;
        slot.offset = offset;
        // A child placed again in one pass writes over the matrix it staged first.
        if let StagedTransform::Staged(at) = slot.transform {
            self.transforms[at] = transform;
        } else {
            slot.transform = StagedTransform::Staged(self.transforms.len());
            self.transforms.push(transform);
        }
    }

    fn unplace_child(&mut self, index: usize) {
        if let Some(slot) = self.children.get_mut(index) {
            slot.transform = StagedTransform::Unplaced;
        }
    }
}

/// Main axis position for sliver hit testing.
#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::exhaustive_structs, reason = "a point has two coordinates")]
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
