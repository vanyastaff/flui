//! `RenderObject<P>` trait - Protocol-aware base trait for render objects.
//!
//! This module defines the core `RenderObject<P>` trait that all concrete
//! render objects implement through their protocol-specific traits (RenderBox,
//! RenderSliver).
//!
//! # Architecture
//!
//! FLUI uses a three-tree architecture:
//!
//! ```text
//! View Tree (immutable) → Element Tree (mutable) → Render Tree (layout/paint)
//! ```
//!
//! The render tree is built from protocol-aware render objects that use the
//! `RenderObject<P>` trait, where `P` is either `BoxProtocol` or
//! `SliverProtocol`.
//!
//! # Protocol System
//!
//! Instead of implementing `RenderObject<P>` directly, users implement:
//! - `RenderBox` for 2D box layout (most widgets)
//! - `RenderSliver` for scrollable content (lists, grids)
//!
//! These traits provide better APIs with typed contexts, Arity support, and
//! ParentData handling. Protocol adapters automatically bridge to the storage
//! layer.
//!
//! # Storage Integration
//!
//! Render objects are wrapped in `RenderEntry<P>` which adds:
//! - Tree structure via `NodeLinks` (parent, children, depth)
//! - Dirty state via `RenderState<P>` (needs_layout, needs_paint, etc)
//! - Owner-local access via `PipelineCell` (the owning tree belongs to
//!   exactly one `PipelineOwner` on exactly one thread)

use std::any::TypeId;

/// Why a parent limits its children's accessibility geometry.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum SemanticsClip {
    /// Content outside these bounds is semantically excluded.
    Bounds(flui_foundation::geometry::Rect<f64>),
    /// A viewport's materialization cache, rather than author exclusion.
    /// Laid-out descendants remain addressable when a reveal ancestor exists.
    ScrollCache {
        /// What the viewport keeps laid out: its own bounds and the cache past them.
        bounds: flui_foundation::geometry::Rect<f64>,
        /// The axis the viewport scrolls: its clip cuts nothing along it that a scroll does not show.
        along: flui_foundation::geometry::Axis,
    },
}

/// What a scrolling container keeps painted over the leading edge that a child of it scrolls to:
/// the answer of [`RenderObject::pinned_before_child`].
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub enum PinnedBefore {
    /// Nothing the container knows of.
    #[default]
    Nothing,
    /// What the children in these slots keep covered past their own end
    /// ([`SliverGeometry::pinned_extent`](crate::constraints::SliverGeometry::pinned_extent)).
    Children(std::ops::Range<usize>),
    /// This much, in logical pixels: a row the container pins by itself.
    Extent(f64),
}

use flui_foundation::PopupId;
use flui_foundation::inspect::Inspect;
use std::any::Any;

use crate::{
    layout::{Room, Targets},
    protocol::Protocol,
    traits::{PaintEffects, with_move},
};
use flui_interaction::pointer::{CursorRequest, PointerTarget};
use flui_semantics::SemanticsConfiguration;

/// Result of a raw hit-test bridge call.
///
/// Hit testing has two related but separate effects: a render object
/// may add itself to the hit-test path, and it may return `true` to stop
/// sibling traversal behind it. `HitTestBehavior::Translucent` relies on that
/// split: it contributes an entry but can still let lower siblings be tested.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HitTestOutcome {
    /// Whether the pipeline should append this render object to the global
    /// hit-test path.
    pub add_self: bool,

    /// Whether the parent should treat this subtree as having consumed the hit
    /// and stop testing siblings visually behind it.
    pub blocks_below: bool,

    /// The pointer target this hit routes to, in place of the node-wide
    /// [`RenderObject::targets`]: the part of the node under the
    /// position decides it. `None` keeps the node-wide target.
    pub pointer_target: Option<PointerTarget>,

    /// The cursor this hit asks for, in place of the node-wide
    /// [`RenderObject::targets`]. `None` keeps the node-wide request.
    pub cursor: Option<CursorRequest>,
}

impl HitTestOutcome {
    /// A complete miss: no entry and no sibling blocking.
    #[must_use]
    pub const fn miss() -> Self {
        Self::new(false, false)
    }

    /// The legacy/default behavior where adding self and blocking siblings are
    /// coupled to the same boolean.
    #[must_use]
    pub const fn from_hit(hit: bool) -> Self {
        Self::new(hit, hit)
    }

    /// Add the current render object to the hit path without blocking lower
    /// siblings. This is the translucent side effect.
    #[must_use]
    pub const fn add_self_without_blocking() -> Self {
        Self::new(true, false)
    }

    /// Builds an outcome from explicit entry/blocking bits, with the
    /// node-wide pointer target and cursor.
    #[must_use]
    pub const fn new(add_self: bool, blocks_below: bool) -> Self {
        Self {
            add_self,
            blocks_below,
            pointer_target: None,
            cursor: None,
        }
    }

    /// This outcome with `target` as the pointer target of the hit.
    #[must_use]
    pub fn with_pointer_target(mut self, target: PointerTarget) -> Self {
        self.pointer_target = Some(target);
        self
    }

    /// This outcome with `cursor` as the cursor the hit asks for.
    #[must_use]
    pub fn with_cursor(mut self, cursor: CursorRequest) -> Self {
        self.cursor = Some(cursor);
        self
    }
}

/// Whose line of text a box answers a live baseline query with
/// ([`RenderObject::line_owner`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LineOwner {
    /// The box itself, by [`RenderObject::actual_baseline_raw`].
    Itself,
    /// The first shown child, in their order, that has a line, unless the box has a child and names a
    /// line of its own over it.
    FirstChild,
    /// The child in this slot, whatever the others have.
    Child(usize),
    /// Whichever shown child has the line nearest to the top of the box.
    HighestChild,
}

