//! Box protocol for 2D cartesian layout: [`BoxProtocol`] (`BoxConstraints` in, `Size` out,
//! hit-tested at an `Offset`) and what the layout walk answers a box with.

use flui_foundation::RenderId;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Size};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    layout::Room,
    parent_data::ParentData,
    pipeline::{TextContextMut, TextSource, lend_text},
    protocol::{
        erased_layout::{
            DegradationProbe, ErasedLayoutContext, LazyHostRecord, LeafLayoutContext,
            ProvisionalProbe,
        },
        protocol::{Protocol, sealed},
        sliver_protocol::{BoxChildLayoutCallback, SliverChildLayoutCallback},
    },
};

// ============================================================================
// BOX PROTOCOL
// ============================================================================

/// Box protocol using 2D constraints and sizes.
///
/// This is the most common protocol for 2D layout with width/height
/// constraints. Used by most widgets: containers, buttons, text, images, etc.
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the name of a protocol, with no state"
)]
pub struct BoxProtocol;

impl sealed::Sealed for BoxProtocol {
    fn entry(node: &crate::storage::RenderNode) -> Option<&crate::storage::RenderEntry<Self>> {
        node.as_box()
    }

    fn entry_mut(
        node: &mut crate::storage::RenderNode,
    ) -> Option<&mut crate::storage::RenderEntry<Self>> {
        node.as_box_mut()
    }

    fn erase_leaf<'a, 'text: 'a>(
        leaf: &'a mut LeafLayoutContext<'text, Self>,
    ) -> &'a mut <Self as Protocol>::ErasedLayoutContext<'a> {
        leaf
    }
}

impl Protocol for BoxProtocol {
    type Constraints = BoxConstraints;
    type Geometry = Size;
    type Position = Offset;

    // Protocol-layout-erasure: sanctioned erased layout-context boundary
    type ErasedLayoutContext<'ctx> = dyn ErasedBoxLayoutContext + 'ctx;

    type LayoutCache = crate::storage::BoxLayoutCache;
    type LayoutRecord = crate::storage::BoxLayoutRecord;

    fn name() -> &'static str {
        "box"
    }

    fn default_geometry() -> Size {
        Size::ZERO
    }

    fn validate_constraints(constraints: &BoxConstraints) -> bool {
        constraints.is_normalized()
    }

    /// Marks a node a relayout boundary when its constraints are tight or it is the root: its
    /// size then follows from the constraints whatever its content does.
    fn bootstrap_relayout_boundary(state: &crate::storage::RenderState<Self>, has_parent: bool) {
        state.compute_relayout_boundary(has_parent);
    }

    /// A node's own committed size must be finite and satisfy the
    /// constraints it was laid out under. A render object that needs to overflow passes modified
    /// constraints down to its children — its own size still stays in range,
    /// so this catches the silent-commit of an infinite or constraint-
    /// violating size at the source.
    fn debug_assert_layout_output(constraints: &BoxConstraints, geometry: &Size) {
        debug_assert!(
            geometry.width.is_finite() && geometry.height.is_finite(),
            "layout produced a non-finite size {geometry:?} under {constraints:?}: a \
             render object returned inf/NaN — constrain the result before returning it",
        );
        debug_assert!(
            constraints.is_satisfied_by(*geometry),
            "layout produced size {geometry:?} that violates its constraints \
             {constraints:?}: a node's own size must satisfy the constraints it was \
             given — pass modified constraints to children instead of overflowing the \
             node's own size",
        );
    }

    /// Runtime counterpart to [`Self::debug_assert_layout_output`] — surfaces
    /// the same violation as
    /// [`RenderError::InvalidGeometry`](crate::error::RenderError::InvalidGeometry)
    /// so bad sizes fail the frame instead of committing silently.
    fn validate_layout_output(
        render_object: &'static str,
        constraints: &BoxConstraints,
        geometry: &Size,
    ) -> crate::error::RenderResult<()> {
        if !geometry.width.is_finite() || !geometry.height.is_finite() {
            return Err(crate::error::RenderError::invalid_geometry(
                render_object,
                "non-finite width or height",
            ));
        }
        if !constraints.is_satisfied_by(*geometry) {
            return Err(crate::error::RenderError::invalid_geometry(
                render_object,
                "size does not satisfy layout constraints",
            ));
        }
        Ok(())
    }
}

