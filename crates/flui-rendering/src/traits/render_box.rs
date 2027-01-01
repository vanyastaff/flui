//! RenderBox trait for 2D box layout with Arity-based child management.

use flui_foundation::geometry::Size;
use flui_foundation::{Arity, PopupId};

use crate::layout::Targets;
use crate::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::ParentData,
    protocol::BoxProtocol,
    traits::{HitTestOutcome, LineOwner, PaintEffects, RenderObject, with_move},
};

// ============================================================================
// RenderBox Trait with Arity and ParentData
// ============================================================================

/// Trait for render objects that use 2D cartesian coordinates.
///
/// ## Associated Types
///
/// - `Arity` - Defines child count at compile time (Leaf, Optional, Variable)
/// - `ParentData` - Metadata type that parent stores on children
///
/// ## Example
///
/// ```
/// # use flui_foundation::Leaf;
/// # use flui_foundation::geometry::Size;
/// # use flui_painting::styling::Color;
/// # use flui_rendering::context::{BoxLayoutContext, PaintContext};
/// # use flui_rendering::parent_data::BoxParentData;
/// # use flui_rendering::traits::RenderBox;
/// # impl flui_foundation::inspect::Inspect for RenderColoredBox {
/// #     fn kind(&self) -> &'static str { "RenderColoredBox" }
/// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
/// # }
/// // A leaf with the default `BoxParentData`.
/// #[derive(Debug)]
/// struct RenderColoredBox { color: Color, size: Size }
///
/// impl RenderBox for RenderColoredBox {
///     type Arity = Leaf;
///     type ParentData = BoxParentData;
///
///     fn perform_layout(
///         &mut self,
///         ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
///     ) -> flui_rendering::RenderResult<Size> {
///         Ok(ctx.constraints().constrain(self.size))
///     }
///
///     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
/// }
/// ```
///
/// A container whose children carry their own metadata names a different
/// `ParentData` (for example `FlexParentData` for a flex container, or
/// `StackParentData` for a stack) and reads it type-safely through the context.
///
/// Users implement this trait for their custom render objects.
/// Render objects are automatically converted to `RenderObject<BoxProtocol>`
/// for storage in `RenderTree` via the From trait.
///
/// # Features
///
/// - Intrinsic dimension queries (min/max width/height)
/// - Baseline support for text alignment
/// - Dry layout (compute size without actual layout)
/// - Coordinate conversion (local ↔ global)
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a `RenderBox`",
    label = "missing `impl RenderBox for {Self}`",
    note = "a box-protocol render object implements `RenderBox` (its `Arity`, `perform_layout`, `paint`, hit-testing) and `flui_foundation::inspect::Inspect`; `RenderObject<BoxProtocol>` is then derived automatically"
)]
pub trait RenderBox: RenderObject<BoxProtocol> + flui_foundation::inspect::Inspect {
    /// The arity of this render box (Leaf, Optional, Variable, etc.)
    type Arity: Arity;

    /// The parent data type for children of this render box.
    ///
    /// This determines what metadata the parent can store on each child:
    /// - `BoxParentData` - Basic offset only (default for simple containers)
    /// - `FlexParentData` - Flex factor, fit mode (for Row/Column)
    /// - `StackParentData` - Positioning constraints (for Stack)
    /// - `TableCellParentData` - Row/column span (for Table)
    type ParentData: ParentData + Default;

    // ========================================================================
    // Layout
    // ========================================================================