/// Base trait for all render objects in the render tree.
///
/// This trait defines the minimal interface required by the storage layer
/// to execute layout, painting, and hit testing. Users don't implement this
/// trait directly - instead, they implement protocol-specific traits like
/// `RenderBox` or `RenderSliver` which provide better APIs with typed
/// contexts and Arity/ParentData support.
///
/// # Type Parameters
///
/// - `P`: The layout protocol (BoxProtocol or SliverProtocol)
///
/// # Effect-layer and Lifecycle Methods
///
/// `RenderObject<P>` carries seven defaulted methods that are the former
/// capability-supertrait surface, now inlined directly on this trait so
/// concrete types need no boilerplate impl blocks:
///
/// - `paint_effects`, `skip_paint`, `hit_test_transform` — paint-effect
///   hooks (default `NONE`/`false`/`None`)
/// - `describe_semantics_configuration` — accessibility hook (default no-op)
/// - `reassemble` — hot-reload hook (default no-op; see note below)
/// - `attach`/`detach` — tree-lifecycle hook (default no-op; see
///   *Tree-lifecycle note* below)
///
/// All default to no-op / `None`. Override on `RenderBox` or `RenderSliver`
/// (the blanket impls forward every call from `RenderObject<P>` to the
/// protocol-specific trait). Direct `RenderObject<P>` impls (e.g.
/// `RenderRoot`) get the defaults for free.
///
/// # Hot-reload note
///
/// `reassemble` here is an object-local hook and defaults to a no-op, because a
/// render object holds no pipeline-owner handle and cannot reach the dirty
/// queues itself. The real reassemble is a pipeline-owner operation —
/// [`PipelineOwner::reassemble`](crate::pipeline::PipelineOwner::reassemble)
/// traverses the tree and marks all three phases. This object-level
/// hook exists for a concrete object that must do additional per-object work on
/// reload; the framework's tree-wide reassemble does not depend on it.
///
/// # Tree-lifecycle note
///
/// `attach`/`detach` (ADR-0013) are the seam a render object that must mark
/// **itself** dirty out-of-band — an owned animation controller driving its
/// own layout, a delegate's repaint `Listenable` driving paint — subscribes
/// through: `attach` hands over a generational, least-privilege
/// [`LocalRenderInvalidationHandle`](crate::pipeline::LocalRenderInvalidationHandle) bound to this node;
/// `detach` is where the subscription is torn down. Neither is a hot path:
/// both fire only on structural insert/remove
/// ([`PipelineOwner::insert`](crate::pipeline::PipelineOwner::insert) and
/// its siblings,
/// [`PipelineOwner::remove_render_object`](crate::pipeline::PipelineOwner::remove_render_object)),
/// never mid-layout/paint/hit-test.
///
/// # Storage Integration
///
/// Render objects are wrapped in `RenderEntry<P>` which adds:
/// - Tree structure via `NodeLinks` (parent, children, depth)
/// - Dirty state via `RenderState<P>` (needs_layout, needs_paint, etc)
/// - Owner-local access via `PipelineCell` (a `RenderTree` belongs to
///   exactly one `PipelineOwner`, running on exactly one thread; there is no
///   cross-thread mutable access to guard)
///
/// The storage layer calls these trait methods to drive the rendering pipeline.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a render object for the `{P}` protocol",
    label = "no `RenderObject<{P}>` for `{Self}`",
    note = "render objects implement the protocol trait instead: `RenderBox` (box protocol) or `RenderSliver` (sliver protocol), plus `flui_foundation::inspect::Inspect`; `RenderObject<P>` then follows from a blanket impl. A configuration (`#[derive(RenderConfig)]`) becomes one in `flui_rendering::layout::Mounted::new`"
)]
pub trait RenderObject<P: Protocol>: Inspect + Any {
    // ========================================================================
    // Core Operations
    // ========================================================================

