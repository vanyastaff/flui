//! RenderSliver trait for scrollable content layout.

use flui_foundation::Arity;
use flui_foundation::geometry::Size;

use crate::layout::Targets;
use crate::{
    constraints::{SliverConstraints, SliverGeometry},
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::ParentData,
    protocol::SliverProtocol,
    traits::{HitTestOutcome, PaintEffects, RenderObject},
};

// ============================================================================
// RenderSliver Trait
// ============================================================================

/// Trait for render objects that provide scrollable content.
///
/// RenderSliver is the layout protocol for scrollable content. Slivers:
/// - Receive [`SliverConstraints`] with scroll position and viewport info
/// - Compute what portion is visible and space consumed
/// - Return [`SliverGeometry`] with scroll/paint extents
///
/// # Layout Protocol
///
/// 1. Parent (viewport) calls `perform_layout()` with context
/// 2. Sliver determines visible portion based on scroll offset
/// 3. Sliver returns the computed `SliverGeometry` or a typed layout error
/// 4. Viewport composes geometries to build scrollable view
///
/// # Key Concepts
///
/// - **Scroll Extent**: Total scrollable size of the sliver
/// - **Paint Extent**: How much the sliver paints in the viewport
/// - **Layout Extent**: How much the sliver consumes in the viewport
/// - **Cache Extent**: Extra area to keep rendered for smooth scrolling
///
/// # Example
///
/// ```
/// # use flui_foundation::Variable;
/// # use flui_rendering::constraints::SliverGeometry;
/// # use flui_rendering::context::SliverLayoutContext;
/// # use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
/// # use flui_rendering::traits::RenderSliver;
/// # #[derive(Debug, Default)]
/// # struct MySliverList;
/// # impl flui_foundation::inspect::Inspect for MySliverList {
/// #     fn kind(&self) -> &'static str { "MySliverList" }
/// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
/// # }
/// impl RenderSliver for MySliverList {
///     type Arity = Variable;
///     type ParentData = SliverMultiBoxAdaptorParentData;
///
///     fn perform_layout(
///         &mut self,
///         ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
///     ) -> flui_rendering::RenderResult<SliverGeometry> {
///         let remaining = ctx.constraints().remaining_paint_extent;
///         // Lay out the visible children, then report what they consumed.
///         Ok(SliverGeometry::new(1000.0, remaining.min(1000.0), 0.0))
///     }
/// }
/// ```
///
/// Implementations are automatically bridged to `RenderObject<SliverProtocol>`
/// via blanket impl.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a `RenderSliver`",
    label = "missing `impl RenderSliver for {Self}`",
    note = "a sliver-protocol render object implements `RenderSliver` (its `Arity`, `perform_layout` against `SliverConstraints`, `paint`, hit-testing) and `flui_foundation::inspect::Inspect`; `RenderObject<SliverProtocol>` is then derived automatically"
)]
pub trait RenderSliver: flui_foundation::inspect::Inspect + 'static {
    /// The arity of this render sliver (Leaf, Optional, Variable, etc.)
    type Arity: Arity;

    /// The parent data type for children of this render sliver.
    type ParentData: ParentData + Default;

    // ========================================================================
    // Layout
    // ========================================================================

    /// Computes the layout of this sliver and returns the resulting geometry.
    ///
    /// The context provides:
    /// - Constraints via `ctx.constraints()`
    /// - Child layout via `ctx.layout_child()`
    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> crate::error::RenderResult<SliverGeometry>;

    // `SliverGeometry` and `SliverConstraints` live **only** on
    // `RenderState<SliverProtocol>`, committed from the `perform_layout` return value and
    // the layout pass: a sliver keeps no copy, so none can go stale.

    // ========================================================================
    // Positioning
    // ========================================================================

    /// Computes how much of the `[from, to]` range lies inside the viewport
    /// paint window `[scroll_offset, scroll_offset + remaining_paint_extent]`.
    ///
    /// Returns the **extent** (length) of the visible intersection, not a
    /// coordinate offset, despite the `offset` in the name.
    ///
    /// # Arguments
    ///
    /// * `from` - Start of the range in sliver coordinates
    /// * `to` - End of the range in sliver coordinates
    fn calculate_paint_offset(&self, constraints: &SliverConstraints, from: f64, to: f64) -> f64 {
        constraints.calculate_paint_offset(from, to)
    }

    /// Computes how much of the `[from, to]` range lies inside the cache
    /// window `[scroll_offset + cache_origin, scroll_offset + cache_origin + remaining_cache_extent]`.
    ///
    /// # Arguments
    ///
    /// * `from` - Start of the range in sliver coordinates
    /// * `to` - End of the range in sliver coordinates
    fn calculate_cache_offset(&self, constraints: &SliverConstraints, from: f64, to: f64) -> f64 {
        constraints.calculate_cache_offset(from, to)
    }

    // ========================================================================
    // Painting
    // ========================================================================

    /// Records this sliver's paint fragment.
    ///
    /// Same sans-IO fragment model as
    /// [`RenderBox::paint`](crate::traits::RenderBox::paint): the
    /// canvas is pre-translated to the sliver's origin (draw in local
    /// coordinates) and children are spliced via the arity-gated
    /// `paint_child` surface. Visibility culling stays the sliver's
    /// job — splice only the visible child range.
    ///
    /// The default implementation splices all children in tree order.
    fn paint(&self, ctx: &mut crate::context::PaintContext<'_, Self::Arity>) {
        ctx.paint_children_in_order();
    }

    // ========================================================================
    // Hit Testing
    // ========================================================================

    /// Hit tests this sliver.
    ///
    /// The context provides:
    /// - Position via `ctx.main_axis()`, `ctx.cross_axis()`
    /// - Child testing via `ctx.hit_test_child()`
    ///
    /// Dispatches children first, then [`Self::hit_test_self`]. The pipeline owns
    /// the geometry/cross-axis gate and appends the sliver's hit entry
    /// when this method returns `true`.
    ///
    /// As with [`RenderBox::hit_test`](crate::traits::RenderBox::hit_test), it reads
    /// state kept outside the tree only if a change to it marks layout or paint.
    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Self::Arity, Self::ParentData>) -> bool {
        self.hit_test_children(ctx) || self.hit_test_self(ctx.main_axis(), ctx.cross_axis())
    }

    /// Hit tests this sliver's children.
    ///
    /// Container slivers should override this in reverse paint order. Leaf
    /// slivers normally leave it as `false` and override
    /// [`Self::hit_test_self`] instead.
    fn hit_test_children(
        &self,
        _ctx: &mut SliverHitTestContext<'_, Self::Arity, Self::ParentData>,
    ) -> bool {
        false
    }

    /// Hit tests just this sliver (not children).
    fn hit_test_self(&self, _main: f64, _cross: f64) -> bool {
        false
    }

    // ========================================================================
    // Effect Layers
    // ========================================================================
    //
    // Override `paint_effects` to have the pipeline wrap children in this
    // node's own effect layers. The blanket `impl RenderObject<SliverProtocol>
    // for T` forwards every call from the `RenderObject<P>` surface to these
    // RenderSliver methods — concrete types override here.

    /// What this sliver's entry of a hit path carries. See [`RenderObject::targets`].
    fn targets(&self) -> Targets {
        Targets::NONE
    }

    /// Whether this render object, laid out at `size`, should suppress all child painting. Whatever
    /// changes the answer marks the node for paint.
    ///
    /// Default: `false`. See
    /// [`RenderObject::skip_paint`].
    fn skip_paint(&self, size: flui_foundation::geometry::Size) -> bool {
        let _ = size;
        false
    }

    /// This node's own paint effects (opacity, clip, filter and transform) as one
    /// value.
    ///
    /// Default: [`PaintEffects::NONE`]. See [`RenderObject::paint_effects`]
    /// for the full contract (pure in `(self, size)`, no user code).
    fn paint_effects(&self, size: flui_foundation::geometry::Size) -> PaintEffects {
        let _ = size;
        PaintEffects::NONE
    }

    /// Returns the transform matrix for hit testing.
    ///
    /// Default: `None`. See
    /// [`RenderObject::hit_test_transform`].
    fn hit_test_transform(
        &self,
        size: flui_foundation::geometry::Size,
        at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        let _ = (size, at);
        None
    }

    /// Whether this type adds input regions in [`Self::describe_input_regions`]; a type
    /// that calls `InputRegionSink::add` sets it, and a region from a type that does not
    /// is never collected. See [`RenderObject::reports_input_regions`]. Default: `false`.
    const REPORTS_INPUT_REGIONS: bool = false;

    /// The input regions this sliver claims, in its local paint coordinates at its
    /// absolute paint `size`.
    ///
    /// Default: none. See [`RenderObject::describe_input_regions`].
    fn describe_input_regions(
        &self,
        size: flui_foundation::geometry::Size,
        regions: &mut crate::input_regions::InputRegionSink,
    ) {
        let _ = (size, regions);
    }

    // ========================================================================
    // Layer Boundaries
    // ========================================================================
    //
    // Mirror the RenderBox trait methods of the same names (render_box.rs).
    // The blanket `impl<T: RenderSliver …> RenderObject<SliverProtocol> for T`
    // forwards each of these so overrides here are visible through the
    // `&dyn RenderObject<SliverProtocol>` vtable, which the pipeline calls.

    /// Whether this node is a repaint boundary.
    ///
    /// Override and return `true` to have the pipeline allocate a dedicated
    /// compositing layer for this subtree. Default: `false`. See
    /// [`RenderObject::is_repaint_boundary`].
    fn is_repaint_boundary(&self) -> bool {
        false
    }

    // ========================================================================
    // Semantics / Hot Reload
    // ========================================================================

    /// Independently keyed accessible parts of this sliver's custom content.
    /// See [`RenderObject::semantics_regions`].
    fn semantics_regions(
        &self,
        _size: flui_foundation::geometry::Size,
    ) -> flui_semantics::SemanticsRegions {
        flui_semantics::SemanticsRegions::default()
    }

    /// Describes semantic properties for accessibility.
    ///
    /// Default: no-op. See [`RenderObject::describe_semantics_configuration`].
    fn describe_semantics_configuration(
        &self,
        _config: &mut flui_semantics::SemanticsConfiguration,
    ) {
    }

    /// Whether the semantics assembly walk should skip this sliver's entire
    /// child subtree.
    ///
    /// Default: `false`. See [`RenderObject::excludes_semantics_subtree`].
    fn excludes_semantics_subtree(&self) -> bool {
        false
    }

    /// Where this child is read among its siblings.
    ///
    /// Default: `0`. See [`RenderObject::reading_rank`].
    fn reading_rank(&self) -> i32 {
        0
    }

    /// Whether the child in `child_slot` reaches the semantics tree at all.
    ///
    /// The per-CHILD counterpart of [`Self::excludes_semantics_subtree`]: that
    /// one answers "none of my descendants", this one "this child of mine". A
    /// sliver that keeps children it does not present overrides it.
    ///
    /// Default: `true`. See
    /// [`RenderBox::visits_child_for_semantics`](crate::traits::RenderBox::visits_child_for_semantics)
    /// for why the placed-generation stamp cannot answer this — it excludes a
    /// child a parent *stopped* laying out, so one skipped from its very first
    /// pass was never stamped and reads as placed.
    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        true
    }

    /// The rect, in this sliver's coordinates, outside which child paint is
    /// not visible.
    ///
    /// Default: `None`. See [`RenderObject::describe_approximate_paint_clip`].
    fn describe_approximate_paint_clip(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        None
    }

    /// The rect, in this sliver's coordinates, outside which a child carries
    /// no accessibility presence.
    ///
    /// Default: `None`. See [`RenderObject::describe_semantics_clip`].
    fn describe_semantics_clip(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> Option<crate::traits::SemanticsClip> {
        None
    }

    /// What stays painted over the leading edge once the child in `child_slot` is scrolled to it.
    ///
    /// Default: [`PinnedBefore::Nothing`](crate::traits::PinnedBefore::Nothing). See
    /// [`RenderObject::pinned_before_child`].
    fn pinned_before_child(
        &self,
        _child_slot: usize,
        _parent_data: Option<&Self::ParentData>,
    ) -> crate::traits::PinnedBefore {
        crate::traits::PinnedBefore::Nothing
    }

    /// Writes what this render object's last layout computed and keeps beyond its geometry.
    ///
    /// Default: nothing. See [`RenderObject::inspect_layout`].
    fn inspect_layout(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}

    /// Marks this render object for reprocessing after hot reload.
    ///
    /// Default: no-op. See
    /// [`RenderObject::reassemble`].
    fn reassemble(&mut self) {}

    // ========================================================================
    // Tree Lifecycle (ADR-0013)
    // ========================================================================

    /// Hands this render object a generational, least-privilege self-dirty
    /// handle when it enters the tree.
    ///
    /// Override to subscribe to a `dyn Listenable` this object owns or
    /// holds and self-mark on notify via the handle. Default: no-op. See
    /// [`RenderObject::attach`].
    fn attach(&mut self, handle: crate::pipeline::LocalRenderInvalidationHandle) {
        let _ = handle;
    }

    /// Tears down whatever [`Self::attach`] subscribed to, before this
    /// render object leaves the tree.
    ///
    /// Default: no-op. See
    /// [`RenderObject::detach`].
    fn detach(&mut self) {}
}

