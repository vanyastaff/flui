//! Rich LayoutContext with ergonomic API for layout operations.
//!
//! This module provides `LayoutContext`, a high-level wrapper around a protocol's
//! typed layout context that offers ergonomic APIs for common layout patterns.
//!
//! # Features
//!
//! - **Constraint Helpers**: Easy access to min/max sizes, tight/loose
//!   constraints
//! - **Child Layout**: Simplified child layout and positioning
//! - **Intrinsic Sizing**: Helper methods for intrinsic dimension queries
//! - **Debugging**: Layout debugging and visualization helpers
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

use flui_foundation::Arity;
use flui_foundation::geometry::{Offset, Size};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    parent_data::ParentData,
    protocol::{ChildLayout, LayoutContextApi, Protocol},
    storage::IntrinsicDimension,
};

// ============================================================================
// LAYOUT CONTEXT
// ============================================================================

/// Rich layout context with ergonomic API for common layout patterns.
///
/// This context wraps the protocol's typed layout context ([`Protocol::LayoutContext`]) and provides:
/// - Constraint manipulation helpers
/// - Child layout and positioning utilities
/// - Debugging aids
pub struct LayoutContext<'ctx, P: Protocol, A: Arity, PD: ParentData + Default> {
    /// The protocol's typed layout context.
    inner: P::LayoutContext<'ctx, A, PD>,
}

impl<P: Protocol, A: Arity, PD: ParentData + Default> std::fmt::Debug
    for LayoutContext<'_, P, A, PD>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `inner` is the protocol's typed context (may hold live driver callbacks).
        f.debug_struct("LayoutContext").finish_non_exhaustive()
    }
}

impl<'ctx, P: Protocol, A: Arity, PD: ParentData + Default> LayoutContext<'ctx, P, A, PD> {
    /// Creates a new layout context wrapping the protocol's typed context.
    pub fn new(inner: P::LayoutContext<'ctx, A, PD>) -> Self {
        Self { inner }
    }

    // ════════════════════════════════════════════════════════════════════════
    // CONSTRAINT ACCESS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the layout constraints from parent.
    pub fn constraints(&self) -> &P::Constraints {
        self.inner.constraints()
    }

    // ════════════════════════════════════════════════════════════════════════
    // CHILD OPERATIONS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the number of children.
    pub fn child_count(&self) -> usize {
        self.inner.child_count()
    }

    /// Checks if there are any children.
    pub fn has_children(&self) -> bool {
        self.inner.child_count() > 0
    }

    /// Layouts a child with given constraints.
    pub fn layout_child(
        &mut self,
        index: usize,
        constraints: P::Constraints,
    ) -> crate::error::RenderResult<P::Geometry> {
        self.inner.layout_child(index, constraints)
    }

    /// Positions a child at the given offset.
    pub fn position_child(&mut self, index: usize, offset: Offset) {
        self.inner.position_child(index, offset);
    }

    /// Gets a child's current geometry (after layout).
    pub fn child_geometry(&self, index: usize) -> Option<&P::Geometry> {
        self.inner.child_geometry(index)
    }

    /// Gets a child's parent data.
    pub fn child_parent_data(&self, index: usize) -> Option<&PD> {
        self.inner.child_parent_data(index)
    }

    /// Gets mutable reference to child's parent data.
    pub fn child_parent_data_mut(&mut self, index: usize) -> Option<&mut PD> {
        self.inner.child_parent_data_mut(index)
    }

    // ════════════════════════════════════════════════════════════════════════
    // ITERATION HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Iterates over all children indices.
    pub fn children(&self) -> impl Iterator<Item = usize> {
        0..self.child_count()
    }

    // ════════════════════════════════════════════════════════════════════════
    // INNER ACCESS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the underlying context for advanced operations.
    pub fn inner(&self) -> &P::LayoutContext<'ctx, A, PD> {
        &self.inner
    }

    /// Gets mutable access to the underlying context.
    pub fn inner_mut(&mut self) -> &mut P::LayoutContext<'ctx, A, PD> {
        &mut self.inner
    }
}