    /// Performs layout with a protocol-erased layout context.
    ///
    /// Called by `RenderEntry::layout_leaf_only()` (leaf path) and the
    /// pipeline's `layout_dirty_root` (the parent+children
    /// disjoint-borrow path). Returns either the computed geometry on
    /// success, or a typed [`RenderError`] on contract violation.
    ///
    /// **Users don't implement this directly.** Protocol traits like
    /// `RenderBox` provide blanket implementations that wrap the erased context in the typed
    /// one of the object's arity and parent data and call [`RenderBox::perform_layout`].
    ///
    /// The [`Protocol::ErasedLayoutContext`] GAT resolves to the
    /// per-protocol trait-object form: `dyn ErasedBoxLayoutContext` for
    /// `BoxProtocol`, `dyn ErasedSliverLayoutContext` for `SliverProtocol`.
    ///
    /// [`RenderBox::perform_layout`]: crate::traits::RenderBox::perform_layout
    /// [`Protocol::ErasedLayoutContext`]: crate::protocol::Protocol::ErasedLayoutContext
    /// [`RenderError`]: crate::error::RenderError
    /// [`RenderError::Poisoned`]: crate::error::RenderError::Poisoned
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <P as Protocol>::ErasedLayoutContext<'_>,
    ) -> crate::error::RenderResult<P::Geometry>;

    /// Records this render object's paint fragment.
    ///
    /// Called by the paint walk after layout. The recorder is
    /// pre-positioned at this node's origin in the current layer
    /// space; `child_count` is the number of tree children.
    ///
    /// **Users don't implement this directly.** Protocol traits provide
    /// blanket implementations that wrap the recorder in the typed,
    /// arity-gated [`PaintContext`](crate::context::PaintContext) and call the
    /// protocol-level `paint` (e.g.
    /// [`RenderBox::paint`](crate::traits::RenderBox::paint)). The
    /// recorded fragment is replayed into the layer tree by the
    /// pipeline owner — paint never touches the live tree (sans-IO).
    ///
    /// `size` is the node's laid-out paint size in local pixels — for
    /// the box protocol it is `RenderState::geometry` (the box's
    /// `Size`); for the sliver protocol it is the absolute paint size
    /// (`RenderState::absolute_paint_size`). The pipeline resolves it
    /// from [`RenderState`](crate::storage::RenderState) — the **sole**
    /// owner of geometry — and hands it in, so paint code reads
    /// `ctx.size()` instead of a per-object `size` field (2B field
    /// dedup: render objects no longer cache their own geometry).
    ///
    /// `text` is the UI runtime's text context as the walk carries it to
    /// this node: the blanket hands it to the context, whose
    /// [`PaintContext::text`](crate::context::PaintContext::text) lends it
    /// only when the render object asks, recording the node for a font
    /// change.
    fn paint_raw(
        &self,
        recorder: &mut crate::context::FragmentRecorder,
        text: crate::pipeline::TextSource<'_>,
        child_count: usize,
        size: flui_foundation::geometry::Size,
    );

    /// Hit tests this render object with raw protocol types.
    ///
    /// Called by the hit-test walk. `position` is in this node's local
    /// space; `child_count` is the number of tree children; `hit_child`
    /// recurses into a child subtree — `Some(p)` at an exact position
    /// (the caller already transformed it), `None` at the child's
    /// laid-out position (`RenderState.offset`, resolved by the
    /// driver). Returns whether the position hits this node or any
    /// child. Hit entries are recorded by the driver, leaf-first.
    ///
    /// The third argument is the FORWARD (paint-direction) transform the
    /// object's own hit-test context holds open around this child call
    /// (`None` where no scope is open): the driver pushes
    /// its inverse onto the shared `HitTestResult` for the duration of
    /// the recursive call, exactly like [`hit_test_transform`]'s own
    /// forward-then-invert handling, so `HitTestEntry.transform` composes
    /// correctly. Only a box opens such scopes; a sliver always passes `None`.
    ///
    /// **Users don't implement this directly.** Protocol traits provide
    /// blanket implementations that create typed contexts and call the
    /// protocol-level `hit_test` (e.g. `RenderBox::hit_test`).
    ///
    /// `size` is the node's laid-out size in local pixels, resolved by
    /// the driver from [`RenderState`](crate::storage::RenderState)
    /// (geometry's sole owner). The box protocol uses it for the default
    /// bounds gate (`ctx.is_within_own_size()`); the sliver protocol
    /// ignores it (the driver owns the geometry/cross-axis gate). Render
    /// objects no longer cache their own size (2B field dedup).
    ///
    /// [`hit_test_transform`]: Self::hit_test_transform
    fn hit_test_raw(
        &self,
        position: P::Position,
        child_count: usize,
        size: flui_foundation::geometry::Size,
        hit_child: &mut dyn FnMut(
            usize,
            Option<P::Position>,
            Option<flui_foundation::geometry::Matrix4>,
        ) -> bool,
    ) -> HitTestOutcome;

    /// [`hit_test_raw`](Self::hit_test_raw), with the laid-out rects of this
    /// node's children that the walk lends.
    ///
    /// A seam between the walk and the box protocol's typed hit test, not a
    /// method to implement or call: `RenderBox` types reach the rects through
    /// `BoxHitTestContext::hit_test_children_in_sequence`.
    ///
    /// The box walk calls this method. `child_rects` answers a child's rect
    /// only while each child of this node is hit inside it (ADR-0440); the box
    /// protocol hands it to its typed context, whose
    /// `hit_test_children_in_sequence` searches it. The default ignores it and
    /// calls [`hit_test_raw`](Self::hit_test_raw), so an object that implements
    /// the raw method alone keeps its behaviour.
    #[doc(hidden)]
    fn hit_test_raw_with_child_rects(
        &self,
        position: P::Position,
        child_count: usize,
        size: flui_foundation::geometry::Size,
        child_rects: crate::protocol::ChildRects<'_>,
        hit_child: &mut dyn FnMut(
            usize,
            Option<P::Position>,
            Option<flui_foundation::geometry::Matrix4>,
        ) -> bool,
    ) -> HitTestOutcome {
        let _ = child_rects;
        self.hit_test_raw(position, child_count, size, hit_child)
    }

    // ========================================================================
    // Intrinsic / Dry Queries
    // ========================================================================

    /// Computes one intrinsic dimension with raw protocol types.
    ///
    /// Called by the pipeline's memoizing intrinsics walk
    /// (`PipelineOwner::box_intrinsic_dimension`); results are cached
    /// per node in `RenderState`'s layout cache, never here.
    /// `ctx` answers the same question for a tree child — the
    /// driver memoizes each level, so a child probed twice with the
    /// same extent computes once.
    ///
    /// **Users don't implement this directly.** Protocol traits provide
    /// blanket implementations that forward the same complete context to
    /// the protocol-level `compute_*` methods (e.g.
    /// [`RenderBox::compute_min_intrinsic_width`](crate::traits::RenderBox::compute_min_intrinsic_width)).
    ///
    /// Text loans and recursive child queries borrow the same mutable context.
    ///
    /// Default: `0.0` for every
    /// intrinsic dimension; protocols without intrinsic sizing (sliver)
    /// keep it.
    fn intrinsic_raw(
        &self,
        _dimension: crate::storage::IntrinsicDimension,
        _extent: f64,
        _ctx: &mut crate::context::BoxIntrinsicsContext<'_>,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// Computes the dry-layout geometry for `constraints` — the
    /// geometry `perform_layout` WOULD produce, with no side effects.
    ///
    /// Same driver/memoization contract as
    /// [`intrinsic_raw`](Self::intrinsic_raw); `ctx` answers the
    /// dry-layout question for a tree child.
    ///
    /// Default: the protocol's default geometry (a wrong dry size is loud
    /// in layout tests without poisoning release builds).
    fn dry_layout_raw(
        &self,
        _constraints: P::Constraints,
        _ctx: &mut crate::context::BoxDryLayoutContext<'_>,
    ) -> crate::error::RenderResult<P::Geometry> {
        Ok(P::default_geometry())
    }

    /// Whether the node answers [`content_size_raw`](Self::content_size_raw): a box written as a
    /// [`BoxLayout`](crate::layout::BoxLayout). Any other is asked its intrinsics.
    ///
    /// Default: `false`.
    fn takes_rooms(&self) -> bool {
        false
    }

    /// The size of a box in a `room` that asks about its content (ADR-0521 §2). Asked of a node
    /// that [`takes_rooms`](Self::takes_rooms); the walk keeps the answer as it keeps an
    /// intrinsic.
    fn content_size_raw(
        &self,
        room: Room,
        _ctx: &mut crate::context::BoxDryLayoutContext<'_>,
    ) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
        Ok(room.clamp(flui_foundation::geometry::Size::ZERO))
    }

    /// Computes the dry baseline for `constraints` — where the first
    /// baseline of the given kind WOULD sit after a layout with these
    /// constraints. `None` means "this box has no baseline".
    ///
    /// Container objects that derive their baseline from a child need a
    /// child-query channel like the other memoized walks; the driver
    /// memoizes every level in the per-node layout cache.
    fn dry_baseline_raw(
        &self,
        _constraints: P::Constraints,
        _baseline: crate::traits::TextBaseline,
        _ctx: &mut crate::context::BoxDryBaselineContext<'_>,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Distance from the top of this box to its first baseline of `baseline`
    /// kind, after layout. Used by containers (`RenderBaseline`, flex
    /// baseline alignment) during `perform_layout`.
    ///
    /// Default: `None` (no baseline). Box objects override via
    /// [`RenderBox::compute_distance_to_actual_baseline`](crate::traits::RenderBox::compute_distance_to_actual_baseline).
    fn actual_baseline_raw(
        &self,
        _baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Whose line a live baseline query of this object answers with.
    ///
    /// [`Self::actual_baseline_raw`] takes no context and so has no route to a child. The layout
    /// driver reads this answer, walks to the child it names and adds the child's committed
    /// vertical layout offset, through nested boxes that do the same. Paint transforms do not rotate
    /// or scale a layout baseline.
    ///
    /// Default: [`LineOwner::Itself`]. Box objects answer [`LineOwner::FirstChild`] by
    /// [`RenderBox::forwards_baseline_to_only_child`](crate::traits::RenderBox::forwards_baseline_to_only_child),
    /// which `forward_single_child_box_queries!` sets alongside the dry-baseline
    /// forward so the two answers cannot drift apart.
    fn line_owner(&self, _baseline: crate::traits::TextBaseline) -> LineOwner {
        LineOwner::Itself
    }

    // ========================================================================
    // Optimization Boundaries
    // ========================================================================

    /// Returns whether this is a repaint boundary.
    ///
    /// Repaint boundaries create compositing layers for caching painted
    /// content. Use for widgets that change frequently (animations) or have
    /// expensive paint operations.
    ///
    /// Default: `false` (no caching)
    fn is_repaint_boundary(&self) -> bool {
        false
    }

    /// Returns whether descendants measure their paint position from this
    /// node.
    ///
    /// While a descendant paints, [`PaintContext::paint_anchor`] reports its
    /// origin relative to the nearest anchor at or above it, and that
    /// anchor's size. Painters that must agree on one coordinate space
    /// across separate nodes — a shimmer band shared by many placeholders —
    /// draw in it. Read live during paint, like
    /// [`is_repaint_boundary`](Self::is_repaint_boundary), so the answer
    /// must be constant for a given render object.
    ///
    /// Default: `false`.
    ///
    /// [`PaintContext::paint_anchor`]: crate::context::PaintContext::paint_anchor
    fn is_paint_anchor(&self) -> bool {
        false
    }

    /// The popup of its window on whose surface this node's subtree is shown, if on one
    /// (ADR-0536 §5).
    ///
    /// The window then neither draws the subtree nor finds it under a pointer: a hit test
    /// reaches it only as the root of its own surface
    /// ([`PipelineOwner::hit_test_from`](crate::pipeline::PipelineOwner::hit_test_from)), and
    /// no ancestor's clip leaves its semantics out. Such a node is a repaint boundary, opens
    /// [`PaintContext::with_popup`](crate::context::PaintContext::with_popup) around its
    /// child, and names a popup always or never, though it may come to name another.
    ///
    /// Default: `None`.
    fn popup(&self) -> Option<PopupId> {
        None
    }

    /// Returns `true` when a clean layout computed under `cached_constraints`
    /// with output `cached_geometry` remains bit-for-bit valid under
    /// `incoming_constraints`, allowing the pipeline to skip `perform_layout`
    /// and its subtree walk in O(1).
    ///
    /// Default requires exact constraint equality. Constraint-absorbing boxes
    /// (such as fixed-size `RenderConstrainedBox`, `RenderSizedBox`, and
    /// `RenderLimitedBox`) override this to absorb parent resize changes.
    fn constraints_hold(
        &self,
        _cached_constraints: &P::Constraints,
        _cached_geometry: &P::Geometry,
        _incoming_constraints: &P::Constraints,
    ) -> bool {
        false
    }

    // ========================================================================
    // Geometry Access
    // ========================================================================
    //
    // 2B field dedup: geometry lives **only** on
    // `RenderState<P>` (geometry's sole owner). The former
    // `geometry()` / `set_geometry()` / `paint_bounds()` trait methods —
    // which forced every render object to cache its own size and risked
    // desync with the committed `RenderState` value — are gone. The
    // pipeline reads `entry.state().geometry()` directly; paint / hit_test
    // receive the resolved `size` as a method argument instead.

    // ========================================================================
    // Effect Layers
    // ========================================================================

    /// Whether this render object, laid out at `size`, should suppress all child painting.
    ///
    /// Returns `true` when the node is fully transparent and no children
    /// should be painted (e.g. `RenderOpacity`
    /// at `alpha == 0`).
    ///
    /// A paint takes the subtree for one that draws nothing and does not ask
    /// again until it is told, so whatever changes the answer marks the node
    /// for paint ([`RenderUpdateImpact::PAINT`](crate::RenderUpdateImpact)).
    /// A composited-layer update does not do: a content that holds no layer of
    /// the node has nothing to patch, and the parents of the node keep what
    /// they recorded.
    ///
    /// Default: `false`.
    fn skip_paint(&self, size: flui_foundation::geometry::Size) -> bool {
        let _ = size;
        false
    }

    /// This node's own paint effects (opacity, clip, filter and transform) as one
    /// value.
    ///
    /// Default: `None`, a node with no effects of its own: most nodes, which so build no value
    /// of some hundreds of bytes. [`PaintEffects::NONE`] says the same, and is what a producer
    /// builds from.
    /// A producer overrides this method.
    ///
    /// # Contract
    ///
    /// This node's OWN effects only — never a child's. Pure in `(self,
    /// size)`: no user code runs, and the result must not depend on `paint`
    /// having already run, because the composited-layer-update patch arm
    /// calls this method without painting. It is also called by the default
    /// [`Self::apply_paint_transform`] outside any paint walk (coordinate
    /// queries such as `transform_to`), so it must stay cheap to build.
    /// [`Self::skip_paint`] is a separate, independent gate — it decides
    /// whether to paint at all, not what this node's own layers look like.
    ///
    /// Override on [`RenderBox`](crate::traits::RenderBox) or
    /// [`RenderSliver`](crate::traits::RenderSliver) — the blanket impls
    /// forward the call here.
    fn paint_effects(&self, size: flui_foundation::geometry::Size) -> Option<PaintEffects> {
        let _ = size;
        None
    }

    /// Whether the node may draw something itself, beside its children. One that does not shows
    /// nothing while it has no child, and the pipeline then leaves out every layer but the clip
    /// of its [`paint_effects`](Self::paint_effects): a filter and some blend modes change pixels
    /// nothing is drawn on. Default: `true`.
    fn draws_itself(&self) -> bool {
        true
    }

    /// Whether the node's whole picture is that of its children in order, each where the layout put it: it
    /// draws nothing, and names no effect, cut or move. The pipeline then takes its children without a
    /// call of [`paint_raw`](Self::paint_raw), where they show and where they are hidden. Default: `false`.
    fn only_holds_children(&self) -> bool {
        false
    }

    /// How far this node's whole drawing, its children included, is shown from where the node
    /// lies, when it is shown there by a plain move: a translation at rest, which is worth no
    /// layer.
    ///
    /// The paint walk records and replays the node at its origin moved by it, inside the layers
    /// of the node's own [`paint_effects`](Self::paint_effects), so the picture, the order of
    /// the effects and what a paint anchor above reads of a node below are those of the
    /// translation as a transform layer. [`Self::drawn_transform`] and
    /// [`Self::apply_paint_transform`] compose it; a node that is hit where it is shown says so
    /// in [`Self::hit_test_transform`], as it does for a transform of its effects.
    ///
    /// Pure in `(self, size)` like `paint_effects`, and read beside it. A change of it is a
    /// change of paint. An answer that is not finite is no move, as a collapsed matrix is none
    /// ([`PaintTransform::move_without_layer`](crate::traits::PaintTransform::move_without_layer)
    /// answers for a matrix).
    ///
    /// Override on [`RenderBox`](crate::traits::RenderBox); slivers take the default, `None`.
    fn own_move(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Offset> {
        let _ = size;
        None
    }

    /// The transform this node's own drawing is placed under, in its local space: where the
    /// window shows the node's box, before any ancestor's transform.
    ///
    /// Default: [`Self::paint_effects`]'s transform, with its track at rest, over
    /// [`Self::own_move`], as the pipeline paints them. Override when `paint` itself shows the
    /// node's own drawing elsewhere, or when the effects' transform moves the child alone. Pure
    /// in `(self, size)` like `paint_effects`. Read by
    /// [`PipelineOwner::presented_nodes`](crate::pipeline::PipelineOwner::presented_nodes).
    ///
    /// Override on [`RenderBox`](crate::traits::RenderBox); slivers take the default.
    fn drawn_transform(
        &self,
        size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        with_move(
            self.paint_effects(size)
                .and_then(|effects| effects.matrix_at_rest()),
            self.own_move(size),
        )
    }

    /// Composes onto `transform` the mapping from child `child`'s local
    /// coordinate space into **this** object's local coordinate space.
    ///
    /// A box object translates by the child's paint offset. It is what
    /// [`PipelineOwner::transform_to`] composes at every step of an ancestor
    /// walk.
    ///
    /// # Why the extra parameters
    ///
    /// A render object owns neither its children nor their parent data:
    /// children live in the
    /// [`RenderTree`](crate::storage::RenderTree) and geometry lives in
    /// [`RenderState`](crate::storage::RenderState). The pipeline therefore hands
    /// in what the object cannot reach — the child's committed paint offset and
    /// this node's own laid-out size.
    ///
    /// # The default is the paint pipeline's own composition
    ///
    /// The paint walk wraps children in [`paint_effects`]'s transform
    /// layer and then paints each child at its committed offset, so
    /// child-local → parent-local is `paint_effects(size).transform · own_move ·
    /// translate(child_offset)`. The default body is exactly that, which
    /// means every object whose paint follows the pipeline's default path
    /// gets a correct transform **without overriding anything**.
    ///
    /// Override only when paint *deviates*: an object that calls
    /// `PaintContext::paint_child_at` (an `offset_override`, so the committed offset is
    /// not what paints) or that pushes a per-child transform scope. In this
    /// repository that is `RenderFlow`, and a configuration with a `present` hook that moves its child
    /// (`Presented::moved_by`), whose node answers here.
    ///
    /// A sliver takes the default for its children and states a transform of one child where it
    /// places it, by [`place_child_under`](crate::context::SliverLayoutContext::place_child_under);
    /// `transform_to` composes that transform after the step this method makes.
    ///
    /// # Convention
    ///
    /// Compose on the **right**: `*transform *= step`. `transform`
    /// maps this object's local space into some outer ancestor's; the step maps
    /// the child's into this object's. Do **not** use [`Matrix4::translate`],
    /// which pre-multiplies.
    ///
    /// [`paint_effects`]: RenderObject::paint_effects
    /// [`PipelineOwner::transform_to`]: crate::pipeline::PipelineOwner::transform_to
    /// [`Matrix4::translate`]: flui_foundation::geometry::Matrix4::translate
    fn apply_paint_transform(
        &self,
        child: usize,
        child_offset: flui_foundation::geometry::Offset,
        size: flui_foundation::geometry::Size,
        transform: &mut flui_foundation::geometry::Matrix4,
    ) {
        let _ = child;
        if let Some(matrix) = with_move(
            self.paint_effects(size)
                .and_then(|effects| effects.matrix_at_rest()),
            self.own_move(size),
        ) {
            *transform *= matrix;
        }
        transform.translate_within(child_offset.dx, child_offset.dy);
    }

    /// Returns the transform matrix for hit testing.
    ///
    /// If `Some(matrix)` — the forward, paint-direction matrix — the hit
    /// walk inverts it once: the inverse goes onto the `HitTestResult`
    /// stack for every entry this node and its subtree add, and maps the
    /// position, so this node's `hit_test` already receives its position
    /// in the transformed space and never inverts the matrix itself. A
    /// matrix whose map of the plane has no admitted inverse, or one whose plane the position's
    /// ray misses, refuses the subtree before `hit_test` runs (ADR-0113).
    /// `at` is the time the hit test asks about ([`HitQuery`](crate::pipeline::HitQuery)): a node
    /// whose matrix follows a track answers the matrix the track gives then (ADR-0439 §4), and
    /// any other ignores it.
    /// Default: `None` (no transform, the identity).
    fn hit_test_transform(
        &self,
        size: flui_foundation::geometry::Size,
        at: flui_layer::TrackTime,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        let _ = (size, at);
        None
    }

    /// The expanded hit area this node claims beyond its own bounds, in its
    /// local coordinates, or `None` for a node hit-tested by its bounds only.
    ///
    /// The pipeline resolves expanded areas after the visual walk, so they
    /// never outrank a visual hit (see `PipelineOwner::hit_test`). Only
    /// `RenderHitSlop` overrides it; the area must contain the box itself.
    /// `kind` is the pointer asking, whose minimum target the area may follow.
    fn hit_slop_area(
        &self,
        size: flui_foundation::geometry::Size,
        kind: flui_interaction::events::PointerKind,
    ) -> Option<flui_foundation::geometry::Rect> {
        let _ = (size, kind);
        None
    }

    /// Whether this node is hit only inside its own laid-out size.
    ///
    /// The hit-test walk holds a node that answers `true` to it: a position
    /// outside the node's size misses before its transform, its expanded area
    /// or its `hit_test` is asked, so nothing below it is hit there either. A
    /// parent whose children all answer `true` finds the child under a
    /// position from their laid-out rects
    /// ([`hit_test_raw_with_child_rects`](Self::hit_test_raw_with_child_rects),
    /// ADR-0440). A debug build asserts that such a node has no
    /// [`hit_test_transform`](Self::hit_test_transform) and no
    /// [`hit_slop_area`](Self::hit_slop_area). Typed render objects answer
    /// through `RenderBox::HIT_TEST_STAYS_IN_SIZE`, so the answer is a property
    /// of the type. The pipeline caches this answer in
    /// `RenderFlags::HIT_TEST_STAYS_IN_SIZE` when the node is constructed, so
    /// an implementor's answer must remain constant for its lifetime. Default:
    /// `false`.
    fn hit_test_stays_in_size(&self) -> bool {
        false
    }

    /// Whether a hit on this node keeps the position from every expanded hit
    /// area, whatever lies above it — a pointer barrier such as an absorbing
    /// `RenderAbsorbPointer`. Default `false`.
    fn blocks_hit_slop(&self) -> bool {
        false
    }

    /// Whether this node joins the hit path whenever a descendant joined it, also when the
    /// descendant let the hit through (a translucent target) and the node's own `hit_test`
    /// therefore reported no blocking hit. A node whose [`targets`](Self::targets) hold metadata
    /// that marks its whole subtree (a first-click box) needs it: its entry must ride every path
    /// that runs through it. Default `false`.
    fn joins_hits_below(&self) -> bool {
        false
    }

    /// What this node's entry of a hit path carries: the identities of the handlers its owner
    /// registered, the cursor, and a value for a searcher of the path. Asked once for each hit
    /// that lands on the node, and [`Targets::NONE`] for a node that only stands in the path.
    ///
    /// The identities are data: the pipeline puts them on the entry, and dispatch finds the
    /// handler through the owner-local interaction lane (ADR-0027). Each field of [`Targets`]
    /// says how its events are delivered.
    fn targets(&self) -> Targets {
        Targets::NONE
    }

    /// Whether this render object adds input regions
    /// ([`InputRegionSink::add`](crate::input_regions::InputRegionSink::add)) in
    /// [`Self::describe_input_regions`].
    ///
    /// Read once, when the node enters the tree: the collection walks only the paths to
    /// the nodes that answer `true` and their subtrees, because a node that only claims or
    /// passes presses contributes nothing outside a move area such a node reported. A
    /// region added by a node that answers `false` is never collected. Typed render
    /// objects answer through `RenderBox::REPORTS_INPUT_REGIONS`,
    /// `RenderSliver::REPORTS_INPUT_REGIONS` or the `adds_regions` hook of a
    /// [`Render`](crate::layout::Render), so the answer is a property of the type.
    /// Default: `false`.
    fn reports_input_regions(&self) -> bool {
        false
    }

    /// Writes the input regions this node claims, in its own local coordinates at its
    /// laid-out `size`, into `regions`.
    ///
    /// Called on every composited frame by
    /// [`PipelineOwner::input_regions`](crate::pipeline::PipelineOwner::input_regions),
    /// which maps each region into the window through the paint transforms and clips
    /// above this node (see [`crate::input_regions`]). Pure in `(self, size)`, like
    /// [`Self::paint_effects`]: a configuration change that alters the regions marks paint,
    /// so a frame is composited and the new set is collected. Default: no regions.
    fn describe_input_regions(
        &self,
        size: flui_foundation::geometry::Size,
        regions: &mut crate::input_regions::InputRegionSink,
    ) {
        let _ = (size, regions);
    }

    // ========================================================================
    // Semantics / Hot Reload
    // ========================================================================

    /// Describes semantic properties for accessibility.
    ///
    /// Called when building the semantics tree. Override to provide
    /// labels, actions, or other semantic information. Default: no-op.
    fn describe_semantics_configuration(&self, _config: &mut SemanticsConfiguration) {}

    /// Describes independently keyed accessible regions in committed local
    /// geometry, before this object's actual children, among them and after them. Normal ancestor
    /// clipping, action blocking and merge/exclude policies apply to each region.
    fn semantics_regions(
        &self,
        _size: flui_foundation::geometry::Size,
    ) -> flui_semantics::SemanticsRegions {
        flui_semantics::SemanticsRegions::default()
    }

    /// Whether the semantics assembly walk should skip this render
    /// object's entire child subtree.
    ///
    /// Consulted by `flui-rendering`'s `run_semantics` assembly walk
    /// (flui-semantics ARCHITECTURE.md, semantics assembly) before it recurses into children — the least-privilege
    /// counterpart of a visit-children override that
    /// `RenderExcludeSemantics` uses to visit no children while excluding.
    /// This node's own config is still built and merged/boundary-decided
    /// normally; only its descendants are dropped from the walk.
    ///
    /// Default: `false` (children are always visited). Override on
    /// [`RenderBox`](crate::traits::RenderBox) or
    /// [`RenderSliver`](crate::traits::RenderSliver) — the blanket impls
    /// forward the call here.
    fn excludes_semantics_subtree(&self) -> bool {
        false
    }

    /// Where this node is read among the children of its parent: a lower rank first, equal ranks
    /// as they are declared.
    ///
    /// For a child whose place in the child list is its place in the paint order. The semantics
    /// walk publishes siblings in this order and Tab visits them in it (ADR-0575). Nothing
    /// outside the parent is affected. A change needs a semantics mark. Default: `0`.
    fn reading_rank(&self) -> i32 {
        0
    }

    /// Whether the child in `child_slot` reaches the semantics tree at all.
    ///
    /// The per-CHILD counterpart of [`Self::excludes_semantics_subtree`], which
    /// answers "none of my descendants". An object that keeps children it does
    /// not present — `RenderTheater`'s entries below the topmost opaque one —
    /// needs this one: those are real children it deliberately does not show.
    ///
    /// `size` is the committed box size or sliver's absolute paint size.
    /// Size-dependent presentation can be replayed without duplicating geometry.
    /// Default: `true`.
    fn visits_child_for_semantics(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> bool {
        true
    }

    /// How this node's content stands to the box of `size` it was laid out in: whether its
    /// children are meant to stand inside it, and whether a text of its own is shown whole.
    ///
    /// The screen audit reads it over the last frame's layout
    /// ([`PipelineOwner::audit_content_fit`](crate::pipeline::PipelineOwner::audit_content_fit));
    /// layout and paint never do. Pure in `(self, size)`. A sliver has no size to hold its
    /// content in and does not answer. Default: [`ContentFit::Unjudged`].
    ///
    /// [`ContentFit::Unjudged`]: crate::traits::ContentFit::Unjudged
    fn content_fit(&self, _size: flui_foundation::geometry::Size) -> crate::traits::ContentFit {
        crate::traits::ContentFit::Unjudged
    }

    /// The rect, in THIS node's coordinates, outside which a child's painted
    /// output is not visible — `None` (the default) when this node clips
    /// nothing.
    ///
    /// The semantics walk intersects these down the tree. A node whose own
    /// rect falls entirely outside the accumulated paint clip is still
    /// published, but flagged hidden: it exists for a screen reader to scroll
    /// to, and must not be announced as if it were on screen. "Approximate"
    /// is the contract — a conservative superset is
    /// allowed, so a rounded or path clip may report its bounding box.
    ///
    /// Default: `None`. Override on [`RenderBox`](crate::traits::RenderBox)
    /// or [`RenderSliver`](crate::traits::RenderSliver) — the blanket impls
    /// forward the call here.
    fn describe_approximate_paint_clip(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        None
    }

    /// The accessibility clip in THIS node's coordinates, or `None` when
    /// this node imposes no limit.
    ///
    /// Wider than [`describe_approximate_paint_clip`](Self::describe_approximate_paint_clip)
    /// wherever a node keeps off-screen content reachable. A viewport reports
    /// [`SemanticsClip::ScrollCache`]: materialized descendants with a reveal
    /// ancestor remain addressable beyond that cache. Explicit
    /// [`SemanticsClip::Bounds`] still excludes descendants outside its bounds.
    ///
    /// An inner cache replaces the inherited cache without reopening explicit
    /// authored bounds. An inner `Bounds` replaces the inherited bounds.
    ///
    /// Default: `None`.
    fn describe_semantics_clip(
        &self,
        _child_slot: usize,
        _size: flui_foundation::geometry::Size,
    ) -> Option<SemanticsClip> {
        None
    }

    /// What stays painted over the leading edge once the child in `child_slot`, which holds
    /// `parent_data` (none where nothing set it), is scrolled to it: a pinned header before it, or
    /// the sticky row of its
    /// section. Read by
    /// [`PipelineOwner::pinned_before`](crate::pipeline::PipelineOwner::pinned_before),
    /// which adds up what each container above a target answers.
    ///
    /// Default: [`PinnedBefore::Nothing`].
    fn pinned_before_child(
        &self,
        _child_slot: usize,
        _parent_data: Option<&dyn crate::parent_data::ParentData>,
    ) -> PinnedBefore {
        PinnedBefore::Nothing
    }

    /// Writes what this render object's last layout computed and keeps beyond its geometry: a
    /// count of children laid out, a pending scroll correction, whether its content overflows.
    /// The render tree reports these as facts of the node, beside its constraints and size, so
    /// a snapshot reads them and a record of the frame's layout prints them.
    ///
    /// What [`Inspect::inspect`] writes is the object's configuration, which a layout never
    /// changes: a value a layout writes belongs here. The render-object harness holds every
    /// type of `flui-objects` to that by laying it out under two constraints.
    ///
    /// Default: nothing.
    fn inspect_layout(
        &self,
        _size: flui_foundation::geometry::Size,
        _out: &mut flui_foundation::inspect::Fields<'_>,
    ) {
    }

    /// Marks this render object for reprocessing after hot reload.
    ///
    /// Default: no-op. The tree-wide reload work is
    /// [`PipelineOwner::reassemble`](crate::pipeline::PipelineOwner::reassemble);
    /// see the *Hot-reload note* in the trait doc.
    fn reassemble(&mut self) {}

    // ========================================================================
    // Tree Lifecycle (ADR-0013)
    // ========================================================================

    /// Hands this render object a generational, least-privilege self-dirty
    /// handle when it enters the tree.
    ///
    /// Called exactly once, immediately after the pipeline assigns this
    /// node's [`RenderId`](flui_foundation::RenderId) and wires its tree
    /// links — see
    /// [`PipelineOwner::insert`](crate::pipeline::PipelineOwner::insert)
    /// and its sibling insertion methods. A render object that must mark
    /// **itself** dirty out-of-band subscribes to its source here and
    /// self-marks on notify via
    /// [`LocalRenderInvalidationHandle::mark_needs_layout`](crate::pipeline::LocalRenderInvalidationHandle::mark_needs_layout)
    /// or
    /// [`LocalRenderInvalidationHandle::mark_needs_paint`](crate::pipeline::LocalRenderInvalidationHandle::mark_needs_paint).
    ///
    /// Default: no-op — override on `RenderBox` or `RenderSliver`,
    /// mirroring `reassemble`. See the *Tree-lifecycle note* in the trait
    /// doc.
    fn attach(&mut self, handle: crate::pipeline::LocalRenderInvalidationHandle) {
        let _ = handle;
    }

    /// Whether a hit inside this node at the time `at` is its own and reaches none of its children:
    /// what the window shows there then is not where the children were laid out. A viewport whose
    /// content went on by itself while the application was busy answers so (ADR-0639 §7). Asked of a
    /// box, for a time other than [`TrackTime::REST`](flui_layer::TrackTime::REST). Default: `false`.
    fn keeps_hits_at(&self, at: flui_layer::TrackTime) -> bool {
        let _ = at;
        false
    }

    /// The raster side drew the scene this node's paint effects stated a track in at `at`, by when
    /// one of them settled (ADR-0439 §6): a node that keeps a track past its settle time
    /// drops it here, so its layer is a plain one again and the raster side stops evaluating
    /// it, and answers the marks that takes. Called by
    /// [`PipelineOwner::settle_tracks`](crate::pipeline::PipelineOwner::settle_tracks) for each
    /// node whose layer in the retained scene carries a track settled at `at`, and only for
    /// those. Default: nothing to drop, [`RenderUpdateImpact::NONE`](crate::RenderUpdateImpact::NONE).
    fn track_settled(&mut self, at: flui_layer::TrackTime) -> crate::RenderUpdateImpact {
        let _ = at;
        crate::RenderUpdateImpact::NONE
    }

    /// Reads the animations this node listens to again, after one of them asked for it since the
    /// last read, and answers the marks a changed value takes. Called by the drain that serves the
    /// marks, so an animation that ticks more than once before a frame is read once. A read that
    /// panics is held in `sampling`, and the marks of the others are answered still. A change whose
    /// marks `sampling` [postpones](crate::layout::Sampling::postpones) is not taken over: the node is
    /// asked again before the next layout.
    ///
    /// Default: nothing to read. A [`Mounted`](crate::layout::Mounted) reads the
    /// [`Tracked`](crate::layout::Tracked) fields of its configuration.
    fn sample_animations(
        &mut self,
        sampling: &mut crate::layout::Sampling,
    ) -> crate::RenderUpdateImpact {
        let _ = sampling;
        crate::RenderUpdateImpact::NONE
    }

    /// Lends out what the last layout of this node left for the end of the frame's layout, if
    /// anything: a [`Mounted`](crate::layout::Mounted) whose configuration remembers.
    #[doc(hidden)]
    fn take_draft(&mut self) -> Option<crate::layout::DueDraft> {
        None
    }

    /// Takes back the draft [`take_draft`](Self::take_draft) lent out, once its proposal is decided.
    #[doc(hidden)]
    fn settle_draft(
        &mut self,
        draft: crate::layout::DueDraft,
        verdict: crate::layout::Verdict,
    ) -> Option<crate::layout::Settled> {
        let _ = (draft, verdict);
        None
    }

    /// Tears down whatever [`Self::attach`] subscribed to, before this
    /// render object leaves the tree.
    ///
    /// Called for every id in a removed subtree by
    /// [`PipelineOwner::remove_render_object`](crate::pipeline::PipelineOwner::remove_render_object),
    /// before the subtree's dirty-queue entries are evicted. Not a
    /// correctness prerequisite — the handle captured in `attach` is
    /// generational and already degrades to a silent no-op once this node
    /// is removed — but it is the point to drop a still-live
    /// `add_listener` subscription so a running notifier doesn't keep it
    /// alive for nothing.
    ///
    /// It is also the last call that comes on time: the render object itself is destroyed after
    /// the frame (ADR-0541), so what must be released when the node leaves is released here and
    /// not in a `Drop`.
    ///
    /// Default: no-op.
    fn detach(&mut self) {}

    // ========================================================================
    // Diagnostics
    // ========================================================================

    /// [`TypeId`] of the [`ParentData`](crate::ParentData) this render object expects on each
    /// child.
    ///
    /// Used by the element-tree parent-data attach seam to reject
    /// `ParentDataView` misuse (e.g. `Expanded` under a `Stack`) before
    /// layout builds a typed `BoxLayoutContext`. The `RenderBox` /
    /// `RenderSliver` blankets override this to
    /// `TypeId::of::<Self::ParentData>()`; direct `RenderObject`
    /// implementors keep the box-protocol default.
    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<crate::parent_data::BoxParentData>()
    }

    // ========================================================================
    // Pipeline Integration
    // ========================================================================
    //
    // The trait has no `set_was_repaint_boundary` and no `insert_into_pipeline`.
    // Whether a node was a repaint boundary is framework bookkeeping: it lives
    // on `RenderState<P>::flags` as `WAS_REPAINT_BOUNDARY` (see
    // `crates/flui-rendering/src/storage/flags.rs`) and the paint phase writes
    // it without borrowing the trait object. A render object is inserted with
    // `owner.insert(Box::new(render_object))`, see
    // [`crate::pipeline::PipelineOwner::insert`]; it reaches the tree through
    // the `From<Box<dyn RenderObject<P>>> for RenderNode` impl in
    // `storage/node.rs`.
}

impl<P: Protocol> dyn RenderObject<P> {
    /// Returns `true` if the concrete type behind this trait object is `T`.
    #[must_use]
    pub fn is<T: RenderObject<P>>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }

    /// Returns the concrete `T` behind this trait object, or `None` for another type.
    #[must_use]
    pub fn downcast_ref<T: RenderObject<P>>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }

    /// Mutable counterpart to `downcast_ref`.
    #[must_use]
    pub fn downcast_mut<T: RenderObject<P>>(&mut self) -> Option<&mut T> {
        (self as &mut dyn Any).downcast_mut::<T>()
    }
}
