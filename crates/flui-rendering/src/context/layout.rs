//! [`LayoutContext`]: what a render object lays out through.
//!
//! # Example
//!
//! ```
//! # use flui_foundation::Variable;
//! # use flui_foundation::geometry::{Offset, Size};
//! # use flui_rendering::context::BoxLayoutContext;
//! # use flui_rendering::parent_data::BoxParentData;
//! # use flui_rendering::traits::RenderBox;
//! # use flui_rendering::{PaintContext, RenderResult};
//! # #[derive(Debug, Default)]
//! # struct Column;
//! # impl flui_foundation::inspect::Inspect for Column {
//! #     fn kind(&self) -> &'static str { "Column" }
//! #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
//! # }
//! # impl RenderBox for Column {
//! #     type Arity = Variable;
//! #     type ParentData = BoxParentData;
//! #     fn paint(&self, _ctx: &mut PaintContext<'_, Variable>) {}
//! fn perform_layout(
//!     &mut self,
//!     ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
//! ) -> RenderResult<Size> {
//!     let constraints = *ctx.constraints();
//!
//!     // Lay children out with loose constraints, stacked vertically.
//!     let child_constraints = ctx.loosen();
//!     let mut y_offset = 0.0;
//!     for i in 0..ctx.child_count() {
//!         let child_size = ctx.layout_child(i, child_constraints)?;
//!         ctx.position_child(i, Offset::new(0.0, y_offset));
//!         y_offset += child_size.height;
//!     }
//!
//!     Ok(constraints.constrain(Size::new(constraints.max_width, y_offset)))
//! }
//! # }
//! ```

use std::marker::PhantomData;

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::{Arity, Exact, Fin, NonLeafArity};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    error::NonFinitePlacement,
    lazy::{DemandPass, LazyDemand, LazyKey},
    parent_data::ParentData,
    protocol::{BoxChildSize, BoxProtocol, ErasedLayoutContext, Protocol, SliverProtocol},
    storage::IntrinsicDimension,
};

// ============================================================================
// LAYOUT CONTEXT
// ============================================================================

/// What a render object lays out through: the constraints it was given, its children, and the
/// questions its protocol lets it ask of them.
///
/// It is one borrow of the layout walk's own answers ([`Protocol::ErasedLayoutContext`]) with the
/// arity and the parent data type of the node, which the walk cannot name.
pub struct LayoutContext<'ctx, P: Protocol, A: Arity, PD: ParentData + Default> {
    /// Kept beside the walk so that [`Self::constraints`] lends them.
    constraints: P::Constraints,
    // Protocol-layout-erasure: sanctioned erased layout-context boundary
    walk: &'ctx mut P::ErasedLayoutContext<'ctx>,
    _node: PhantomData<(A, PD)>,
}

impl<P: Protocol, A: Arity, PD: ParentData + Default> std::fmt::Debug
    for LayoutContext<'_, P, A, PD>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The walk holds live callbacks; report the constraints alone.
        f.debug_struct("LayoutContext")
            .field("constraints", &self.constraints)
            .finish_non_exhaustive()
    }
}

impl<'ctx, P: Protocol, A: Arity, PD: ParentData + Default> LayoutContext<'ctx, P, A, PD> {
    /// The typed view of `walk` for a node of arity `A` whose children carry `PD`.
    pub(crate) fn from_erased(walk: &'ctx mut P::ErasedLayoutContext<'ctx>) -> Self {
        const { A::VALID };
        debug_assert!(
            walk.parent_data_type_id()
                .is_none_or(|held| held == std::any::TypeId::of::<PD>()),
            "LayoutContext::from_erased: the children hold parent data of another type than {}",
            std::any::type_name::<PD>(),
        );
        Self {
            constraints: walk.constraints(),
            walk,
            _node: PhantomData,
        }
    }

    // ════════════════════════════════════════════════════════════════════════
    // CONSTRAINT ACCESS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the layout constraints from parent.
    pub fn constraints(&self) -> &P::Constraints {
        &self.constraints
    }

    // ════════════════════════════════════════════════════════════════════════
    // WHAT A PASS LEAVES FOR ITS ANCESTORS
    // ════════════════════════════════════════════════════════════════════════