/// Walk-side callback for reading what a sliver child committed in its last
/// layout; see [`ErasedBoxLayoutContext::settled_sliver_child`].
pub(crate) type SettledSliverCallback<'a> =
    &'a dyn Fn(flui_foundation::RenderId) -> Option<(SliverConstraints, SliverGeometry)>;

/// Callback for reading a laid-out child's actual baseline distance.
///
/// Called after `layout_child` when a parent needs the post-layout baseline
/// position (e.g. `RenderBaseline`, flex baseline cross-axis alignment).
pub(crate) type ActualBaselineChildCallback<'a> =
    &'a dyn Fn(
        flui_foundation::RenderId,
        crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>>;

/// Callback for querying a box child's intrinsic dimensions from within its
/// parent's `perform_layout`, a box parent's or a sliver parent's.
///
/// Called by `RenderIntrinsicWidth` / `RenderIntrinsicHeight` to measure the
/// child's intrinsic extent before committing to a layout size.  The callback
/// routes through the owner's private `subtree_arena`'s
/// `box_intrinsic_query_borrowed` — the same pre-acquired subtree pool used by
/// the sliver→box intrinsic path — so no fresh `&mut RenderTree` is needed.
///
/// The `extent` argument carries the cross-axis extent (height for width
/// queries, width for height queries).
///
/// Returns `0.0` when the callback cannot route the query (out-of-bounds index,
/// error in child layout).
pub(crate) type BoxChildIntrinsicCallback<'a> = &'a dyn Fn(
    flui_foundation::RenderId,
    crate::storage::IntrinsicDimension,
    f64,
) -> crate::error::RenderResult<f64>;

/// Callback for the size a box child would take in a room, which may ask about its content.
pub(crate) type BoxChildQuestionCallback<'a> =
    &'a dyn Fn(flui_foundation::RenderId, Room) -> crate::error::RenderResult<Size>;

/// What the layout walk answers a box with beyond [`ErasedLayoutContext`]: text to measure with,
/// the display's scale, and the questions only a box parent asks of its children.
///
/// [`BoxLayoutContext`](crate::context::BoxLayoutContext) is what a render object sees of it.
pub trait ErasedBoxLayoutContext: ErasedLayoutContext<BoxProtocol> {
    /// Lends the pipeline's shared text resource for this context's measurement.
    /// The loan borrows this mutable capability, preventing child queries
    /// through it until the loan ends. Independently held resource aliases
    /// return [`crate::error::RenderError::TextContextBusy`].
    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>>;

    /// The presentation's device pixel ratio, for a width or an inset this
    /// node resolves in layout (ADR-0425 §5). The read records the node, so
    /// [`PipelineOwner::set_device_pixel_ratio`](crate::pipeline::PipelineOwner::set_device_pixel_ratio)
    /// lays it out again when the ratio changes.
    fn device_pixel_ratio(&self) -> DevicePixelRatio;

    /// Lays out sliver child `index` and answers its geometry.
    fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry>;

    /// The constraints and geometry of sliver child `index`'s last layout,
    /// when a parent may use them instead of laying the child out: the child
    /// owes no layout, and neither it nor anything below it failed in the last
    /// one. A child
    /// served over a failed descendant would hide the failure, since a layout
    /// that is not run reports nothing.
    fn settled_sliver_child(&self, index: usize) -> Option<(SliverConstraints, SliverGeometry)>;

    /// Distance from the top of child `index` to its first baseline of
    /// `baseline` kind, after the child has been laid out in this walk.
    fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>>;