    /// Computes the layout of this render object and returns the resulting
    /// size.
    ///
    /// The context provides:
    /// - Constraints from parent via `ctx.constraints()`
    /// - Type-safe child access via `ctx.layout_child()`,
    ///   `ctx.position_child()`
    ///
    /// # Example
    ///
    /// ```
    /// # use flui_foundation::Single;
    /// # use flui_foundation::geometry::Size;
    /// # use flui_rendering::context::{BoxLayoutContext, PaintContext};
    /// # use flui_rendering::parent_data::BoxParentData;
    /// # use flui_rendering::traits::RenderBox;
    /// # #[derive(Debug, Default)]
    /// # struct Padding;
    /// # impl flui_foundation::inspect::Inspect for Padding {
    /// #     fn kind(&self) -> &'static str { "Padding" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for Padding {
    /// #     type Arity = Single;
    /// #     type ParentData = BoxParentData;
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Single>) {}
    /// fn perform_layout(
    ///     &mut self,
    ///     ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    /// ) -> flui_rendering::RenderResult<Size> {
    ///     let child_size = ctx.layout_single_child_loose()?;
    ///     ctx.position_single_child_at_origin();
    ///     Ok(ctx.constrain(child_size))
    /// }
    /// # }
    /// ```
    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> crate::error::RenderResult<Size>;

    /// Returns `true` when a clean layout computed under `cached_constraints`
    /// producing `cached_size` remains bit-for-bit valid under
    /// `incoming_constraints` without re-running `perform_layout`.
    ///
    /// Default requires exact constraint equality.
    fn constraints_hold(
        &self,
        cached_constraints: &BoxConstraints,
        cached_size: Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        let _ = cached_size;
        cached_constraints == incoming_constraints
    }

    // 2B field dedup: the box `Size` lives **only** on
    // `RenderState<BoxProtocol>` (committed from the `perform_layout`
    // return value). The former `size()` / `size_mut()` / `has_size()`
    // accessors — which forced every render object to mirror its
    // committed size in a field and risked desync — are gone. Paint and
    // hit_test read the driver-supplied size via `ctx.size()` /
    // `ctx.own_size()`; `perform_layout` returns its size directly.

    // ========================================================================
    // Hit Testing
    // ========================================================================

    /// Hit tests this render object.
    ///
    /// The default depends on the arity: a leaf is hit inside its own size;
    /// an object that can have children hands the position to them, topmost
    /// (last) first, and is hit only through a child. Implementors override
    /// to add their own target area, transforms or special hit behavior.
    ///
    /// A resting pointer is probed again only when the tree's
    /// [`HitRevision`](crate::pipeline::PipelineOwner::hit_revision) moves, which every
    /// edit of a render object through its tree does. A hit test that reads state kept
    /// outside the tree (a shared cell, a delegate) marks layout or paint when that state
    /// changes, or a resting pointer keeps hovering what it hovered.
    ///
    /// The context provides:
    /// - Position via `ctx.position()` or `ctx.x()`, `ctx.y()`
    /// - Bounds checking via `ctx.is_within_size(w, h)`
    /// - Child testing via `ctx.hit_test_child()`, `ctx.hit_test_child_at_layout_offset()`
    /// - Registering this node as hit via `ctx.register_self_hit_entry()`
    /// - A transform around a child call via `ctx.with_transform()`, `ctx.with_offset()`
    ///
    /// # Default behavior
    ///
    /// Outside its own size nothing is hit. Inside it, a leaf (an arity
    /// that admits no child) claims the hit; any other object returns
    /// whether a child, tested at its layout offset in reverse order, was
    /// hit — so a parent that forgets to override this neither swallows its
    /// children's hits nor claims empty space of its own.
    ///
    /// # Example
    ///
    /// ```
    /// # use flui_foundation::Single;
    /// # use flui_foundation::geometry::Size;
    /// # use flui_rendering::context::{BoxHitTestContext, BoxLayoutContext, PaintContext};
    /// # use flui_rendering::parent_data::BoxParentData;
    /// # use flui_rendering::traits::RenderBox;
    /// # #[derive(Debug, Default)]
    /// # struct Wrapper;
    /// # impl flui_foundation::inspect::Inspect for Wrapper {
    /// #     fn kind(&self) -> &'static str { "Wrapper" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for Wrapper {
    /// #     type Arity = Single;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>) -> flui_rendering::RenderResult<Size> {
    /// #         Ok(ctx.constraints().biggest())
    /// #     }
    /// #     fn paint(&self, _ctx: &mut PaintContext<'_, Single>) {}
    /// fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
    ///     // Start with the default bounds gate (size from RenderState).
    ///     if !ctx.is_within_own_size() {
    ///         return false;
    ///     }
    ///     // Then test children
    ///     if ctx.hit_test_child_at_layout_offset(0) {
    ///         return true;
    ///     }
    ///     // This object is the hit target
    ///     ctx.register_self_hit_entry();
    ///     true
    /// }
    /// # }
    /// ```
    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Self::Arity, Self::ParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        if !<Self::Arity as Arity>::validate_count(1) {
            return true;
        }
        (0..ctx.child_count())
            .rev()
            .any(|index| ctx.hit_test_child_at_layout_offset(index))
    }

    // ========================================================================
    // Coordinate Conversion — see `PipelineOwner`, not here
    // ========================================================================
    //
    // `local_to_global` / `global_to_local` used to live here as `&self`
    // methods returning `point` unchanged. They were identity stubs, and they
    // could not be anything else: a FLUI render object has no parent link and no
    // owner, so `self` cannot know where it is.
    //
    // ADR-0021 removed them and put the real thing on the pipeline, which
    // does own the tree:
    //
    //   PipelineOwner::transform_to(descendant, ancestor)
    //   PipelineOwner::local_to_global(id, point, ancestor)
    //   PipelineOwner::global_to_local(id, point, ancestor)

    // ========================================================================
    // Intrinsic Dimensions
    // ========================================================================
    //
    // Pure functions of the object's configuration plus the SAME
    // queries on children (through the ctx — objects hold no child
    // pointers). Callers go through the pipeline
    // (`PipelineOwner::box_intrinsic_dimension`), which memoizes every
    // level in the per-node layout cache and clears it on
    // `mark_needs_layout` with boundary-crossing escalation
    // The caching wrapper layer IS the pipeline; there is deliberately
    // no uncached `get_*` mirror on the trait.

    /// Computes the minimum intrinsic width for a given height.
    ///
    /// Default: `0.0` (a bare render box reports no
    /// intrinsic extent; containers override and fold their children's
    /// answers via `ctx`).
    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// Computes the maximum intrinsic width for a given height.
    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// Computes the minimum intrinsic height for a given width.
    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// Computes the maximum intrinsic height for a given width.
    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    // ========================================================================
    // Dry Layout
    // ========================================================================

    /// Computes the size this box would have given the constraints,
    /// without laying out — a pure mirror of `perform_layout`'s sizing
    /// logic. Children are probed through `ctx` (memoized by the
    /// pipeline). Queried via `PipelineOwner::box_dry_layout`.
    fn compute_dry_layout(
        &self,
        _constraints: BoxConstraints,
        _ctx: &mut crate::context::BoxDryLayoutContext<'_>,
    ) -> crate::error::RenderResult<Size> {
        Ok(Size::ZERO)
    }

    // ========================================================================
    // Baseline
    // ========================================================================

    /// Computes the distance from the top of the box to its first baseline.
    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Whether this box answers a live baseline query with its only child's.
    ///
    /// The driver adds the child's committed vertical layout offset. A sizing
    /// or positioning wrapper can opt in without caching child baselines.
    /// `forward_single_child_box_queries!` sets this for pure proxies.
    /// This method exists because [`Self::compute_distance_to_actual_baseline`]
    /// takes no context and so cannot reach the child; the layout driver walks
    /// to the child on this object's behalf. See
    /// [`RenderObject::line_owner`].
    ///
    /// An object that overrides `compute_distance_to_actual_baseline` to a real
    /// value, or deliberately to `None`, must
    /// leave this `false`.
    fn forwards_baseline_to_only_child(&self, _baseline: TextBaseline) -> bool {
        false
    }

    /// Computes the dry baseline for the given constraints — where the
    /// first baseline WOULD sit after a layout with these constraints.
    /// Memoized per `(constraints, baseline)` by the pipeline
    /// (`PipelineOwner::box_dry_baseline`); the cached entry includes a
    /// computed `None`. Children are probed through `ctx`.
    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut crate::context::BoxDryBaselineContext<'_>,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    // ========================================================================
    // Painting
    // ========================================================================

    /// Records this render object's paint fragment.
    ///
    /// The context provides:
    /// - A recording canvas pre-translated to this node's origin via
    ///   `ctx.canvas()` — **draw in local coordinates**, no offset
    ///   arithmetic
    /// - Child splicing via `ctx.paint_child()` (arity-gated: `Leaf`
    ///   has no child methods at compile time)
    /// - Clip scopes that cover children via `ctx.with_clip_rect()`
    ///   and friends
    ///
    /// Paint is a sans-IO encoder pass: the recorded fragment is
    /// replayed into the layer tree by the pipeline; this method never
    /// touches the live render tree.
    ///
    /// # Example
    ///
    /// ```
    /// # use flui_foundation::Single;
    /// # use flui_foundation::geometry::{Point, Rect, Size};
    /// # use flui_painting::paint::Paint;
    /// # use flui_rendering::context::{BoxLayoutContext, PaintContext};
    /// # use flui_rendering::parent_data::BoxParentData;
    /// # use flui_rendering::traits::RenderBox;
    /// # #[derive(Debug, Default)]
    /// # struct Panel;
    /// # impl flui_foundation::inspect::Inspect for Panel {
    /// #     fn kind(&self) -> &'static str { "Panel" }
    /// #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    /// # }
    /// # impl RenderBox for Panel {
    /// #     type Arity = Single;
    /// #     type ParentData = BoxParentData;
    /// #     fn perform_layout(&mut self, ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>) -> flui_rendering::RenderResult<Size> {
    /// #         Ok(ctx.constraints().biggest())
    /// #     }
    /// fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
    ///     // Draw background in local coordinates (size from RenderState).
    ///     let bounds = Rect::from_origin_size(Point::ZERO, ctx.size());
    ///     ctx.canvas().draw_rect(bounds, &Paint::default());
    ///     // Splice the child at its laid-out offset.
    ///     ctx.paint_child();
    /// }
    /// # }
    /// ```
    ///
    /// The default implementation splices all children in tree order
    /// — pass-through containers need no override. An override that does NOT call any
    /// child-painting method hides its subtree (offstage semantics).
    fn paint(&self, ctx: &mut crate::context::PaintContext<'_, Self::Arity>) {
        ctx.paint_children_in_order();
    }

    // ========================================================================
    // Effect Layers
    // ========================================================================
    //
    // Override `paint_effects` to have the pipeline wrap children in this
    // node's own effect layers. The blanket `impl RenderObject<BoxProtocol>
    // for T` forwards every call from the `RenderObject<P>` surface to these
    // RenderBox methods — concrete types override here, not on RenderObject.

    /// Whether this node is a repaint boundary.
    ///
    /// Override and return `true` to have the pipeline allocate a dedicated
    /// compositing layer for this subtree.  When the child tree repaints, only
    /// this subtree's layer is invalidated — siblings and ancestors keep their
    /// cached paint output.
    ///
    /// Default: `false`. See [`RenderObject::is_repaint_boundary`].
    fn is_repaint_boundary(&self) -> bool {
        false
    }

    /// Whether descendants measure their paint position from this node.
    ///
    /// Default: `false`. See [`RenderObject::is_paint_anchor`].
    fn is_paint_anchor(&self) -> bool {
        false
    }

    /// The popup of its window on whose surface this node's subtree is shown, if on one.
    ///
    /// Default: `None`. See [`RenderObject::popup`].
    fn popup(&self) -> Option<PopupId> {
        None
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
    /// Default: `None`. See [`RenderObject::paint_effects`]
    /// for the full contract (pure in `(self, size)`, no user code, also
    /// read by the default [`Self::apply_paint_transform`] outside any paint
    /// walk).
    fn paint_effects(&self, size: flui_foundation::geometry::Size) -> Option<PaintEffects> {
        let _ = size;
        None
    }

    /// How far this box's whole drawing, its children included, is shown from where the box
    /// lies, by a plain move that is worth no layer.
    ///
    /// Default: `None`. See [`RenderObject::own_move`].
    fn own_move(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Offset> {
        let _ = size;
        None
    }

    /// The transform this box's own drawing is placed under, in its local space.
    ///
    /// Default: [`Self::paint_effects`]'s transform, with its track at rest, over
    /// [`Self::own_move`]. See [`RenderObject::drawn_transform`] for when to override.
    fn drawn_transform(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        with_move(
            <Self as RenderBox>::paint_effects(self, size)
                .and_then(|effects| effects.matrix_at_rest()),
            <Self as RenderBox>::own_move(self, size),
        )
    }

    /// Composes onto `transform` the mapping from child `child`'s local space
    /// into this box's local space.
    ///
    /// Default: [`paint_effects`](Self::paint_effects)'s transform, then
    /// [`own_move`](Self::own_move), then a translation by the child's committed paint offset:
    /// the paint pipeline's own composition. See [`RenderObject::apply_paint_transform`]
    /// for when to override, and for the right-multiplication convention.
    fn apply_paint_transform(
        &self,
        child: usize,
        child_offset: flui_foundation::geometry::Offset,
        size: flui_foundation::geometry::Size,
        transform: &mut flui_foundation::geometry::Matrix4,
    ) {
        let _ = child;
        if let Some(matrix) = with_move(
            <Self as RenderBox>::paint_effects(self, size)
                .and_then(|effects| effects.matrix_at_rest()),
            <Self as RenderBox>::own_move(self, size),
        ) {
            *transform *= matrix;
        }
        transform.translate_within(child_offset.dx, child_offset.dy);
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

    /// The expanded hit area this box claims beyond its own bounds.
    ///
    /// Default: `None`. See [`RenderObject::hit_slop_area`].
    fn hit_slop_area(
        &self,
        size: flui_foundation::geometry::Size,
        kind: flui_interaction::events::PointerKind,
    ) -> Option<flui_foundation::geometry::Rect> {
        let _ = (size, kind);
        None
    }

    /// Whether this type is hit only inside its own laid-out size: its
    /// [`hit_test`](Self::hit_test) never claims a position outside it, and it
    /// has no [`hit_test_transform`](Self::hit_test_transform) and no
    /// [`hit_slop_area`](Self::hit_slop_area).
    ///
    /// The walk enforces it, so the declaration holds by construction: a
    /// position outside the size misses before anything of the type is asked,
    /// and a debug build asserts the transform and the area are `None`. A parent
    /// whose children all declare it finds the child under a position from
    /// their laid-out rects (`BoxHitTestContext::hit_test_children_in_sequence`,
    /// ADR-0440). A type whose `hit_test` misses at once outside
    /// `ctx.is_within_own_size()` and that has neither hook can declare it. See
    /// [`RenderObject::hit_test_stays_in_size`]. Default: `false`.
    const HIT_TEST_STAYS_IN_SIZE: bool = false;

    /// Whether this type adds input regions in [`Self::describe_input_regions`]; a type
    /// that calls `InputRegionSink::add` sets it, and a region from a type that does not
    /// is never collected. See [`RenderObject::reports_input_regions`]. Default: `false`.
    const REPORTS_INPUT_REGIONS: bool = false;

    /// The input regions this box claims, in local coordinates.
    ///
    /// Default: none. See [`RenderObject::describe_input_regions`].
    fn describe_input_regions(
        &self,
        size: flui_foundation::geometry::Size,
        regions: &mut crate::input_regions::InputRegionSink,
    ) {
        let _ = (size, regions);
    }

    /// Whether a hit on this box keeps the position from expanded hit areas.
    ///
    /// Default: `false`. See [`RenderObject::blocks_hit_slop`].
    fn blocks_hit_slop(&self) -> bool {
        false
    }

    /// Whether this box joins the hit path whenever a descendant joined it. Default:
    /// `false`. See [`RenderObject::joins_hits_below`].
    fn joins_hits_below(&self) -> bool {
        false
    }

    /// What this box's entry of a hit path carries. See [`RenderObject::targets`].
    fn targets(&self) -> Targets {
        Targets::NONE
    }

    // ========================================================================
    // Semantics / Hot Reload
    // ========================================================================

    /// Describes semantic properties for accessibility.
    ///
    /// Default: no-op. See
    /// [`RenderObject::describe_semantics_configuration`].
    fn describe_semantics_configuration(
        &self,
        _config: &mut flui_semantics::SemanticsConfiguration,
    ) {
    }

    /// Independently keyed accessible parts of this box's custom content.
    /// See [`RenderObject::semantics_regions`].
    fn semantics_regions(&self, _size: Size) -> flui_semantics::SemanticsRegions {
        flui_semantics::SemanticsRegions::default()
    }

    /// Whether the semantics assembly walk should skip this box's entire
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
    /// Default: `true` — every child is visited. An object that keeps children
    /// it does not present overrides this to drop them, which is the only way
    /// to exclude a child that is *structurally* absent from the presentation
    /// rather than merely un-laid-out.
    ///
    /// [`Self::excludes_semantics_subtree`] is the whole-subtree version and
    /// answers a different question: "none of my descendants", versus "this
    /// child of mine". `RenderTheater` needs the second — its offstage entries
    /// are real children it deliberately does not show.
    ///
    /// **Not** covered by the placed-generation stamp, which is why this
    /// exists. That stamp excludes a child a parent *stopped* laying out; a
    /// child skipped from its very first pass was never stamped, and an
    /// unstamped child reads as placed by design (the stamp may only remove a
    /// child that demonstrably fell out, or a parent laying out through a path
    /// of its own would hide its whole subtree). So exclusion by stamp is
    /// history-dependent, and this is not. `size` supplies committed geometry
    /// for size-dependent presentation, as in [`Self::describe_approximate_paint_clip`].
    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        true
    }

    /// How this box's content stands to `size`, the size it took: whether its children are
    /// meant to stand inside it, and whether a text of its own is shown whole.
    ///
    /// Read only by the screen audit, between frames. Default: [`ContentFit::Unjudged`](super::ContentFit::Unjudged).
    /// See [`RenderObject::content_fit`].
    fn content_fit(&self, _size: Size) -> crate::traits::ContentFit {
        crate::traits::ContentFit::Unjudged
    }

    /// The rect, in this node's coordinates, outside which child paint is not
    /// visible.
    ///
    /// Default: `None`. See [`RenderObject::describe_approximate_paint_clip`].
    fn describe_approximate_paint_clip(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        None
    }

    /// The rect, in this node's coordinates, outside which a child carries no
    /// accessibility presence.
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
    /// holds (an animation controller driving its own layout, a
    /// delegate's repaint notifier driving paint) and self-mark on notify
    /// via the handle. Default: no-op. See
    /// [`RenderObject::attach`].
    fn attach(&mut self, handle: crate::pipeline::LocalRenderInvalidationHandle) {
        let _ = handle;
    }

    /// See [`RenderObject::keeps_hits_at`].
    fn keeps_hits_at(&self, at: flui_layer::TrackTime) -> bool {
        let _ = at;
        false
    }

    /// The scene this box's paint effects stated a track in was drawn with one of them settled
    /// by `at`. Default: [`RenderUpdateImpact::NONE`](crate::RenderUpdateImpact::NONE). See
    /// [`RenderObject::track_settled`].
    fn track_settled(&mut self, at: flui_layer::TrackTime) -> crate::RenderUpdateImpact {
        let _ = at;
        crate::RenderUpdateImpact::NONE
    }

    /// Tears down whatever [`Self::attach`] subscribed to, before this
    /// render object leaves the tree.
    ///
    /// Default: no-op. See
    /// [`RenderObject::detach`].
    fn detach(&mut self) {}
}

/// Text baseline types for baseline alignment.
///
/// Re-exported from `flui-painting`, the single definition in the workspace.
pub use flui_painting::typography::TextBaseline;

// ============================================================================
// Blanket Implementation of RenderObject<BoxProtocol> for RenderBox
// ============================================================================

/// Automatic implementation of `RenderObject<BoxProtocol>` for all RenderBox
/// types.
///
/// This blanket impl bridges the typed RenderBox API (with Arity/ParentData)
/// and the protocol-specific `RenderObject<P>` trait needed for storage.
///
/// `perform_layout_raw` wraps the walk's erased answers
/// ([`ErasedBoxLayoutContext`](crate::protocol::ErasedBoxLayoutContext)) in the typed
/// `BoxLayoutContext<T::Arity, T::ParentData>` and calls [`RenderBox::perform_layout`]. Its
/// result passes directly to the pipeline; an error supplies no geometry for this request.
///
/// `hit_test_raw` wraps the driver's child recursion in a typed `BoxHitTestContext` and
/// calls `RenderBox::hit_test`; `paint_raw` wraps the pipeline's `FragmentRecorder` in the
/// typed `PaintContext<T::Arity>` and calls `RenderBox::paint`.
///
/// Note: This requires T to also implement Inspect since `RenderObject<P>`
/// requires it.
impl<T> RenderObject<BoxProtocol> for T
where
    T: RenderBox + flui_foundation::inspect::Inspect,
{
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as crate::protocol::Protocol>::ErasedLayoutContext<'_>,
    ) -> crate::error::RenderResult<Size> {
        let mut layout_ctx =
            crate::context::BoxLayoutContext::<T::Arity, T::ParentData>::from_erased(ctx);
        T::perform_layout(self, &mut layout_ctx)
    }

    fn constraints_hold(
        &self,
        cached_constraints: &BoxConstraints,
        cached_geometry: &Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        <T as RenderBox>::constraints_hold(
            self,
            cached_constraints,
            *cached_geometry,
            incoming_constraints,
        )
    }

    fn paint_raw(
        &self,
        recorder: &mut crate::context::FragmentRecorder,
        text: crate::pipeline::TextSource<'_>,
        child_count: usize,
        size: flui_foundation::geometry::Size,
    ) {
        // The paint bridge: wrap the recorder in the typed, arity-gated
        // PaintContext and call the user's RenderBox::paint. Unlike the
        // layout bridge there is no GAT erasure — the recorder is a
        // concrete type (no ParentData in the paint surface), so the
        // re-typing is a zero-cost PhantomData re-tag. `size` is the
        // node's committed `RenderState` geometry, threaded by the
        // pipeline so paint reads `ctx.size()` (2B field dedup).
        let mut ctx =
            crate::context::PaintContext::<T::Arity>::new(recorder, text, child_count, size);
        T::paint(self, &mut ctx);
    }

    fn hit_test_raw(
        &self,
        position: flui_foundation::geometry::Offset,
        child_count: usize,
        size: flui_foundation::geometry::Size,
        hit_child: &mut dyn FnMut(
            usize,
            Option<flui_foundation::geometry::Offset>,
            Option<flui_foundation::geometry::Matrix4>,
        ) -> bool,
    ) -> HitTestOutcome {
        self.hit_test_raw_with_child_rects(
            position,
            child_count,
            size,
            crate::protocol::ChildRects::NONE,
            hit_child,
        )
    }

    fn hit_test_raw_with_child_rects(
        &self,
        position: flui_foundation::geometry::Offset,
        child_count: usize,
        size: flui_foundation::geometry::Size,
        child_rects: crate::protocol::ChildRects<'_>,
        hit_child: &mut dyn FnMut(
            usize,
            Option<flui_foundation::geometry::Offset>,
            Option<flui_foundation::geometry::Matrix4>,
        ) -> bool,
    ) -> HitTestOutcome {
        let mut ctx = crate::context::BoxHitTestContext::<T::Arity, T::ParentData>::new(
            position,
            size,
            child_count,
            child_rects,
            hit_child,
        );
        let blocks_below = T::hit_test(self, &mut ctx);
        HitTestOutcome {
            pointer_target: ctx.self_hit_pointer_target(),
            cursor: ctx.take_self_hit_cursor(),
            ..HitTestOutcome::new(
                ctx.self_hit_entry_registered() || blocks_below,
                blocks_below,
            )
        }
    }

    fn intrinsic_raw(
        &self,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
        ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        // Preserve the driver's complete mutable query capability at the
        // typed bridge: text and recursive child queries cannot be split.
        use crate::storage::IntrinsicDimension as Dim;
        match dimension {
            Dim::MinWidth => T::compute_min_intrinsic_width(self, extent, ctx),
            Dim::MaxWidth => T::compute_max_intrinsic_width(self, extent, ctx),
            Dim::MinHeight => T::compute_min_intrinsic_height(self, extent, ctx),
            Dim::MaxHeight => T::compute_max_intrinsic_height(self, extent, ctx),
        }
    }

    fn dry_layout_raw(
        &self,
        constraints: BoxConstraints,
        ctx: &mut crate::context::BoxDryLayoutContext<'_>,
    ) -> crate::error::RenderResult<Size> {
        T::compute_dry_layout(self, constraints, ctx)
    }

    fn dry_baseline_raw(
        &self,
        constraints: BoxConstraints,
        baseline: crate::traits::TextBaseline,
        ctx: &mut crate::context::BoxDryBaselineContext<'_>,
    ) -> crate::error::RenderResult<Option<f64>> {
        T::compute_dry_baseline(self, constraints, baseline, ctx)
    }

    fn actual_baseline_raw(
        &self,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        T::compute_distance_to_actual_baseline(self, baseline)
    }

    fn line_owner(&self, baseline: TextBaseline) -> LineOwner {
        if <T as RenderBox>::forwards_baseline_to_only_child(self, baseline) {
            LineOwner::FirstChild
        } else {
            LineOwner::Itself
        }
    }

    // Effect-layer and lifecycle forwards — mirror the `actual_baseline_raw`
    // pattern: call into the RenderBox method so overrides on RenderBox are
    // visible through `&dyn RenderObject<BoxProtocol>`.
    fn is_repaint_boundary(&self) -> bool {
        <T as RenderBox>::is_repaint_boundary(self)
    }

    fn is_paint_anchor(&self) -> bool {
        <T as RenderBox>::is_paint_anchor(self)
    }

    fn popup(&self) -> Option<PopupId> {
        <T as RenderBox>::popup(self)
    }

    fn skip_paint(&self, size: flui_foundation::geometry::Size) -> bool {
        <T as RenderBox>::skip_paint(self, size)
    }

    fn paint_effects(&self, size: flui_foundation::geometry::Size) -> Option<PaintEffects> {
        <T as RenderBox>::paint_effects(self, size)
    }

    fn own_move(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Offset> {
        <T as RenderBox>::own_move(self, size)
    }

    fn drawn_transform(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        <T as RenderBox>::drawn_transform(self, size)
    }

    fn apply_paint_transform(
        &self,
        child: usize,
        child_offset: flui_foundation::geometry::Offset,
        size: flui_foundation::geometry::Size,
        transform: &mut flui_foundation::geometry::Matrix4,
    ) {
        <T as RenderBox>::apply_paint_transform(self, child, child_offset, size, transform);
    }

    fn hit_test_transform(
        &self,
        size: flui_foundation::geometry::Size,
        at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        <T as RenderBox>::hit_test_transform(self, size, at)
    }

    fn hit_slop_area(
        &self,
        size: flui_foundation::geometry::Size,
        kind: flui_interaction::events::PointerKind,
    ) -> Option<flui_foundation::geometry::Rect> {
        <T as RenderBox>::hit_slop_area(self, size, kind)
    }

    fn hit_test_stays_in_size(&self) -> bool {
        <T as RenderBox>::HIT_TEST_STAYS_IN_SIZE
    }

    fn reports_input_regions(&self) -> bool {
        <T as RenderBox>::REPORTS_INPUT_REGIONS
    }

    fn describe_input_regions(
        &self,
        size: flui_foundation::geometry::Size,
        regions: &mut crate::input_regions::InputRegionSink,
    ) {
        <T as RenderBox>::describe_input_regions(self, size, regions);
    }

    fn blocks_hit_slop(&self) -> bool {
        <T as RenderBox>::blocks_hit_slop(self)
    }

    fn joins_hits_below(&self) -> bool {
        <T as RenderBox>::joins_hits_below(self)
    }

    fn targets(&self) -> Targets {
        <T as RenderBox>::targets(self)
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        <T as RenderBox>::describe_semantics_configuration(self, config);
    }

    fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
        <T as RenderBox>::visits_child_for_semantics(self, child_slot, size)
    }

    fn content_fit(&self, size: Size) -> crate::traits::ContentFit {
        <T as RenderBox>::content_fit(self, size)
    }

    fn semantics_regions(&self, size: Size) -> flui_semantics::SemanticsRegions {
        <T as RenderBox>::semantics_regions(self, size)
    }

    fn excludes_semantics_subtree(&self) -> bool {
        <T as RenderBox>::excludes_semantics_subtree(self)
    }

    fn reading_rank(&self) -> i32 {
        <T as RenderBox>::reading_rank(self)
    }

    fn describe_approximate_paint_clip(
        &self,
        child_slot: usize,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        <T as RenderBox>::describe_approximate_paint_clip(self, child_slot, size)
    }

    fn describe_semantics_clip(
        &self,
        child_slot: usize,
        size: flui_foundation::geometry::Size,
    ) -> Option<crate::traits::SemanticsClip> {
        <T as RenderBox>::describe_semantics_clip(self, child_slot, size)
    }

    fn pinned_before_child(
        &self,
        child_slot: usize,
        parent_data: Option<&dyn crate::parent_data::ParentData>,
    ) -> crate::traits::PinnedBefore {
        let parent_data = parent_data.and_then(|data| data.downcast_ref::<T::ParentData>());
        <T as RenderBox>::pinned_before_child(self, child_slot, parent_data)
    }

    fn inspect_layout(
        &self,
        _size: flui_foundation::geometry::Size,
        out: &mut flui_foundation::inspect::Fields<'_>,
    ) {
        <T as RenderBox>::inspect_layout(self, out);
    }

    fn reassemble(&mut self) {
        <T as RenderBox>::reassemble(self);
    }

    fn attach(&mut self, handle: crate::pipeline::LocalRenderInvalidationHandle) {
        <T as RenderBox>::attach(self, handle);
    }

    fn keeps_hits_at(&self, at: flui_layer::TrackTime) -> bool {
        <T as RenderBox>::keeps_hits_at(self, at)
    }

    fn track_settled(&mut self, at: flui_layer::TrackTime) -> crate::RenderUpdateImpact {
        <T as RenderBox>::track_settled(self, at)
    }

    fn detach(&mut self) {
        <T as RenderBox>::detach(self);
    }

    fn child_parent_data_type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<T::ParentData>()
    }
}