    /// Whether a descendant's layout was degraded during this node's pass:
    /// a layout that failed and handed its caller a stand-in, or a poisoned
    /// node that served one, at any depth.
    ///
    /// A parent that must not act on a stand-in asks before it commits: the
    /// viewports publish no scroll dimensions from a degraded pass, so a
    /// broken child cannot move the user's scroll offset.
    #[must_use]
    pub fn descendant_layout_degraded(&self) -> bool {
        self.walk.descendant_failures() > 0
    }

    /// Marks this node's layout pass as provisional (for example, a layout
    /// builder whose child build is still pending in this frame's fixpoint),
    /// so an enclosing viewport withholds publishing scroll dimensions until
    /// the real child is laid out.
    #[inline]
    pub fn note_provisional_layout(&mut self) {
        self.walk.note_provisional_layout();
    }

    /// Whether a descendant (or this node) marked its layout provisional during
    /// this node's pass.
    #[must_use]
    pub fn descendant_layout_provisional(&self) -> bool {
        self.walk.descendant_layout_provisional()
    }

    // ════════════════════════════════════════════════════════════════════════
    // CHILDREN BUILT ON DEMAND
    // ════════════════════════════════════════════════════════════════════════

    /// Opens this pass's statement of the children the node wants built, over the demand the
    /// render object holds (see [`crate::lazy`]).
    ///
    /// The pass changes nothing until [`Self::retain`] commits it: a layout that returns early
    /// or unwinds leaves the last committed demand as it was.
    pub fn demand_pass<'d, K: LazyKey>(
        &mut self,
        demand: &'d mut LazyDemand<K>,
    ) -> DemandPass<'d, K> {
        DemandPass::open(demand, self.walk.serves_lazy_children())
    }

    /// Commits `pass` with `region`, the keys the node keeps built, as the whole of its demand:
    /// a wanted key outside the region is dropped, and the node is recorded for its host, which
    /// evicts the children the region does not contain and builds the wanted ones between two
    /// layout passes of the frame. States nothing when no pipeline lays the node out.
    pub fn retain<K: LazyKey>(&mut self, pass: DemandPass<'_, K>, region: K::Region) {
        if pass.commit(region) {
            self.walk.note_lazy_demand();
        }
    }
}

// ============================================================================
// ARITY-GATED CHILD OPERATIONS (NON-LEAF ONLY)
// ============================================================================

impl<P: Protocol, A: NonLeafArity, PD: ParentData + Default> LayoutContext<'_, P, A, PD> {
    /// Gets the number of children.
    pub fn child_count(&self) -> usize {
        self.walk.child_count()
    }

    /// Checks if there are any children.
    pub fn has_children(&self) -> bool {
        self.child_count() > 0
    }

    /// Iterates over all children indices.
    pub fn children(&self) -> impl Iterator<Item = usize> {
        0..self.child_count()
    }

    /// Layouts a child with given constraints.
    pub fn layout_child(
        &mut self,
        index: usize,
        constraints: P::Constraints,
    ) -> crate::error::RenderResult<P::Geometry> {
        self.walk.layout_child(index, constraints)
    }

    /// Positions a child at the given offset.
    pub fn position_child(&mut self, index: usize, offset: Offset) {
        self.walk.position_child(index, offset);
    }

    /// The geometry this pass laid child `index` out at: `None` for an index out of range and for
    /// a child the pass has not laid out yet.
    pub fn child_geometry(&self, index: usize) -> Option<&P::Geometry> {
        self.walk.child_geometry(index)
    }

    /// Gets a child's parent data.
    pub fn child_parent_data(&self, index: usize) -> Option<&PD> {
        self.walk
            .child_parent_data_dyn(index)
            .and_then(|data| data.downcast_ref::<PD>())
    }

    /// Gets mutable reference to child's parent data.
    pub fn child_parent_data_mut(&mut self, index: usize) -> Option<&mut PD> {
        self.walk
            .child_parent_data_dyn_or_insert(index, &|| Box::new(PD::default()))
            .and_then(|data| data.downcast_mut::<PD>())
    }
}