    /// Asks box child `index` for an intrinsic dimension. `extent` is a height for the two
    /// widths and a width for the two heights.
    fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64>;

    /// The size box child `index` would take in `room`, which may ask about its content.
    fn ask_child(&mut self, index: usize, room: Room) -> crate::error::RenderResult<Size>;

    /// Hides child `index` until
    /// [`position_child`](ErasedLayoutContext::position_child) shows it.
    fn leave_out_child(&mut self, index: usize);

    /// Says that this node's layout wrote state `compute_dry_layout` or
    /// `compute_dry_baseline` reads, so the dry answers cached on this node
    /// and its ancestors are dropped.
    fn invalidate_dry_cache(&mut self);
}

impl ErasedBoxLayoutContext for LeafLayoutContext<'_, BoxProtocol> {
    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        lend_text(self.text)
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        crate::pipeline::read_ratio(self.text)
    }

    fn layout_sliver_child(
        &mut self,
        _index: usize,
        _constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        Ok(SliverGeometry::ZERO)
    }

    fn settled_sliver_child(&self, _index: usize) -> Option<(SliverConstraints, SliverGeometry)> {
        None
    }

    fn child_distance_to_actual_baseline(
        &self,
        _index: usize,
        _baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    fn child_intrinsic(
        &mut self,
        _index: usize,
        _dimension: crate::storage::IntrinsicDimension,
        _extent: f64,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    fn ask_child(&mut self, _index: usize, room: Room) -> crate::error::RenderResult<Size> {
        Ok(room.clamp(Size::ZERO))
    }

    fn leave_out_child(&mut self, _index: usize) {}

    fn invalidate_dry_cache(&mut self) {
        self.dry_cache_invalidated = true;
    }
}

/// What a layout has said of one child so far, committed after the geometry of the parent validates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildStanding {
    /// Nothing: a child some layout has placed before is no longer shown, and one that none has is.
    Unmentioned,
    /// Laid out or positioned, and so shown. Laying out is enough: a dozen single-child boxes never
    /// position their child, whose offset is zero.
    Shown,
    /// Left out by name, and not shown whatever was before.
    LeftOut,
}

/// What the walk holds for one child of the box it lays out.
///
/// The walk visits `dyn RenderObject` nodes and cannot name the parent data type of a parent, so
/// the slot is an `Option<Box<dyn ParentData>>`, which the typed context fills with
/// `T::ParentData::default()` at the first write
/// ([`ErasedLayoutContext::child_parent_data_dyn_or_insert`]).
#[derive(Debug)]
pub(crate) struct ErasedChildState {
    /// Render ID of this child.
    pub(crate) id: flui_foundation::RenderId,
    /// The size this pass's `layout_child` gave the child; `None` until it lays the child out.
    pub(crate) size: Option<Size>,
    /// Position offset set by parent.
    pub(crate) offset: Offset,
    /// Whether the parent shows this child, which paint, hit testing and semantics read as the
    /// child's placed generation beside the parent's own (`RenderState::was_placed_by`).
    pub(crate) standing: ChildStanding,
    /// Whether this pass laid the child out.
    pub(crate) is_sized: bool,
    /// Whether it did more than once (`RenderFlags::SIZED_AGAIN`).
    pub(crate) is_sized_again: bool,
    /// Parent data, created on demand by the typed bridge.
    pub(crate) parent_data: Option<Box<dyn ParentData>>,
}

// A parent of thousands of children writes one of these for each, every time it is laid out.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<ErasedChildState>() <= 72);

impl ErasedChildState {
    /// Records a layout of the child in this pass.
    fn note_sized(&mut self) {
        self.is_sized_again |= self.is_sized;
        self.is_sized = true;
    }

    /// Creates an empty child slot.
    #[must_use]
    pub(crate) fn new(id: flui_foundation::RenderId) -> Self {
        Self {
            id,
            size: None,
            offset: Offset::ZERO,
            standing: ChildStanding::Unmentioned,
            is_sized: false,
            is_sized_again: false,
            parent_data: None,
        }
    }
}