// ============================================================================
// BOX-SPECIFIC EXTENSIONS
// ============================================================================

use crate::protocol::{BoxProtocol, SliverProtocol};

impl<'ctx, A: Arity, PD: ParentData + Default> LayoutContext<'ctx, BoxProtocol, A, PD>
where
    <BoxProtocol as Protocol>::LayoutContext<'ctx, A, PD>:
        LayoutContextApi<'ctx, BoxProtocol, A, PD>,
{
    /// Whether a descendant's layout was degraded during this node's pass —
    /// a layout that failed and handed its caller a stand-in, or a poisoned
    /// node that served one — at any depth.
    ///
    /// A parent that must not act on a stand-in asks before it commits: the
    /// viewports publish no scroll dimensions from a degraded pass, so a
    /// broken child cannot move the user's scroll offset. Contexts the
    /// production walk did not build (direct and test contexts) answer
    /// `false`.
    #[must_use]
    pub fn descendant_layout_degraded(&self) -> bool {
        crate::protocol::ErasedBoxLayoutContext::descendant_layout_degraded(&self.inner)
    }

    /// Whether a descendant's layout or intrinsic query failed in this pass
    /// (distinct from a previously poisoned descendant serving its stand-in).
    /// When `true`, the walk keeps this node `NEEDS_LAYOUT` and paint skips it,
    /// so parents should not commit a new shown record for hits or semantics.
    #[must_use]
    pub fn descendant_layout_failed(&self) -> bool {
        crate::protocol::ErasedBoxLayoutContext::descendant_layout_failed(&self.inner)
    }

    /// Marks this node's layout pass as provisional (for example, a layout
    /// builder whose child build is still pending in this frame's fixpoint),
    /// so an enclosing viewport withholds publishing scroll dimensions until
    /// the real child is laid out.
    #[inline]
    pub fn note_provisional_layout(&mut self) {
        crate::protocol::ErasedBoxLayoutContext::note_provisional_layout(&mut self.inner);
    }

    /// Whether a descendant (or this node) marked its layout provisional during
    /// this node's pass.
    #[must_use]
    pub fn descendant_layout_provisional(&self) -> bool {
        crate::protocol::ErasedBoxLayoutContext::descendant_layout_provisional(&self.inner)
    }

    /// The presentation's device pixel ratio, for a border or stroke width
    /// this node resolves in layout (ADR-0425 §5), so the inset it lays a
    /// child out at and the band it paints are one number. Reading it records
    /// the node: a change of ratio lays the node out again and drops the dry
    /// layouts and intrinsics cached from the read. A context the production
    /// walk did not build answers [`DevicePixelRatio::ONE`].
    ///
    /// [`DevicePixelRatio::ONE`]: flui_foundation::geometry::DevicePixelRatio::ONE
    #[must_use]
    pub fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio {
        crate::protocol::ErasedBoxLayoutContext::device_pixel_ratio(&self.inner)
    }

    /// Drops cached dry-layout and dry-baseline answers on this node and its
    /// ancestors once this layout pass finishes.
    ///
    /// Call this when `perform_layout` writes state that `compute_dry_layout`
    /// or `compute_dry_baseline` reads, so a dry query cached before this
    /// layout is not served with the replaced state.
    #[inline]
    pub fn invalidate_dry_cache(&mut self) {
        crate::protocol::ErasedBoxLayoutContext::invalidate_dry_cache(&mut self.inner);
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
        self.inner.text()
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX CONSTRAINT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the minimum width constraint.
    #[must_use]
    pub fn min_width(&self) -> f64 {
        self.inner.constraints().min_width
    }

    /// Gets the maximum width constraint.
    #[must_use]
    pub fn max_width(&self) -> f64 {
        self.inner.constraints().max_width
    }

    /// Gets the minimum height constraint.
    #[must_use]
    pub fn min_height(&self) -> f64 {
        self.inner.constraints().min_height
    }

    /// Gets the maximum height constraint.
    #[must_use]
    pub fn max_height(&self) -> f64 {
        self.inner.constraints().max_height
    }

    /// Returns loosened constraints (min set to 0).
    #[must_use]
    pub fn loosen(&self) -> BoxConstraints {
        self.inner.constraints().loosen()
    }

    /// Returns tightened constraints (min set to max for both dimensions).
    #[must_use]
    pub fn tighten(&self) -> BoxConstraints {
        let c = self.inner.constraints();
        c.tighten(Some(c.max_width), Some(c.max_height))
    }

    /// Returns the smallest valid size.
    #[must_use]
    pub fn smallest(&self) -> Size {
        self.inner.constraints().smallest()
    }

    /// Returns the largest valid size.
    #[must_use]
    pub fn biggest(&self) -> Size {
        self.inner.constraints().biggest()
    }

    /// Checks if constraints are tight (exact size required).
    #[must_use]
    pub fn is_tight(&self) -> bool {
        self.inner.constraints().is_tight()
    }

    /// Constrains a size to these constraints.
    #[must_use]
    pub fn constrain(&self, size: Size) -> Size {
        self.inner.constraints().constrain(size)
    }

    /// Constrains only width.
    #[must_use]
    pub fn constrain_width(&self, width: f64) -> f64 {
        self.inner.constraints().constrain_width(width)
    }

    /// Constrains only height.
    #[must_use]
    pub fn constrain_height(&self, height: f64) -> f64 {
        self.inner.constraints().constrain_height(height)
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX LAYOUT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Layouts a single child with parent's constraints and returns size.
    pub fn layout_single_child(&mut self) -> crate::error::RenderResult<Size> {
        if self.child_count() > 0 {
            let constraints = *self.inner.constraints();
            self.inner.layout_child(0, constraints)
        } else {
            Ok(Size::ZERO)
        }
    }

    /// Layouts a single child with loosened constraints.
    pub fn layout_single_child_loose(&mut self) -> crate::error::RenderResult<Size> {
        if self.child_count() > 0 {
            let constraints = self.loosen();
            self.inner.layout_child(0, constraints)
        } else {
            Ok(Size::ZERO)
        }
    }

    /// Positions the single child at origin.
    pub fn position_single_child_at_origin(&mut self) {
        if self.child_count() > 0 {
            self.inner.position_child(0, Offset::ZERO);
        }
    }
}

// ============================================================================
// BOX CROSS-PROTOCOL EXTENSIONS
// ============================================================================
//
// Separate impl block so the `ErasedBoxLayoutContext` bound does not pollute
// the shared-method-name impl above (which would cause E0034 ambiguity
// between `ErasedBoxLayoutContext::constraints` and
// `LayoutContextApi::constraints`).

impl<'ctx, A: Arity, PD: ParentData + Default> LayoutContext<'ctx, BoxProtocol, A, PD>
where
    <BoxProtocol as Protocol>::LayoutContext<'ctx, A, PD>: crate::protocol::ErasedBoxLayoutContext,
{
    /// Lays out a **sliver** child at `index` with the given
    /// [`SliverConstraints`] and returns its [`SliverGeometry`].
    ///
    /// Delegates to
    /// [`crate::protocol::ErasedBoxLayoutContext::layout_sliver_child`]
    /// on the underlying context. In Direct-storage contexts (leaf-only
    /// layout, unit tests without a pipeline-wired sliver callback) the
    /// underlying impl returns [`SliverGeometry::ZERO`]. In the production
    /// pipeline-driven Proxy context the call drives
    /// `layout_sliver_subtree_borrowed` on the pre-acquired sliver-child slot.
    ///
    /// `RenderViewport::perform_layout` is the primary consumer.
    pub fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        crate::protocol::ErasedBoxLayoutContext::layout_sliver_child(
            &mut self.inner,
            index,
            constraints,
        )
    }

    /// Returns the last known sliver constraints and geometry for a sliver
    /// child, when the production pipeline has cached them.
    #[must_use]
    pub fn cached_sliver_child_layout(
        &self,
        index: usize,
    ) -> Option<(SliverConstraints, SliverGeometry)> {
        crate::protocol::ErasedBoxLayoutContext::cached_sliver_child_layout(&self.inner, index)
    }

    /// Whether the sliver child at `index` committed its geometry in a
    /// degraded pass — a descendant of it failed and its caller continued on
    /// a stand-in. A parent that caches child geometry must re-layout such a
    /// child rather than serve the cache, or the broken descendant is never
    /// walked and the pass looks healthy.
    #[must_use]
    pub fn sliver_child_geometry_degraded(&self, index: usize) -> bool {
        crate::protocol::ErasedBoxLayoutContext::sliver_child_geometry_degraded(&self.inner, index)
    }

    /// Returns whether a sliver child is still marked as needing layout.
    #[must_use]
    pub fn sliver_child_needs_layout(&self, index: usize) -> bool {
        crate::protocol::ErasedBoxLayoutContext::sliver_child_needs_layout(&self.inner, index)
    }

    /// Distance from the top of child `index` to its first baseline of
    /// `baseline` kind, after the child has been laid out in this walk.
    pub fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        crate::protocol::ErasedBoxLayoutContext::child_distance_to_actual_baseline(
            &self.inner,
            index,
            baseline,
        )
    }

    /// Queries a child's intrinsic dimension from within `perform_layout`.
    ///
    /// On the production pipeline path the call is routed through
    /// `box_intrinsic_query_borrowed` (the same pre-acquired subtree pool used
    /// by the Sliver→Box intrinsic path).  On Direct-storage / test contexts
    /// where no callback is wired, returns `0.0` — the same conservative
    /// fallback as `layout_child` returning `Size::ZERO`.
    ///
    /// Used by `RenderIntrinsicWidth` / `RenderIntrinsicHeight` to measure the
    /// child's preferred extent before committing to a layout size.
    pub fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        crate::protocol::ErasedBoxLayoutContext::child_intrinsic(
            &mut self.inner,
            index,
            dimension,
            extent,
        )
    }

    /// Convenience: maximum intrinsic width of child `index` for the given
    /// `height` extent.  Returns `0.0` when the intrinsics callback is not wired.
    pub fn child_max_intrinsic_width(
        &mut self,
        index: usize,
        height: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MaxWidth, height)
    }

    /// Convenience: minimum intrinsic width of child `index` for the given
    /// `height` extent.  Returns `0.0` when the intrinsics callback is not wired.
    pub fn child_min_intrinsic_width(
        &mut self,
        index: usize,
        height: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MinWidth, height)
    }

    /// Convenience: maximum intrinsic height of child `index` for the given
    /// `width` extent.  Returns `0.0` when the intrinsics callback is not wired.
    pub fn child_max_intrinsic_height(
        &mut self,
        index: usize,
        width: f64,
    ) -> crate::error::RenderResult<f64> {
        self.child_intrinsic(index, IntrinsicDimension::MaxHeight, width)
    }

    /// Convenience: minimum intrinsic height of child `index` for the given
    /// `width` extent.  Returns `0.0` when the intrinsics callback is not wired.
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