impl<P: Protocol, const N: usize, PD: ParentData + Default> LayoutContext<'_, P, Exact<N>, PD> {
    /// Lays out the bounded child slot `child` (`0..N`) under `constraints`.
    pub fn layout_exact_child(
        &mut self,
        child: Fin<N>,
        constraints: P::Constraints,
    ) -> crate::error::RenderResult<P::Geometry> {
        self.walk.layout_child(child.get(), constraints)
    }

    /// Positions the bounded child slot `child` (`0..N`) at `offset`.
    pub fn position_exact_child(&mut self, child: Fin<N>, offset: Offset) {
        self.walk.position_child(child.get(), offset);
    }

    /// Returns the geometry this pass laid bounded child `child` (`0..N`) out at.
    #[must_use]
    pub fn exact_child_geometry(&self, child: Fin<N>) -> Option<&P::Geometry> {
        self.walk.child_geometry(child.get())
    }

    /// Returns bounded child `child`'s (`0..N`) parent data.
    #[must_use]
    pub fn exact_child_parent_data(&self, child: Fin<N>) -> Option<&PD> {
        self.child_parent_data(child.get())
    }

    /// Returns a mutable reference to bounded child `child`'s (`0..N`) parent data.
    pub fn exact_child_parent_data_mut(&mut self, child: Fin<N>) -> Option<&mut PD> {
        self.child_parent_data_mut(child.get())
    }
}

// ============================================================================
// BOX-SPECIFIC EXTENSIONS
// ============================================================================

impl<A: Arity, PD: ParentData + Default> LayoutContext<'_, BoxProtocol, A, PD> {
    /// The presentation's device pixel ratio, for a border or stroke width
    /// this node resolves in layout (ADR-0425 §5), so the inset it lays a
    /// child out at and the band it paints are one number. Reading it records
    /// the node: a change of ratio lays the node out again and drops the dry
    /// layouts and intrinsics cached from the read.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio {
        self.walk.device_pixel_ratio()
    }

    /// Drops cached dry-layout and dry-baseline answers on this node and its
    /// ancestors once this layout pass finishes.
    ///
    /// Call this when `perform_layout` writes state that `compute_dry_layout`
    /// or `compute_dry_baseline` reads, so a dry query cached before this
    /// layout is not served with the replaced state.
    #[inline]
    pub fn invalidate_dry_cache(&mut self) {
        self.walk.invalidate_dry_cache();
    }

    /// The text context to measure with: the UI runtime's, lent through the
    /// pipeline for as long as the returned [`TextContextMut`](crate::TextContextMut)
    /// lives.
    ///
    /// Taken from `&mut self`, so a render object cannot lay out a child
    /// while it holds the loan.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::RenderError::TextContextBusy`] when an
    /// independently held loan already uses the runtime's shared resource.
    pub fn text(&mut self) -> crate::error::RenderResult<crate::TextContextMut<'_>> {
        self.walk.text()
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX CONSTRAINT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the minimum width constraint.
    #[must_use]
    pub fn min_width(&self) -> f64 {
        self.constraints.min_width
    }

    /// Gets the maximum width constraint.
    #[must_use]
    pub fn max_width(&self) -> f64 {
        self.constraints.max_width
    }

    /// Gets the minimum height constraint.
    #[must_use]
    pub fn min_height(&self) -> f64 {
        self.constraints.min_height
    }

    /// Gets the maximum height constraint.
    #[must_use]
    pub fn max_height(&self) -> f64 {
        self.constraints.max_height
    }

    /// Returns loosened constraints (min set to 0).
    #[must_use]
    pub fn loosen(&self) -> BoxConstraints {
        self.constraints.loosen()
    }

    /// Returns tightened constraints (min set to max for both dimensions).
    #[must_use]
    pub fn tighten(&self) -> BoxConstraints {
        let c = self.constraints;
        c.tighten(Some(c.max_width), Some(c.max_height))
    }

    /// Returns the smallest valid size.
    #[must_use]
    pub fn smallest(&self) -> Size {
        self.constraints.smallest()
    }

    /// Returns the largest valid size.
    #[must_use]
    pub fn biggest(&self) -> Size {
        self.constraints.biggest()
    }

    /// Checks if constraints are tight (exact size required).
    #[must_use]
    pub fn is_tight(&self) -> bool {
        self.constraints.is_tight()
    }

    /// Constrains a size to these constraints.
    #[must_use]
    pub fn constrain(&self, size: Size) -> Size {
        self.constraints.constrain(size)
    }

    /// Constrains only width.
    #[must_use]
    pub fn constrain_width(&self, width: f64) -> f64 {
        self.constraints.constrain_width(width)
    }

    /// Constrains only height.
    #[must_use]
    pub fn constrain_height(&self, height: f64) -> f64 {
        self.constraints.constrain_height(height)
    }
}