/// What the layout walk answers a box that has children with: the slots of its children and the
/// walk's own routes to them.
pub(crate) struct DriverBoxLayoutContext<'ctx> {
    pub(crate) constraints: BoxConstraints,
    pub(crate) children: &'ctx mut [ErasedChildState],
    pub(crate) degradation: DegradationProbe<'ctx>,
    pub(crate) provisional: ProvisionalProbe<'ctx>,
    pub(crate) lazy_host: LazyHostRecord<'ctx>,
    pub(crate) layout_child: BoxChildLayoutCallback<'ctx>,
    pub(crate) actual_baseline: ActualBaselineChildCallback<'ctx>,
    pub(crate) layout_sliver_child: SliverChildLayoutCallback<'ctx>,
    pub(crate) settled_sliver: SettledSliverCallback<'ctx>,
    pub(crate) child_intrinsic: BoxChildIntrinsicCallback<'ctx>,
    pub(crate) ask_child: BoxChildQuestionCallback<'ctx>,
    /// The UI runtime's text context, lent to the node this context lays out.
    pub(crate) text: TextSource<'ctx>,
    /// Set when the node's layout writes state read by `compute_dry_layout`
    /// or `compute_dry_baseline`.
    pub(crate) dry_cache_invalidated: bool,
}

impl std::fmt::Debug for DriverBoxLayoutContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The callbacks are live closures over the walk; report constraints and child state.
        f.debug_struct("DriverBoxLayoutContext")
            .field("constraints", &self.constraints)
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}

impl DriverBoxLayoutContext<'_> {
    fn child_id(&self, index: usize) -> Option<RenderId> {
        self.children.get(index).map(|slot| slot.id)
    }
}

impl ErasedLayoutContext<BoxProtocol> for DriverBoxLayoutContext<'_> {
    fn constraints(&self) -> BoxConstraints {
        self.constraints
    }

    fn child_count(&self) -> usize {
        self.children.len()
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(Size::ZERO);
        };
        let size = (self.layout_child)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.standing = ChildStanding::Shown;
            slot.note_sized();
            slot.size = Some(size);
        }
        Ok(size)
    }

    fn child_geometry(&self, index: usize) -> Option<&Size> {
        self.children.get(index)?.size.as_ref()
    }

    fn position_child(&mut self, index: usize, offset: Offset) {
        if let Some(slot) = self.children.get_mut(index) {
            slot.standing = ChildStanding::Shown;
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

impl ErasedBoxLayoutContext for DriverBoxLayoutContext<'_> {
    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        lend_text(self.text)
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        crate::pipeline::read_ratio(self.text)
    }

    fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(SliverGeometry::ZERO);
        };
        let geometry = (self.layout_sliver_child)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.standing = ChildStanding::Shown;
            slot.note_sized();
        }
        Ok(geometry)
    }

    fn settled_sliver_child(&self, index: usize) -> Option<(SliverConstraints, SliverGeometry)> {
        (self.settled_sliver)(self.child_id(index)?)
    }

    fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(None);
        };
        (self.actual_baseline)(child_id, baseline)
    }

    fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(0.0);
        };
        (self.child_intrinsic)(child_id, dimension, extent)
    }

    fn ask_child(&mut self, index: usize, room: Room) -> crate::error::RenderResult<Size> {
        let Some(child_id) = self.child_id(index) else {
            return Ok(room.clamp(Size::ZERO));
        };
        (self.ask_child)(child_id, room)
    }

    fn leave_out_child(&mut self, index: usize) {
        if let Some(slot) = self.children.get_mut(index) {
            slot.standing = ChildStanding::LeftOut;
        }
    }

    fn invalidate_dry_cache(&mut self) {
        self.dry_cache_invalidated = true;
    }
}