impl<'ctx, A: Arity, PD: ParentData + Default> LayoutContext<'ctx, SliverProtocol, A, PD>
where
    <SliverProtocol as Protocol>::LayoutContext<'ctx, A, PD>:
        crate::protocol::ErasedSliverLayoutContext,
{
    /// Lays out a **Box** child at `index` with the given
    /// [`BoxConstraints`] and returns its [`Size`].
    ///
    /// This is the reverse bridge of
    /// [`Self::layout_sliver_child`]: Sliver render objects such as
    /// `RenderSliverToBoxAdapter` can host Box children and still drive the
    /// normal Box subtree layout walk through the pipeline.
    ///
    /// The size may be one the walk substituted for a child whose layout
    /// failed. A parent that keeps the size beyond this pass (a lazy list's
    /// measured extents) uses [`Self::measure_box_child`] instead.
    pub fn layout_box_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        crate::protocol::ErasedSliverLayoutContext::layout_box_child(
            &mut self.inner,
            index,
            constraints,
        )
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
    ) -> crate::error::RenderResult<crate::protocol::BoxChildSize> {
        crate::protocol::ErasedSliverLayoutContext::measure_box_child(
            &mut self.inner,
            index,
            constraints,
        )
    }

    /// Queries a **Box** child intrinsic dimension from a Sliver parent.
    pub fn box_child_intrinsic(
        &mut self,
        index: usize,
        dimension: IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        crate::protocol::ErasedSliverLayoutContext::box_child_intrinsic(
            &mut self.inner,
            index,
            dimension,
            extent,
        )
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

    /// Records a child-build request for `logical_index` under this sliver
    /// — the producer half of the request-strategy seam.
    ///
    /// No render object is supplied — the element tree decides what to build
    /// and where to insert it. The request is deposited into the arena's
    /// `pending_child_requests` sink; after the walk releases its borrows, the
    /// pipeline moves it to
    /// [`PipelineOwner::take_pending_child_requests`](crate::pipeline::PipelineOwner::take_pending_child_requests)
    /// for the binding layer, which services it inside the same frame's
    /// layout↔build fixpoint.
    ///
    /// Returns [`ChildLayout::Scheduled`] once the request is recorded, or
    /// [`ChildLayout::Unwired`] when this context carries no request sink.
    pub fn request_child_build(&mut self, logical_index: usize) -> ChildLayout {
        crate::protocol::ErasedSliverLayoutContext::request_child_build(
            &mut self.inner,
            logical_index,
        )
    }

    /// Whether a descendant's layout was degraded during this node's pass
    /// (a failure turned into a stand-in, or a poisoned node served its
    /// stand-in), at any depth. See `DegradationProbe`.
    #[must_use]
    pub fn descendant_layout_degraded(&self) -> bool {
        crate::protocol::ErasedSliverLayoutContext::descendant_layout_degraded(&self.inner)
    }

    /// Whether a descendant's layout or intrinsic query failed in this pass
    /// (distinct from a previously poisoned descendant serving its stand-in).
    /// When `true`, the walk keeps this sliver `NEEDS_LAYOUT` and paint skips
    /// it, so slivers should not commit a new shown record for hits or
    /// semantics.
    #[must_use]
    pub fn descendant_layout_failed(&self) -> bool {
        crate::protocol::ErasedSliverLayoutContext::descendant_layout_failed(&self.inner)
    }

    /// Marks this sliver's layout pass as provisional (for example, a layout
    /// builder whose child build is still pending in this frame's fixpoint).
    #[inline]
    pub fn note_provisional_layout(&mut self) {
        crate::protocol::ErasedSliverLayoutContext::note_provisional_layout(&mut self.inner);
    }

    /// Whether a descendant (or this node) marked its layout provisional during
    /// this node's pass.
    #[must_use]
    pub fn descendant_layout_provisional(&self) -> bool {
        crate::protocol::ErasedSliverLayoutContext::descendant_layout_provisional(&self.inner)
    }

    /// When the walk served sliver child `index`'s last committed geometry
    /// instead of laying it out (because the child is layout-poisoned),
    /// returns the constraints that served geometry was computed under;
    /// returns `None` when the child laid out in this pass or never
    /// committed a layout.
    #[must_use]
    pub fn served_child_constraints(&self, index: usize) -> Option<SliverConstraints> {
        crate::protocol::ErasedSliverLayoutContext::served_child_constraints(&self.inner, index)
    }

    /// Emits the retained logical-index band `[first, last)` for this
    /// element-owned sliver.
    ///
    /// `RenderSliverList` calls this once per layout pass after
    /// `walk_virtualizer_band` returns. The pipeline moves the signal to
    /// `PipelineOwner::take_pending_retain_bands`; the binding layer drives
    /// `SparseChildren::retain_band` from it, evicting out-of-band lazy
    /// children on the element side. The render side never disposes a child
    /// itself, which is what avoids an ABA double-remove between the two.
    pub fn emit_retain_band(&mut self, first: usize, last: usize) {
        crate::protocol::ErasedSliverLayoutContext::emit_retain_band(&mut self.inner, first, last);
    }
}