impl<A: NonLeafArity, PD: ParentData + Default> LayoutContext<'_, BoxProtocol, A, PD> {
    // ════════════════════════════════════════════════════════════════════════
    // BOX LAYOUT HELPERS (NON-LEAF ONLY)
    // ════════════════════════════════════════════════════════════════════════

    /// Layouts a single child with parent's constraints and returns size.
    pub fn layout_single_child(&mut self) -> crate::error::RenderResult<Size> {
        if self.child_count() > 0 {
            let constraints = self.constraints;
            self.walk.layout_child(0, constraints)
        } else {
            Ok(Size::ZERO)
        }
    }

    /// Layouts a single child with loosened constraints.
    pub fn layout_single_child_loose(&mut self) -> crate::error::RenderResult<Size> {
        if self.child_count() > 0 {
            let constraints = self.loosen();
            self.walk.layout_child(0, constraints)
        } else {
            Ok(Size::ZERO)
        }
    }

    /// Positions the single child at origin.
    pub fn position_single_child_at_origin(&mut self) {
        if self.child_count() > 0 {
            self.walk.position_child(0, Offset::ZERO);
        }
    }

    /// Lays out a **sliver** child at `index` with the given
    /// [`SliverConstraints`] and returns its [`SliverGeometry`].
    pub fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        self.walk.layout_sliver_child(index, constraints)
    }

    /// The constraints and geometry of sliver child `index`'s last layout,
    /// when this parent may use them instead of laying the child out: the
    /// child owes no layout, and neither it nor anything below it failed in the
    /// last one.
    #[must_use]
    pub fn settled_sliver_child(
        &self,
        index: usize,
    ) -> Option<(SliverConstraints, SliverGeometry)> {
        self.walk.settled_sliver_child(index)
    }

    /// Distance from the top of child `index` to its first baseline of
    /// `baseline` kind, after the child has been laid out in this walk.
    pub fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        self.walk.child_distance_to_actual_baseline(index, baseline)
    }

    /// Queries a child's intrinsic dimension from within `perform_layout`.
    ///
    /// The child answers from its own cache where it has the answer.
    ///
    /// Used by `RenderIntrinsicWidth` / `RenderIntrinsicHeight` to measure the
    /// child's preferred extent before committing to a layout size.
    pub fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        self.walk.child_intrinsic(index, dimension, extent)
    }

    /// Convenience: maximum intrinsic width of child `index` for the given
    /// `height` extent.  Returns `0.0` where there is no such child.
    pub fn child_max_intrinsic_width(
        &mut self,
        index: usize,
        height: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MaxWidth, height)
    }

    /// Convenience: minimum intrinsic width of child `index` for the given
    /// `height` extent.  Returns `0.0` where there is no such child.
    pub fn child_min_intrinsic_width(
        &mut self,
        index: usize,
        height: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MinWidth, height)
    }

    /// Convenience: maximum intrinsic height of child `index` for the given
    /// `width` extent.  Returns `0.0` where there is no such child.
    pub fn child_max_intrinsic_height(
        &mut self,
        index: usize,
        width: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MaxHeight, width)
    }

    /// Convenience: minimum intrinsic height of child `index` for the given
    /// `width` extent.  Returns `0.0` where there is no such child.
    pub fn child_min_intrinsic_height(
        &mut self,
        index: usize,
        width: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MinHeight, width)
    }
}

// ============================================================================
// SLIVER CROSS-PROTOCOL EXTENSIONS
// ============================================================================

impl<A: Arity, PD: ParentData + Default> LayoutContext<'_, SliverProtocol, A, PD> {
    /// The presentation's device pixel ratio, for a sliver whose placement depends on it. Reading
    /// it records the node: a change of ratio lays the sliver out again.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio {
        self.walk.device_pixel_ratio()
    }
}