// ============================================================================
// Blanket Implementation of RenderObject<SliverProtocol> for RenderSliver
// ============================================================================

/// Automatic implementation of `RenderObject<SliverProtocol>` for all
/// RenderSliver types.
///
/// This blanket impl bridges the typed RenderSliver API (with Arity/ParentData)
/// and the protocol-specific `RenderObject<P>` trait needed for storage.
///
/// # Architecture Note
///
/// The `perform_layout_raw` and `hit_test_raw` methods are **protocol bridges
/// only**. See the RenderBox blanket impl documentation for detailed
/// explanation.
impl<T> RenderObject<SliverProtocol> for T
where
    T: RenderSliver + flui_foundation::inspect::Inspect,
{
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <SliverProtocol as crate::protocol::Protocol>::ErasedLayoutContext<'_>,
    ) -> crate::error::RenderResult<SliverGeometry> {
        let mut layout_ctx =
            crate::context::SliverLayoutContext::<T::Arity, T::ParentData>::from_erased(ctx);
        T::perform_layout(self, &mut layout_ctx)
    }

    fn paint_raw(
        &self,
        recorder: &mut crate::context::FragmentRecorder,
        text: crate::pipeline::TextSource<'_>,
        child_count: usize,
        size: flui_foundation::geometry::Size,
    ) {
        // Same paint bridge shape as the BoxProtocol blanket: wrap the
        // recorder in the typed PaintContext<T::Arity> and call the user's
        // RenderSliver::paint. `size` is the sliver's absolute paint size
        // (`RenderState::absolute_paint_size`), resolved by the driver
        // from `RenderState` so paint reads `ctx.size()` (2B field dedup).
        let mut ctx =
            crate::context::PaintContext::<T::Arity>::new(recorder, text, child_count, size);
        T::paint(self, &mut ctx);
    }

    fn hit_test_raw(
        &self,
        position: crate::protocol::MainAxisPosition,
        child_count: usize,
        size: flui_foundation::geometry::Size,
        hit_child: &mut dyn FnMut(
            usize,
            Option<crate::protocol::MainAxisPosition>,
            Option<flui_foundation::geometry::Matrix4>,
        ) -> bool,
    ) -> HitTestOutcome {
        // The walk tests a sliver's bounds before it enters the sliver, so nothing reads `size`.
        let mut ctx = crate::context::SliverHitTestContext::<T::Arity, T::ParentData>::new(
            position,
            size,
            child_count,
            crate::protocol::ChildRects::NONE,
            hit_child,
        );
        let blocks_below = T::hit_test(self, &mut ctx);
        HitTestOutcome::new(
            ctx.self_hit_entry_registered() || blocks_below,
            blocks_below,
        )
    }

    // Effect-layer and lifecycle forwards — same pattern as the BoxProtocol
    // blanket: call into the RenderSliver method so overrides are visible
    // through `&dyn RenderObject<SliverProtocol>`.
    fn targets(&self) -> Targets {
        <T as RenderSliver>::targets(self)
    }

    fn skip_paint(&self, size: flui_foundation::geometry::Size) -> bool {
        <T as RenderSliver>::skip_paint(self, size)
    }

    fn paint_effects(&self, size: flui_foundation::geometry::Size) -> PaintEffects {
        <T as RenderSliver>::paint_effects(self, size)
    }

    fn hit_test_transform(
        &self,
        size: flui_foundation::geometry::Size,
        at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        <T as RenderSliver>::hit_test_transform(self, size, at)
    }

    fn reports_input_regions(&self) -> bool {
        <T as RenderSliver>::REPORTS_INPUT_REGIONS
    }

    fn describe_input_regions(
        &self,
        size: flui_foundation::geometry::Size,
        regions: &mut crate::input_regions::InputRegionSink,
    ) {
        <T as RenderSliver>::describe_input_regions(self, size, regions);
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        <T as RenderSliver>::describe_semantics_configuration(self, config);
    }

    fn semantics_regions(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> flui_semantics::SemanticsRegions {
        <T as RenderSliver>::semantics_regions(self, size)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
        <T as RenderSliver>::visits_child_for_semantics(self, child_slot, size)
    }

    fn excludes_semantics_subtree(&self) -> bool {
        <T as RenderSliver>::excludes_semantics_subtree(self)
    }

    fn reading_rank(&self) -> i32 {
        <T as RenderSliver>::reading_rank(self)
    }

    fn describe_approximate_paint_clip(
        &self,
        child_slot: usize,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        <T as RenderSliver>::describe_approximate_paint_clip(self, child_slot, size)
    }

    fn describe_semantics_clip(
        &self,
        child_slot: usize,
        size: flui_foundation::geometry::Size,
    ) -> Option<crate::traits::SemanticsClip> {
        <T as RenderSliver>::describe_semantics_clip(self, child_slot, size)
    }

    fn pinned_before_child(
        &self,
        child_slot: usize,
        parent_data: Option<&dyn crate::parent_data::ParentData>,
    ) -> crate::traits::PinnedBefore {
        let parent_data = parent_data.and_then(|data| data.downcast_ref::<T::ParentData>());
        <T as RenderSliver>::pinned_before_child(self, child_slot, parent_data)
    }

    fn inspect_layout(
        &self,
        _size: flui_foundation::geometry::Size,
        out: &mut flui_foundation::inspect::Fields<'_>,
    ) {
        <T as RenderSliver>::inspect_layout(self, out);
    }

    fn reassemble(&mut self) {
        <T as RenderSliver>::reassemble(self);
    }

    fn attach(&mut self, handle: crate::pipeline::LocalRenderInvalidationHandle) {
        <T as RenderSliver>::attach(self, handle);
    }

    fn detach(&mut self) {
        <T as RenderSliver>::detach(self);
    }

    // The same forwards as the `RenderBox` blanket has. UFCS calls prevent recursion: each
    // method resolves to the `RenderSliver` trait method on `T`, not back to this
    // `RenderObject<SliverProtocol>` impl.
    fn is_repaint_boundary(&self) -> bool {
        <T as RenderSliver>::is_repaint_boundary(self)
    }

    fn child_parent_data_type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<T::ParentData>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parent_data::SliverPhysicalParentData;
    use flui_foundation::Leaf;
    use flui_foundation::inspect::{Fields, Inspect};

    #[derive(Debug, Default)]
    struct DummySliver;

    impl Inspect for DummySliver {
        fn kind(&self) -> &'static str {
            "DummySliver"
        }

        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    impl RenderSliver for DummySliver {
        type Arity = Leaf;
        type ParentData = SliverPhysicalParentData;

        fn perform_layout(
            &mut self,
            _ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
        ) -> crate::RenderResult<SliverGeometry> {
            Ok(SliverGeometry::ZERO)
        }
    }

    #[test]
    fn calculate_cache_offset_ends_at_cache_origin_plus_remaining_cache_extent() {
        let sliver = DummySliver;
        // Viewport 100 px at scroll 150 px with 250 px cache extent:
        // cache_origin = -150, remaining_cache_extent = 500 -> window [0, 500].
        let constraints = SliverConstraints {
            scroll_offset: 150.0,
            remaining_paint_extent: 100.0,
            cache_origin: -150.0,
            remaining_cache_extent: 500.0,
            ..SliverConstraints::default()
        };

        // Range [480, 530] straddles the window end 500: only [480, 500] = 20 px is cached.
        assert_eq!(
            sliver.calculate_cache_offset(&constraints, 480.0, 530.0),
            20.0
        );
        // Range [500, 620] lies completely past the window end 500: 0 px is cached.
        assert_eq!(
            sliver.calculate_cache_offset(&constraints, 500.0, 620.0),
            0.0
        );
    }
}