impl<A: NonLeafArity, PD: ParentData + Default> LayoutContext<'_, SliverProtocol, A, PD> {
    /// Lays out a **Box** child at `index` with the given
    /// [`BoxConstraints`] and returns its [`Size`].
    ///
    /// This is the reverse bridge of
    /// [`LayoutContext::<BoxProtocol, A, PD>::layout_sliver_child`](LayoutContext::layout_sliver_child):
    /// Sliver render objects such as `RenderSliverToBoxAdapter` can host Box children and still
    /// drive the normal Box subtree layout walk through the pipeline.
    ///
    /// The size may be one the walk substituted for a child whose layout
    /// failed. A parent that keeps the size beyond this pass (a lazy list's
    /// measured extents) uses [`Self::measure_box_child`] instead.
    pub fn layout_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        self.measure_box_child(index, constraints)
            .map(BoxChildSize::size)
    }

    /// Lays out a **Box** child at `index` and says whether the child
    /// produced its size or the walk substituted one: its layout failed, or it
    /// is layout-poisoned and served its stand-in (see [`BoxChildSize`]).
    ///
    /// A parent that keeps a child's size beyond this pass records only
    /// [`BoxChildSize::Measured`]. A stand-in still positions the child in
    /// this pass.
    ///
    /// [`BoxChildSize`]: crate::protocol::BoxChildSize
    /// [`BoxChildSize::Measured`]: crate::protocol::BoxChildSize::Measured
    pub fn measure_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<BoxChildSize> {
        self.walk.measure_box_child(index, constraints)
    }

    /// Queries a **Box** child intrinsic dimension from a Sliver parent.
    pub fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        self.walk.box_child_intrinsic(index, dimension, extent)
    }

    /// Convenience wrapper for the child's maximum intrinsic height.
    pub fn box_child_max_intrinsic_height(
        &mut self,
        index: usize,
        width: f64,
    ) -> crate::error::RenderResult<f64> {
        self.box_child_intrinsic(index, IntrinsicDimension::MaxHeight, width)
    }

    /// Convenience wrapper for the child's maximum intrinsic width.
    pub fn box_child_max_intrinsic_width(
        &mut self,
        index: usize,
        height: f64,
    ) -> crate::error::RenderResult<f64> {
        self.box_child_intrinsic(index, IntrinsicDimension::MaxWidth, height)
    }

    /// When the walk served sliver child `index`'s last committed geometry
    /// instead of laying it out (because the child is layout-poisoned),
    /// returns the constraints that served geometry was computed under;
    /// returns `None` when the child laid out in this pass or never
    /// committed a layout.
    #[must_use]
    pub fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints> {
        self.walk.served_child_constraints(index)
    }

    /// Positions child `index` at `offset` and places it under `transform`, a map of the child's
    /// plane about its own origin, applied before the offset (ADR-0544 §1).
    ///
    /// The transform is placement, decided with the offset and committed with it when this
    /// layout succeeds, so paint, hit testing, semantics, input regions and every other reader of
    /// where the child stands answer from the one matrix. A child whose transform alone changed
    /// is drawn again from its recording. [`position_child`](Self::position_child) places a child
    /// under none, a child it placed under one before included.
    ///
    /// The matrix acts on the plane the child is drawn on, so its depth is dropped
    /// ([`Matrix4::flattened`]). A child under a matrix with no inverse on that plane is drawn
    /// as a line or not at all, and never hit.
    ///
    /// # Errors
    ///
    /// [`NonFinitePlacement`] when the offset, an entry of the matrix or one of the two composed is
    /// not finite. This pass then does not place the child: it is neither painted, hit nor
    /// published. A later pass that names its place puts it there, and one that only lays it out
    /// puts it back where this sliver placed it last, or at the origin if another parent placed it since
    /// or nobody has.
    pub fn place_child_under(
        &mut self,
        index: usize,
        offset: Offset,
        transform: Matrix4,
    ) -> Result<(), NonFinitePlacement> {
        // The step a reader composes, over the transform as the tree keeps it: it can overflow where
        // its two parts are finite. A transform that holds a value that is not leaves one here too.
        let step = Matrix4::translation(offset.dx, offset.dy, 0.0) * transform.flattened();
        if !step.m.iter().all(|entry| entry.is_finite()) {
            self.walk.unplace_child(index);
            return Err(NonFinitePlacement { index });
        }
        self.walk.place_child_under(index, offset, transform);
        Ok(())
    }
}
