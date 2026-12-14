//! Box protocol for 2D cartesian layout: [`BoxProtocol`] (`BoxConstraints` in,
//! `Size` out, hit-tested at an `Offset`), its typed layout and hit-test
//! contexts, and the erased layout context the pipeline drives them through.

use flui_foundation::Arity;
use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};

use crate::{
    constraints::{BoxConstraints, Constraints, SliverConstraints, SliverGeometry},
    parent_data::{BoxParentData, ParentData},
    pipeline::{TextContextMut, TextSource, lend_text},
    protocol::{
        context_api::{HitTestContextApi, LayoutContextApi},
        protocol::{Protocol, sealed},
        sliver_protocol::{BoxChildLayoutCallback, SliverChildLayoutCallback},
    },
};

// ============================================================================
// CHILD STATE
// ============================================================================
//
// Per-child layout-time bookkeeping owned by `RawBoxLayoutContext`. Earlier
// companions — a closure-based iterator (`ChildrenAccess`) and a
// `ChildHandle` wrapper — fought the borrow checker for users that
// never appeared, so they were deleted outright.
// `ChildState<P>` itself stays because it IS the data shape
// `BoxLayoutContextApi::layout_child` / `position_child` /
// `child_geometry` / `child_parent_data` need.

/// Per-child layout-time state held by [`RawBoxLayoutContext`].
///
/// Created by the pipeline before invoking a parent's `perform_layout`,
/// mutated through `BoxLayoutContextApi::layout_child` /
/// `position_child`, and read during the subsequent paint phase.
#[derive(Debug)]
pub struct ChildState<P: ParentData + Default> {
    /// Render ID of this child.
    pub id: RenderId,
    /// Computed size after layout.
    pub size: Size,
    /// Position offset set by parent.
    pub offset: Offset,
    /// Whether the parent laid this child out during this pass.
    ///
    /// Set by `layout_child` and `position_child`, and committed after the
    /// parent's geometry validates as the child's placed generation — which
    /// paint, hit-test and semantics each compare against the parent's own
    /// (see `RenderState::placed_generation`).
    ///
    /// Keyed on `layout_child`, not `position_child` alone: a dozen
    /// single-child proxies (`Opacity`, `RepaintBoundary`, `Transform`, …) lay
    /// their child out and never position it, because the offset is implicitly
    /// zero. Gating on positioning would drop every one of them from paint.
    pub laid_out_this_pass: bool,
    /// Parent data for this child.
    pub parent_data: P,
}

impl<P: ParentData + Default> ChildState<P> {
    /// Creates a new child state with default values.
    #[must_use]
    pub fn new(id: RenderId) -> Self {
        Self {
            id,
            size: Size::ZERO,
            offset: Offset::ZERO,
            laid_out_this_pass: false,
            parent_data: P::default(),
        }
    }
}

// ============================================================================
// BOX PROTOCOL
// ============================================================================

/// Box protocol using 2D constraints and sizes.
///
/// This is the most common protocol for 2D layout with width/height
/// constraints. Used by most widgets: containers, buttons, text, images, etc.
#[derive(Debug, Clone, Copy, Default)]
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
}

impl Protocol for BoxProtocol {
    type Constraints = BoxConstraints;
    type Geometry = Size;
    type CacheKey = BoxConstraintsCacheKey;
    type LayoutContext<'ctx, A: Arity, PD: ParentData + Default>
        = RawBoxLayoutContext<'ctx, A, PD>
    where
        Self: 'ctx;

    type Position = Offset;
    type HitResult = BoxHitTestResult;
    type HitEntry = BoxHitTestEntry;
    type HitTestContext<'ctx, A: Arity, PD: ParentData>
        = RawBoxHitTestContext<'ctx, A, PD>
    where
        Self: 'ctx;

    type DefaultParentData = BoxParentData;

    // Protocol-layout-erasure — sanctioned erased layout-context boundary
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

    fn cache_key(constraints: &BoxConstraints) -> Option<BoxConstraintsCacheKey> {
        BoxConstraintsCacheKey::from_constraints(constraints)
    }

    fn normalize_constraints(constraints: BoxConstraints) -> BoxConstraints {
        constraints.round_for_cache()
    }

    /// Overrides the default no-op with the actual
    /// `compute_relayout_boundary` call.
    ///
    /// `parent_uses_size = true` (the conservative default): with the formula
    /// `is_boundary = !parent_uses_size || sized_by_parent || constraints.is_tight() || !has_parent`,
    /// passing `parent_uses_size = false` would make `!false = true` ⇒ EVERY
    /// non-root node defaults to a relayout boundary, immediately blocking
    /// [`PipelineOwner::mark_needs_layout`](crate::pipeline::PipelineOwner::mark_needs_layout)
    /// propagation at the leaf and breaking parents-depend-on-child-size
    /// flows. The conservative `true` default makes boundary-ness depend on
    /// the remaining three signals: tight constraints (always a boundary —
    /// the parent is forcing a single valid size), root (no parent),
    /// or `sized_by_parent` (constraints alone determine size). Non-tight
    /// non-root non-sized-by-parent nodes correctly default to non-boundary,
    /// preserving propagation.
    ///
    /// `sized_by_parent = false`: deriving both parameters exactly requires
    /// per-render-object trait methods that report their layout dependency
    /// shape; deferred to Core.2 alongside the intrinsic-dimension protocol.
    fn bootstrap_relayout_boundary(
        state: &crate::storage::RenderState<Self>,
        sized_by_parent: bool,
        has_parent: bool,
    ) {
        state.compute_relayout_boundary(true, sized_by_parent, has_parent);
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

    /// Wraps the given `BoxConstraints` in a typed
    /// `RawBoxLayoutContext::<Leaf, BoxParentData>::new(constraints, text)` (no
    /// children, no callback) and hands an erased `&mut dyn
    /// ErasedBoxLayoutContext` view to `f`.
    ///
    /// `Leaf` arity is used for the typed wrapper because this entry
    /// point does not expose children — calls to `layout_child` /
    /// `position_child` through the erased view will hit the
    /// `ErasedBoxLayoutContext` blanket on `RawBoxLayoutContext`, which forwards to
    /// `LayoutContextApi` whose `Leaf`-arity body returns `Size::ZERO` /
    /// no-op (the existing semantics for a no-children context).
    ///
    /// The pipeline's `layout_dirty_root` constructs its own typed
    /// context with children via disjoint borrows and bypasses this
    /// helper.
    fn with_leaf_erased_ctx<R>(
        constraints: BoxConstraints,
        text: TextSource<'_>,
        f: impl FnOnce(&mut Self::ErasedLayoutContext<'_>) -> R,
    ) -> R {
        let mut typed =
            RawBoxLayoutContext::<flui_foundation::Leaf, BoxParentData>::new(constraints, text);
        // Protocol-layout-erasure — sanctioned erased layout-context boundary
        let erased: &mut dyn ErasedBoxLayoutContext = &mut typed;
        f(erased)
    }

    fn layout_invalidated_dry_cache(ctx: &Self::ErasedLayoutContext<'_>) -> bool {
        ctx.dry_cache_invalidated()
    }

    fn layout_was_provisional(ctx: &Self::ErasedLayoutContext<'_>) -> bool {
        ctx.provisional_layout()
    }
}

/// Cache key for BoxConstraints.
///
/// Keys on the exact bit pattern of each bound, so `0.0` and `-0.0` give
/// different keys: at worst a recomputation, never an alias to a wrong
/// cached value. Equality and hashing are both over the bits, so they agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
// The `_bits` postfix is load-bearing: each field is the `f64::to_bits` image
// of the same-named `BoxConstraints` field, and dropping it would suggest the
// fields hold pixel values.
#[expect(
    clippy::struct_field_names,
    reason = "every field keeps the `_bits` postfix of the bound it hashes"
)]
pub struct BoxConstraintsCacheKey {
    min_width_bits: u64,
    max_width_bits: u64,
    min_height_bits: u64,
    max_height_bits: u64,
}

impl BoxConstraintsCacheKey {
    /// Creates a cache key from constraints.
    ///
    /// Returns `None` if any value is NaN.
    #[must_use]
    pub fn from_constraints(c: &BoxConstraints) -> Option<Self> {
        // NaN check using is_nan()
        if c.min_width.is_nan()
            || c.max_width.is_nan()
            || c.min_height.is_nan()
            || c.max_height.is_nan()
        {
            return None;
        }

        Some(Self {
            min_width_bits: c.min_width.to_bits(),
            max_width_bits: c.max_width.to_bits(),
            min_height_bits: c.min_height.to_bits(),
            max_height_bits: c.max_height.to_bits(),
        })
    }
}

/// Callback for reading a laid-out child's actual baseline distance.
///
/// Called after `layout_child` when a parent needs the post-layout baseline
/// position (e.g. `RenderBaseline`, flex baseline cross-axis alignment).
pub type ActualBaselineChildCallback<'a> = &'a dyn Fn(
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
/// error in child layout, or no callback wired on the Direct-storage path).
pub type BoxChildIntrinsicCallback<'a> = &'a dyn Fn(
    flui_foundation::RenderId,
    crate::storage::IntrinsicDimension,
    f64,
) -> crate::error::RenderResult<f64>;

/// The children reference allows `position_child` to store offsets that
/// will be used during painting.
///
/// # Storage variants
///
/// The context carries two storage modes:
///
/// 1. `Direct` (default constructors `new`, `with_children`,
///    `with_layout_callback`): pipeline owns the children `Vec`, child
///    IDs, and synchronous layout callback. This is the production path
///    used by `RenderEntry::layout_leaf_only` (leaf shape) and
///    `layout_dirty_root` (parent+children disjoint-borrow shape).
/// 2. `Proxy` (constructor `from_erased`): wraps `&mut dyn
///    ErasedBoxLayoutContext` so the `RenderObject<BoxProtocol>` blanket
///    impl can reconstruct a typed
///    `RawBoxLayoutContext<T::Arity, T::ParentData>` to hand to
///    `RenderBox::perform_layout`. Child operations delegate through
///    the erased trait; typed parent-data access downcasts via
///    [`ParentData`].
pub struct RawBoxLayoutContext<'ctx, A: Arity, P: ParentData + Default> {
    storage: BoxLayoutContextStorage<'ctx, P>,
    _phantom: std::marker::PhantomData<A>,
}

impl<A: Arity, P: ParentData + Default> std::fmt::Debug for RawBoxLayoutContext<'_, A, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Storage holds live driver callbacks / an erased pipeline context;
        // report the storage mode and the (Copy) constraints only.
        let (mode, constraints) = match &self.storage {
            BoxLayoutContextStorage::Direct { constraints, .. } => ("Direct", constraints),
            BoxLayoutContextStorage::Proxy { constraints, .. } => ("Proxy", constraints),
        };
        f.debug_struct("RawBoxLayoutContext")
            .field("storage", &mode)
            .field("constraints", constraints)
            .finish_non_exhaustive()
    }
}

/// Internal storage variants. See [`RawBoxLayoutContext`] doc.
enum BoxLayoutContextStorage<'ctx, P: ParentData + Default> {
    /// Production / pipeline path: owns child state and an optional
    /// synchronous layout callback.
    Direct {
        constraints: BoxConstraints,
        /// Reference to children states for position_child to update
        /// offsets.
        children: Option<&'ctx mut Vec<ChildState<P>>>,
        /// Child render IDs for tree lookup during layout_child.
        child_ids: Option<&'ctx [flui_foundation::RenderId]>,
        /// Callback to perform synchronous child layout through
        /// RenderTree.
        layout_child_callback: Option<BoxChildLayoutCallback<'ctx>>,
        /// The pipeline's text context, lent to the render object this
        /// context lays out. A Proxy lends the one its erased context carries.
        text: TextSource<'ctx>,
        /// Set when the node's layout writes state that `compute_dry_layout`
        /// or `compute_dry_baseline` reads.
        dry_cache_invalidated: bool,
        /// Set when the node's layout is provisional (a builder whose child
        /// build is pending in this frame's fixpoint).
        provisional_layout: bool,
    },
    /// Bridge path used by the `RenderObject<BoxProtocol>` blanket impl
    /// to reconstruct a typed view of an erased context.
    Proxy {
        /// Cached at construction from `erased.constraints()`. `BoxConstraints`
        /// is `Copy`, so the cache is byte-cheap; caching avoids the
        /// `LayoutContextApi::constraints(&self) -> &BoxConstraints`
        /// reference-lifetime mismatch with the erased
        /// `fn constraints(&self) -> BoxConstraints` (owned).
        constraints: BoxConstraints,
        /// The underlying erased context (typically a pipeline-side
        /// `RawBoxLayoutContext` in Direct mode).
        // Protocol-layout-erasure — sanctioned erased layout-context boundary
        erased: &'ctx mut dyn ErasedBoxLayoutContext,
    },
}

impl<'ctx, A: Arity, P: ParentData + Default> RawBoxLayoutContext<'ctx, A, P> {
    /// Creates a new box layout context with given constraints (no children
    /// access), measuring text through `text`. Direct storage.
    ///
    /// Drivers supply a [`TextSource`] when constructing a context. Render
    /// hooks receive the complete context rather than an extractable source.
    #[must_use]
    pub fn new(constraints: BoxConstraints, text: TextSource<'ctx>) -> Self {
        Self {
            storage: BoxLayoutContextStorage::Direct {
                constraints,
                children: None,
                child_ids: None,
                layout_child_callback: None,
                text,
                dry_cache_invalidated: false,
                provisional_layout: false,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a new box layout context with children access, measuring text
    /// through `text`. Direct storage.
    ///
    /// The driver supplies the text source and child state together.
    pub fn with_children(
        constraints: BoxConstraints,
        children: &'ctx mut Vec<ChildState<P>>,
        text: TextSource<'ctx>,
    ) -> Self {
        Self {
            storage: BoxLayoutContextStorage::Direct {
                constraints,
                children: Some(children),
                child_ids: None,
                layout_child_callback: None,
                text,
                dry_cache_invalidated: false,
                provisional_layout: false,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a new box layout context with full access for synchronous child
    /// layout. Direct storage.
    ///
    /// This constructor enables synchronous child layout: a parent's
    /// `layout_child()` lays the child out immediately through the
    /// RenderTree.
    ///
    /// The driver supplies the text source and child callback together.
    pub fn with_layout_callback(
        constraints: BoxConstraints,
        children: &'ctx mut Vec<ChildState<P>>,
        child_ids: &'ctx [flui_foundation::RenderId],
        layout_child_callback: BoxChildLayoutCallback<'ctx>,
        text: TextSource<'ctx>,
    ) -> Self {
        Self {
            storage: BoxLayoutContextStorage::Direct {
                constraints,
                children: Some(children),
                child_ids: Some(child_ids),
                layout_child_callback: Some(layout_child_callback),
                text,
                dry_cache_invalidated: false,
                provisional_layout: false,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// Constructs a Proxy-mode `RawBoxLayoutContext`
    /// that delegates child operations to the given erased context. Used by
    /// the `RenderObject<BoxProtocol>` blanket impl in
    /// [`crate::traits::RenderBox`] to hand a typed
    /// `&mut RawBoxLayoutContext<T::Arity, T::ParentData>` to
    /// `RenderBox::perform_layout`, given only `&mut dyn ErasedBoxLayoutContext`
    /// at the trait boundary.
    ///
    /// Constraints are eagerly cached from `erased.constraints()` (cheap —
    /// `BoxConstraints` is `Copy`) so
    /// [`LayoutContextApi::constraints`] can return `&BoxConstraints`
    /// against a stable storage slot rather than an ephemeral owned
    /// value produced per call.
    ///
    /// **Visibility** — `pub(crate)`. The only sanctioned consumer is
    /// the `RenderObject<BoxProtocol>` blanket impl in
    /// [`crate::traits::RenderBox`] (in-crate). User render-object
    /// authors implement `RenderBox::perform_layout` directly and never
    /// see the erased context; restricting the ctor prevents downstream
    /// code from constructing Proxy contexts (a sharp tool that requires
    /// the parent_data-downcast invariants and Direct↔Proxy semantic
    /// awareness documented on [`ErasedBoxLayoutContext`]).
    // Protocol-layout-erasure — sanctioned erased layout-context boundary
    pub(crate) fn from_erased(erased: &'ctx mut dyn ErasedBoxLayoutContext) -> Self {
        let constraints = erased.constraints();
        // Review fix #2: assert at construction time that the typed
        // wrapper P matches the underlying Direct ctx's P. The Proxy
        // bridge later downcasts via `child_parent_data_dyn().and_then(
        // |d| d.downcast_ref::<P>())` — a mismatch silently returns
        // None and causes the user's perform_layout to see no flex
        // (for example), producing wrong-but-quiet layout. This
        // debug_assert catches the construction-site bug instead. None
        // = no static evidence available (Proxy chain / no-children
        // Direct) → assert is a no-op, the downcast still guards at
        // runtime.
        debug_assert!(
            match erased.parent_data_type_id() {
                Some(id) => id == std::any::TypeId::of::<P>(),
                None => true,
            },
            "RawBoxLayoutContext::from_erased: ParentData type mismatch — \
             underlying erased ctx reports TypeId={:?}, typed wrapper \
             requested {:?} ({})",
            erased.parent_data_type_id(),
            std::any::TypeId::of::<P>(),
            std::any::type_name::<P>(),
        );
        Self {
            storage: BoxLayoutContextStorage::Proxy {
                constraints,
                erased,
            },
            _phantom: std::marker::PhantomData,
        }
    }

    /// The text context to measure with: the UI runtime's, lent through the
    /// pipeline, for as long as the returned [`TextContextMut`] lives.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::RenderError::TextContextBusy`] when another
    /// independently owned context already holds the shared text resource.
    pub fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        ErasedBoxLayoutContext::text(self)
    }

    /// Distance from the top of child `index` to its first baseline of
    /// `baseline` kind, after the child has been laid out in this walk.
    pub fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => Ok(None),
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.child_distance_to_actual_baseline(index, baseline)
            }
        }
    }
}

impl<'ctx, A: Arity, P: ParentData + Default> LayoutContextApi<'ctx, BoxProtocol, A, P>
    for RawBoxLayoutContext<'ctx, A, P>
{
    fn constraints(&self) -> &BoxConstraints {
        match &self.storage {
            BoxLayoutContextStorage::Direct { constraints, .. }
            | BoxLayoutContextStorage::Proxy { constraints, .. } => constraints,
        }
    }

    fn child_count(&self) -> usize {
        match &self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => {
                children.as_ref().map_or(0, |c| c.len())
            }
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.child_count(),
        }
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct {
                children,
                child_ids,
                layout_child_callback,
                ..
            } => {
                // Try to use the layout callback for synchronous child layout
                if let (Some(child_ids), Some(callback)) =
                    (*child_ids, layout_child_callback.as_ref())
                    && let Some(&child_id) = child_ids.get(index)
                {
                    // Perform synchronous layout through RenderTree
                    let size = callback(child_id, constraints)?;

                    // Update cached size in children state
                    if let Some(children) = children.as_mut()
                        && let Some(child) = children.get_mut(index)
                    {
                        child.laid_out_this_pass = true;
                        child.size = size;
                    }

                    return Ok(size);
                }

                // Fallback: return cached size if available
                if let Some(children) = children.as_ref()
                    && let Some(child) = children.get(index)
                {
                    return Ok(child.size);
                }
                Ok(Size::ZERO)
            }
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.layout_child(index, constraints)
            }
        }
    }

    fn position_child(&mut self, index: usize, offset: Offset) {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => {
                if let Some(children) = children.as_mut()
                    && let Some(child) = children.get_mut(index)
                {
                    child.laid_out_this_pass = true;
                    child.offset = offset;
                }
            }
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.position_child(index, offset);
            }
        }
    }

    fn child_geometry(&self, index: usize) -> Option<&Size> {
        match &self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.size),
            // The erased context keeps the size its `layout_child` returned.
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.child_size(index),
        }
    }

    fn child_parent_data(&self, index: usize) -> Option<&P> {
        match &self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.parent_data),
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                // P: ParentData : DowncastSync : 'static, so downcast is sound.
                erased
                    .child_parent_data_dyn(index)
                    .and_then(|d| d.downcast_ref::<P>())
            }
        }
    }

    fn child_parent_data_mut(&mut self, index: usize) -> Option<&mut P> {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => children
                .as_mut()
                .and_then(|c| c.get_mut(index))
                .map(|child| &mut child.parent_data),
            BoxLayoutContextStorage::Proxy { erased, .. } => erased
                // Lazily create the slot with THIS parent's type — the
                // erased driver storage holds Option<Box<dyn ParentData>>
                // and cannot name P (one-downcast rule).
                .child_parent_data_dyn_or_insert(index, &|| {
                    Box::new(P::default()) as Box<dyn ParentData>
                })
                .and_then(|d| d.downcast_mut::<P>()),
        }
    }
}

// ============================================================================
// BOX LAYOUT CTX ERASED
// ============================================================================

/// Protocol-typed but **arity- and parent-data-erased** view of a box layout
/// context, suitable for trait-object use at the
/// [`RenderObject<BoxProtocol>::perform_layout_raw`](crate::traits::RenderObject::perform_layout_raw)
/// boundary.
///
/// # Motivation
///
/// Before this trait existed, the blanket impl `impl<T: RenderBox> RenderObject<BoxProtocol> for T`
/// could not bridge to the user's typed `RenderBox::perform_layout(ctx:
/// &mut RawBoxLayoutContext<Self::Arity, Self::ParentData>)` because the trait
/// surface only carried protocol-typed constraints (no children, no
/// layout-callback). As a consequence, the blanket `perform_layout_raw`
/// shipped as a no-op returning the cached `*self.size()`, which
/// concretely showed `Size::ZERO` for fresh boxes.
///
/// `ErasedBoxLayoutContext` is the trait-object-friendly wrapper: the pipeline / [`RenderEntry::layout_leaf_only`](crate::storage::RenderEntry::layout_leaf_only)
/// constructs a typed [`RawBoxLayoutContext<'_, A, P>`], the trait blanket impl
/// below coerces it to `&mut dyn ErasedBoxLayoutContext`, and the
/// `RenderObject<BoxProtocol>` blanket impl in
/// [`crate::traits::RenderBox`] reconstructs a typed
/// `RawBoxLayoutContext<T::Arity, T::ParentData>` via a `Proxy` storage variant
/// that delegates all child / position / parent-data operations back
/// through this trait.
///
/// # Parent-data downcast
///
/// `child_parent_data_dyn` / `_mut` expose children's parent data through
/// `&dyn ParentData`. The blanket impl's `Proxy` view then `downcast_ref::<T::ParentData>()`s
/// to recover the typed payload required by user widget code
/// (`ctx.child_parent_data(i) -> Option<&FlexParentData>` and similar).
/// The downcast is total in practice because the typed RawBoxLayoutContext that
/// produced the erased view was constructed with `Vec<ChildState<P>>`
/// matching the same P; a mismatch indicates a bug at the construction
/// site (pipeline / blanket-impl logic error, not user code).
///
/// # Sliver counterpart
///
/// [`ErasedSliverLayoutContext`](super::sliver_protocol::ErasedSliverLayoutContext) is the
/// analogous trait for sliver layout. The sliver bridge is currently
/// stubbed — see [`crate::traits::RenderSliver`].
///
/// # Thread confinement
///
/// No `Send` or `Sync` supertrait: the render tree this context walks is
/// owned by exactly one `PipelineOwner` on exactly one thread.
pub trait ErasedBoxLayoutContext {
    /// Box constraints from parent. Cheap copy (`BoxConstraints` is `Copy`).
    fn constraints(&self) -> BoxConstraints;

    /// Lends the pipeline's shared text resource for this context's measurement.
    /// The loan borrows this mutable capability, preventing child queries
    /// through it until the loan ends. Independently held resource aliases
    /// return [`crate::error::RenderError::TextContextBusy`].
    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>>;

    /// The presentation's device pixel ratio, for a width or an inset this
    /// node resolves in layout (ADR-0425 §5). The read records the node, so
    /// [`PipelineOwner::set_device_pixel_ratio`](crate::pipeline::PipelineOwner::set_device_pixel_ratio)
    /// lays it out again when the ratio changes. A context the walk did not
    /// build answers [`DevicePixelRatio::ONE`](flui_foundation::geometry::DevicePixelRatio::ONE).
    fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio;

    /// Number of children visible to this context.
    fn child_count(&self) -> usize;

    /// Whether a descendant's layout was degraded during this node's pass —
    /// a failure turned into a stand-in, or a poisoned node served its
    /// stand-in — at any depth. Contexts that carry no probe (direct and
    /// test contexts) answer `false`.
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

    /// Performs synchronous layout on child at `index` with the given
    /// constraints; returns the child's computed `Size`.
    fn layout_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size>;

    /// The size child `index` was laid out at, or `None` for an index out of range.
    ///
    /// The pipeline's driver context also answers `None` for a child this pass has not laid out
    /// yet. A Direct-storage [`RawBoxLayoutContext`] answers the size its child state holds,
    /// which is the size it was built with until `layout_child` runs.
    fn child_size(&self, index: usize) -> Option<&Size>;

    /// Lays out a **sliver** child at `index` with the given
    /// [`SliverConstraints`]; returns the child's [`SliverGeometry`].
    ///
    /// The pipeline callback drives the sliver subtree walk, so both leaf
    /// and child-bearing slivers can be laid out through this method.
    ///
    /// When no sliver callback is wired (e.g. a Direct-storage context
    /// constructed without one), returns [`SliverGeometry::ZERO`] — same
    /// conservative fallback as `layout_child` returning `Size::ZERO` on
    /// the no-callback Direct path.
    fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry>;

    /// Returns the last known sliver constraints and geometry for child
    /// `index`, when this context is backed by pipeline storage.
    fn cached_sliver_child_layout(
        &self,
        _index: usize,
    ) -> Option<(SliverConstraints, SliverGeometry)> {
        None
    }

    /// Returns whether sliver child `index` is currently marked dirty.
    fn sliver_child_needs_layout(&self, _index: usize) -> bool {
        true
    }

    /// Whether the sliver child at `index` committed its geometry in a
    /// degraded pass. A parent that caches a child's geometry must not serve
    /// that cache as if the pass were healthy — the broken descendant is
    /// never walked on a cache hit, so nothing else would notice.
    ///
    /// Conservative default `false`: contexts the production walk did not
    /// build run no walk at all.
    fn sliver_child_geometry_degraded(&self, _index: usize) -> bool {
        false
    }

    /// Records the paint offset for child at `index`.
    fn position_child(&mut self, index: usize, offset: Offset);

    /// Distance from the top of child `index` to its first baseline of
    /// `baseline` kind, after the child has been laid out in this walk.
    ///
    /// Default: `None` when the walk does not wire a baseline callback.
    fn child_distance_to_actual_baseline(
        &self,
        _index: usize,
        _baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Reads child `index`'s parent data as `&dyn ParentData`. Returns
    /// `None` if `index` is out of bounds or the context wasn't
    /// constructed with children access.
    ///
    /// The blanket impl downcasts via `<dyn ParentData>::downcast_ref`
    /// to recover the typed payload required by user
    /// widget code.
    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData>;

    /// Mutable counterpart to [`Self::child_parent_data_dyn`].
    fn child_parent_data_dyn_mut(&mut self, index: usize) -> Option<&mut dyn ParentData>;

    /// Mutable access to child `index`'s parent data, CREATING the
    /// slot via `create` when it is empty.
    ///
    /// The erased driver storage cannot name a parent-data type; the
    /// typed bridge can (`T::ParentData::default`) — this method is
    /// the one-downcast rule's write path. The default forwards to
    /// [`Self::child_parent_data_dyn_mut`] (no creation) for typed
    /// Direct storages, whose slots always exist.
    ///
    /// Returns `None` only when `index` is out of bounds or the
    /// context has no children access.
    fn child_parent_data_dyn_or_insert(
        &mut self,
        index: usize,
        _create: &dyn Fn() -> Box<dyn ParentData>,
    ) -> Option<&mut dyn ParentData> {
        self.child_parent_data_dyn_mut(index)
    }

    /// `TypeId` of the underlying parent-data type held by this erased
    /// context, when known.
    ///
    /// Returns `Some(TypeId::of::<P>())` for the blanket impl on
    /// `RawBoxLayoutContext<A, P>` when the context was constructed with
    /// children access (and therefore the `P` type is observable as
    /// type-of-the-stored-Vec). Returns `None` for children-less Direct
    /// contexts (P is still in the type parameter but no concrete
    /// payload exists) and for Proxy contexts (which delegate to the
    /// underlying erased ctx).
    ///
    /// **Use:** the in-crate `RawBoxLayoutContext::from_erased` ctor consults
    /// this to `debug_assert!` that the typed wrapper it is about to
    /// construct matches the underlying P — a mismatch indicates a
    /// pipeline / blanket-impl construction bug (a Direct ctx built
    /// with `Vec<ChildState<FlexParentData>>` would only be bridged
    /// to a typed `RawBoxLayoutContext<_, FlexParentData>`, never to a
    /// `RawBoxLayoutContext<_, BoxParentData>`). The default return is `None`
    /// so the debug_assert is a no-op for Proxy / no-children paths,
    /// which is correct: those carry no static evidence to check.
    ///
    /// Default `None` keeps the assertion conservative — only triggers
    /// on bug-shapes we can actually detect.
    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        None
    }

    /// Queries a child's intrinsic dimension from within `perform_layout`.
    ///
    /// Delegates to the pipeline's `box_intrinsic_query_borrowed` callback when
    /// one is wired (the production path used by `RenderIntrinsicWidth` /
    /// `RenderIntrinsicHeight`).  Returns `0.0` on Direct-storage contexts
    /// (unit tests, leaf-only paths) where no intrinsics callback is available —
    /// the same conservative fallback as `layout_child` returning `Size::ZERO`
    /// on the no-callback Direct path.
    ///
    /// `dimension` — which of the four intrinsic axes to query
    /// (`MinWidth`/`MaxWidth` pass a height extent; `MinHeight`/`MaxHeight`
    /// pass a width extent).
    fn child_intrinsic(
        &mut self,
        _index: usize,
        _dimension: crate::storage::IntrinsicDimension,
        _extent: f64,
    ) -> crate::error::RenderResult<f64> {
        Ok(0.0)
    }

    /// Signals that this node's layout updated state read by
    /// `compute_dry_layout` or `compute_dry_baseline`, so cached dry answers
    /// on this node and its ancestors must be dropped.
    fn invalidate_dry_cache(&mut self) {}

    /// Whether [`Self::invalidate_dry_cache`] was called during this layout
    /// pass.
    fn dry_cache_invalidated(&self) -> bool {
        false
    }

    /// Marks this node's layout pass as provisional (a layout builder whose
    /// child build is still pending in this frame's fixpoint), so an enclosing
    /// viewport withholds publishing scroll dimensions until the real child is
    /// laid out.
    fn note_provisional_layout(&mut self) {}

    /// Whether a descendant (or this node) marked its layout provisional during
    /// this node's pass.
    fn descendant_layout_provisional(&self) -> bool {
        false
    }

    /// Whether [`Self::note_provisional_layout`] was called on this direct
    /// leaf context.
    fn provisional_layout(&self) -> bool {
        false
    }
}

impl<A: Arity, P: ParentData + Default> ErasedBoxLayoutContext for RawBoxLayoutContext<'_, A, P> {
    #[inline]
    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct { text, .. } => lend_text(*text),
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.text(),
        }
    }

    #[inline]
    fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio {
        match &self.storage {
            BoxLayoutContextStorage::Direct { text, .. } => crate::pipeline::read_ratio(*text),
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.device_pixel_ratio(),
        }
    }

    #[inline]
    fn descendant_layout_degraded(&self) -> bool {
        match &self.storage {
            // A direct context runs no walk, so nothing can have degraded.
            BoxLayoutContextStorage::Direct { .. } => false,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.descendant_layout_degraded(),
        }
    }

    #[inline]
    fn descendant_layout_failed(&self) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => false,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.descendant_layout_failed(),
        }
    }

    #[inline]
    fn invalidate_dry_cache(&mut self) {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct {
                dry_cache_invalidated,
                ..
            } => *dry_cache_invalidated = true,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.invalidate_dry_cache(),
        }
    }

    #[inline]
    fn dry_cache_invalidated(&self) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct {
                dry_cache_invalidated,
                ..
            } => *dry_cache_invalidated,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.dry_cache_invalidated(),
        }
    }

    #[inline]
    fn note_provisional_layout(&mut self) {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct {
                provisional_layout, ..
            } => *provisional_layout = true,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.note_provisional_layout(),
        }
    }

    #[inline]
    fn descendant_layout_provisional(&self) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct {
                provisional_layout, ..
            } => *provisional_layout,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.descendant_layout_provisional(),
        }
    }

    #[inline]
    fn provisional_layout(&self) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct {
                provisional_layout, ..
            } => *provisional_layout,
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.provisional_layout(),
        }
    }

    #[inline]
    fn constraints(&self) -> BoxConstraints {
        // Owned by-value (Copy). Inner storage holds the canonical copy
        // (Direct.constraints or Proxy.constraints cache); read via the
        // LayoutContextApi accessor and deref-copy.
        *<Self as LayoutContextApi<'_, BoxProtocol, A, P>>::constraints(self)
    }

    #[inline]
    fn child_count(&self) -> usize {
        <Self as LayoutContextApi<'_, BoxProtocol, A, P>>::child_count(self)
    }

    #[inline]
    fn layout_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        <Self as LayoutContextApi<'_, BoxProtocol, A, P>>::layout_child(self, index, constraints)
    }

    #[inline]
    fn child_size(&self, index: usize) -> Option<&Size> {
        <Self as LayoutContextApi<'_, BoxProtocol, A, P>>::child_geometry(self, index)
    }

    #[inline]
    fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        // Direct-storage `RawBoxLayoutContext` does not carry a sliver callback
        // (it is used by leaf-only paths and unit tests that never wire
        // cross-protocol layout). Return `ZERO` — the same conservative
        // fallback as `layout_child` returning `Size::ZERO` on the
        // no-callback Direct path. Proxy storage delegates to the
        // underlying erased ctx which IS wired by the pipeline.
        match &mut self.storage {
            BoxLayoutContextStorage::Direct { .. } => Ok(SliverGeometry::ZERO),
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.layout_sliver_child(index, constraints)
            }
        }
    }

    #[inline]
    fn cached_sliver_child_layout(
        &self,
        index: usize,
    ) -> Option<(SliverConstraints, SliverGeometry)> {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => None,
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.cached_sliver_child_layout(index)
            }
        }
    }

    #[inline]
    fn sliver_child_needs_layout(&self, index: usize) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => true,
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.sliver_child_needs_layout(index)
            }
        }
    }

    #[inline]
    fn sliver_child_geometry_degraded(&self, index: usize) -> bool {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => false,
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.sliver_child_geometry_degraded(index)
            }
        }
    }

    #[inline]
    fn position_child(&mut self, index: usize, offset: Offset) {
        <Self as LayoutContextApi<'_, BoxProtocol, A, P>>::position_child(self, index, offset);
    }

    #[inline]
    fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        match &self.storage {
            BoxLayoutContextStorage::Direct { .. } => Ok(None),
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.child_distance_to_actual_baseline(index, baseline)
            }
        }
    }

    #[inline]
    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData> {
        // Storage-aware: Direct returns own children's parent_data;
        // Proxy delegates back through the underlying erased ctx.
        match &self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => children
                .as_ref()
                .and_then(|c| c.get(index))
                .map(|child| &child.parent_data as &dyn ParentData),
            BoxLayoutContextStorage::Proxy { erased, .. } => erased.child_parent_data_dyn(index),
        }
    }

    #[inline]
    fn child_parent_data_dyn_mut(&mut self, index: usize) -> Option<&mut dyn ParentData> {
        match &mut self.storage {
            BoxLayoutContextStorage::Direct { children, .. } => children
                .as_mut()
                .and_then(|c| c.get_mut(index))
                .map(|child| &mut child.parent_data as &mut dyn ParentData),
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.child_parent_data_dyn_mut(index)
            }
        }
    }

    #[inline]
    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        // Only report a concrete P when the Direct ctx actually holds
        // a `Vec<ChildState<P>>` payload (children present). For
        // children-less Direct ctxs and Proxy ctxs, returning None
        // (default) is correct — no concrete-payload evidence to assert
        // against. Proxy could chain through to the underlying erased's
        // own `parent_data_type_id` but today the upstream is always a
        // Direct ctx with the same P (the from_erased site is the only
        // construction path), so the extra plumbing buys nothing.
        match &self.storage {
            BoxLayoutContextStorage::Direct {
                children: Some(_), ..
            } => Some(std::any::TypeId::of::<P>()),
            BoxLayoutContextStorage::Direct { children: None, .. }
            | BoxLayoutContextStorage::Proxy { .. } => None,
        }
    }

    #[inline]
    fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        match &mut self.storage {
            // Direct-storage contexts have no intrinsics callback; return the
            // same conservative 0.0 that the default trait body produces.
            BoxLayoutContextStorage::Direct { .. } => Ok(0.0),
            // Proxy delegates to the pipeline-wired DriverBoxLayoutContext, which
            // holds the `BoxChildIntrinsicCallback` set by `layout_dirty_root`.
            BoxLayoutContextStorage::Proxy { erased, .. } => {
                erased.child_intrinsic(index, dimension, extent)
            }
        }
    }
}

// ============================================================================
// ERASED DRIVER LAYOUT CONTEXT (parent-data-erased pipeline storage)
// ============================================================================

/// Per-child layout state with PARENT-DATA-ERASED storage — what the
/// pipeline's layout walk owns.
///
/// The driver cannot name a parent's `ParentData` type (it walks
/// `dyn RenderObject` nodes), so the slot is `Option<Box<dyn
/// ParentData>>`, lazily created by the typed blanket bridge with
/// `T::ParentData::default()` on first mutable access
/// ([`ErasedBoxLayoutContext::child_parent_data_dyn_or_insert`]). This is
/// what lifts the former `ChildState<BoxParentData>` hardcode that
/// made every non-`BoxParentData` parent (Flex, Stack) panic in
/// production layout.
#[derive(Debug)]
pub struct ErasedChildState {
    /// Whether this child's committed geometry came from a degraded pass
    /// (see `RenderFlags::GEOMETRY_DEGRADED`). A parent that would serve this
    /// child's cached geometry must not treat the pass as healthy.
    pub geometry_degraded: bool,
    /// Render ID of this child.
    pub id: flui_foundation::RenderId,
    /// The size this pass's `layout_child` gave the child; `None` until it lays the child out.
    pub size: Option<Size>,
    /// Position offset set by parent.
    pub offset: Offset,
    /// Last constraints used to lay out this child when it is a sliver.
    pub sliver_constraints: Option<SliverConstraints>,
    /// Last geometry produced by this child when it is a sliver.
    pub sliver_geometry: Option<SliverGeometry>,
    /// Whether the child still needs layout in the backing render tree.
    pub needs_layout: bool,
    /// Whether the parent laid this child out during this pass.
    ///
    /// Set by `layout_child` and `position_child`, and committed after the
    /// parent's geometry validates as the child's placed generation — which
    /// paint, hit-test and semantics each compare against the parent's own
    /// (see `RenderState::placed_generation`).
    ///
    /// Keyed on `layout_child`, not `position_child` alone: a dozen
    /// single-child proxies (`Opacity`, `RepaintBoundary`, `Transform`, …) lay
    /// their child out and never position it, because the offset is implicitly
    /// zero. Gating on positioning would drop every one of them from paint.
    pub laid_out_this_pass: bool,
    /// Parent data, created on demand by the typed bridge.
    pub parent_data: Option<Box<dyn ParentData>>,
}

impl ErasedChildState {
    /// Creates an empty child slot.
    #[must_use]
    pub fn new(id: flui_foundation::RenderId) -> Self {
        Self {
            geometry_degraded: false,
            id,
            size: None,
            offset: Offset::ZERO,
            sliver_constraints: None,
            sliver_geometry: None,
            needs_layout: true,
            laid_out_this_pass: false,
            parent_data: None,
        }
    }
}

/// How a layout context learns that a descendant's layout was degraded
/// during its node's pass.
///
/// The arena counts every degradation event of the walk — a child failure
/// turned into a stand-in size or geometry, a poisoned node served its
/// stand-in — and a context captures the count when it is built. The walk
/// is depth-first and synchronous, so any event counted between a node's
/// context creation and its query happened inside that node's subtree, at
/// any depth. A parent that must not act on a stand-in (a viewport
/// publishing scroll dimensions) asks before it commits.
#[derive(Debug, Clone, Copy)]
pub struct DegradationProbe<'ctx> {
    events: &'ctx std::cell::Cell<u64>,
    baseline: u64,
}

impl<'ctx> DegradationProbe<'ctx> {
    /// A probe over the walk's counter, remembering its current value.
    #[must_use]
    pub fn new(events: &'ctx std::cell::Cell<u64>) -> Self {
        Self {
            events,
            baseline: events.get(),
        }
    }

    /// Whether the counter moved since the probe was taken.
    #[must_use]
    pub fn degraded(&self) -> bool {
        self.events.get() > self.baseline
    }
}

/// How a layout context records and observes a provisional descendant layout
/// (for example, a layout builder whose child build is still pending in this
/// frame's fixpoint).
#[derive(Debug, Clone, Copy)]
pub struct ProvisionalProbe<'ctx> {
    events: &'ctx std::cell::Cell<u64>,
    baseline: u64,
}

impl<'ctx> ProvisionalProbe<'ctx> {
    /// A probe over the walk's provisional-layout counter, remembering its
    /// current value.
    #[must_use]
    pub fn new(events: &'ctx std::cell::Cell<u64>) -> Self {
        Self {
            events,
            baseline: events.get(),
        }
    }

    /// Records a provisional layout event in this walk.
    pub fn note(&self) {
        self.events.set(self.events.get().saturating_add(1));
    }

    /// Whether a provisional layout event was recorded since the probe was taken.
    #[must_use]
    pub fn provisional(&self) -> bool {
        self.events.get() > self.baseline
    }
}

/// Driver-native, parent-data-erased implementation of
/// [`ErasedBoxLayoutContext`] — the production layout walk's context.
///
/// Mirrors the Direct `RawBoxLayoutContext` shape (children slice, child
/// ids, synchronous layout callback) minus the `P` parameter; the
/// typed view is reconstructed per node by the blanket bridge's
/// `from_erased` with the node's OWN `Arity` and `ParentData`.
pub struct DriverBoxLayoutContext<'ctx> {
    constraints: BoxConstraints,
    /// See [`DegradationProbe`]: how this context learns of a degraded
    /// descendant. `None` in contexts the production walk did not build.
    degradation: Option<DegradationProbe<'ctx>>,
    /// See [`ProvisionalProbe`]: how this context records and observes a
    /// provisional descendant layout. `None` in contexts the production walk
    /// did not build.
    provisional: Option<ProvisionalProbe<'ctx>>,
    descendant_error: Option<&'ctx std::cell::Cell<bool>>,
    children: &'ctx mut Vec<ErasedChildState>,
    child_ids: &'ctx [flui_foundation::RenderId],
    layout_child_callback: BoxChildLayoutCallback<'ctx>,
    actual_baseline_callback: ActualBaselineChildCallback<'ctx>,
    /// Optional callback for cross-protocol sliver child layout.
    ///
    /// `None` when no sliver children are present in this subtree walk.
    /// `layout_sliver_child` returns [`SliverGeometry::ZERO`] in that
    /// case, matching the conservative fallback on the box path.
    sliver_layout_child_callback: Option<SliverChildLayoutCallback<'ctx>>,
    /// Optional callback for querying Box child intrinsic dimensions from
    /// within a Box parent's `perform_layout`.
    ///
    /// `None` on all paths that do not involve a Box parent that reads child
    /// intrinsics (the overwhelming majority of layout nodes).  When `None`,
    /// `child_intrinsic` returns `0.0` — the same conservative fallback as
    /// `layout_child` returning `Size::ZERO` on the no-callback Direct path.
    ///
    /// Wired by `layout_dirty_root` in `subtree_arena.rs` via
    /// `box_intrinsic_query_borrowed` — the same pre-acquired subtree pool
    /// already used for the Sliver→Box intrinsic path.
    intrinsics_child_callback: Option<BoxChildIntrinsicCallback<'ctx>>,
    /// The UI runtime's text context, lent to the node this context lays out.
    text: TextSource<'ctx>,
    /// Set when the node's layout writes state read by `compute_dry_layout`
    /// or `compute_dry_baseline`.
    dry_cache_invalidated: bool,
}

impl std::fmt::Debug for DriverBoxLayoutContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The layout / baseline / intrinsic callbacks are live driver
        // closures over the slot map; report constraints and child state.
        f.debug_struct("DriverBoxLayoutContext")
            .field("constraints", &self.constraints)
            .field("children", &self.children)
            .field("child_ids", &self.child_ids)
            .finish_non_exhaustive()
    }
}

impl<'ctx> DriverBoxLayoutContext<'ctx> {
    /// Creates the walk-side context over pre-built child slots.
    ///
    /// `sliver_layout_child_callback` is `None` when the parent is known
    /// to have no sliver children (avoids the allocation + closure
    /// construction on the all-box common path).
    ///
    /// `intrinsics_child_callback` is `None` when the parent is known not
    /// to query child intrinsics during `perform_layout` (the common path).
    /// Wired to `box_intrinsic_query_borrowed` by `layout_dirty_root` so that
    /// `RenderIntrinsicWidth` / `RenderIntrinsicHeight` can measure their child
    /// from within the layout walk.
    ///
    /// `text` is the pipeline's text context the node measures with.
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per walk-side seam the constructor's callers wire; grouping them would only move the list into a struct"
    )]
    pub fn new(
        constraints: BoxConstraints,
        children: &'ctx mut Vec<ErasedChildState>,
        child_ids: &'ctx [flui_foundation::RenderId],
        layout_child_callback: BoxChildLayoutCallback<'ctx>,
        actual_baseline_callback: ActualBaselineChildCallback<'ctx>,
        sliver_layout_child_callback: Option<SliverChildLayoutCallback<'ctx>>,
        intrinsics_child_callback: Option<BoxChildIntrinsicCallback<'ctx>>,
        degradation: Option<DegradationProbe<'ctx>>,
        text: TextSource<'ctx>,
    ) -> Self {
        Self {
            constraints,
            degradation,
            provisional: None,
            descendant_error: None,
            children,
            child_ids,
            layout_child_callback,
            actual_baseline_callback,
            sliver_layout_child_callback,
            intrinsics_child_callback,
            text,
            dry_cache_invalidated: false,
        }
    }

    /// Attaches the walk's provisional-layout probe.
    #[must_use]
    pub(crate) fn with_provisional(mut self, probe: ProvisionalProbe<'ctx>) -> Self {
        self.provisional = Some(probe);
        self
    }

    /// Attaches the walk's per-pass descendant-error flag.
    #[must_use]
    pub(crate) fn with_descendant_error(mut self, flag: &'ctx std::cell::Cell<bool>) -> Self {
        self.descendant_error = Some(flag);
        self
    }

    /// Whether the node laid out against this context called
    /// [`ErasedBoxLayoutContext::invalidate_dry_cache`].
    #[must_use]
    pub(crate) fn dry_cache_invalidated(&self) -> bool {
        self.dry_cache_invalidated
    }
}

impl ErasedBoxLayoutContext for DriverBoxLayoutContext<'_> {
    fn constraints(&self) -> BoxConstraints {
        self.constraints
    }

    fn text(&mut self) -> crate::error::RenderResult<TextContextMut<'_>> {
        lend_text(self.text)
    }

    fn device_pixel_ratio(&self) -> flui_foundation::geometry::DevicePixelRatio {
        crate::pipeline::read_ratio(self.text)
    }

    fn descendant_layout_degraded(&self) -> bool {
        self.degradation.is_some_and(|probe| probe.degraded())
    }

    fn descendant_layout_failed(&self) -> bool {
        self.descendant_error.is_some_and(std::cell::Cell::get)
    }

    fn invalidate_dry_cache(&mut self) {
        self.dry_cache_invalidated = true;
    }

    fn dry_cache_invalidated(&self) -> bool {
        self.dry_cache_invalidated
    }

    fn note_provisional_layout(&mut self) {
        if let Some(probe) = self.provisional {
            probe.note();
        }
    }

    fn descendant_layout_provisional(&self) -> bool {
        self.provisional.is_some_and(|probe| probe.provisional())
    }

    fn child_count(&self) -> usize {
        self.child_ids.len()
    }

    fn layout_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(Size::ZERO);
        };
        let size = (self.layout_child_callback)(child_id, constraints)?;
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.size = Some(size);
        }
        Ok(size)
    }

    fn child_size(&self, index: usize) -> Option<&Size> {
        self.children.get(index)?.size.as_ref()
    }

    fn child_distance_to_actual_baseline(
        &self,
        index: usize,
        baseline: crate::traits::TextBaseline,
    ) -> crate::error::RenderResult<Option<f64>> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(None);
        };
        (self.actual_baseline_callback)(child_id, baseline)
    }

    fn layout_sliver_child(
        &mut self,
        index: usize,
        constraints: SliverConstraints,
    ) -> crate::error::RenderResult<SliverGeometry> {
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(SliverGeometry::ZERO);
        };
        let geometry = match self.sliver_layout_child_callback {
            Some(cb) => (cb)(child_id, constraints)?,
            None => SliverGeometry::ZERO,
        };
        if let Some(slot) = self.children.get_mut(index) {
            slot.laid_out_this_pass = true;
            slot.sliver_constraints = Some(constraints);
            slot.sliver_geometry = Some(geometry);
            slot.needs_layout = false;
        }
        Ok(geometry)
    }

    fn cached_sliver_child_layout(
        &self,
        index: usize,
    ) -> Option<(SliverConstraints, SliverGeometry)> {
        let slot = self.children.get(index)?;
        Some((slot.sliver_constraints?, slot.sliver_geometry?))
    }

    fn sliver_child_needs_layout(&self, index: usize) -> bool {
        self.children
            .get(index)
            .is_none_or(|slot| slot.needs_layout)
    }

    fn sliver_child_geometry_degraded(&self, index: usize) -> bool {
        self.children
            .get(index)
            .is_some_and(|slot| slot.geometry_degraded)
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
        // Evidence from the first created slot; all slots in one walk
        // frame share the (single) parent's type by construction.
        self.children
            .iter()
            .find_map(|slot| slot.parent_data.as_deref())
            .map(|pd| (pd as &dyn std::any::Any).type_id())
    }

    fn child_intrinsic(
        &mut self,
        index: usize,
        dimension: crate::storage::IntrinsicDimension,
        extent: f64,
    ) -> crate::error::RenderResult<f64> {
        let Some(callback) = self.intrinsics_child_callback else {
            return Ok(0.0);
        };
        let Some(&child_id) = self.child_ids.get(index) else {
            return Ok(0.0);
        };
        callback(child_id, dimension, extent)
    }
}

/// Hit test result for box protocol.
#[derive(Debug, Default)]
pub struct BoxHitTestResult {
    /// Path of hit test entries from leaf to root.
    pub path: Vec<BoxHitTestEntry>,
}

impl BoxHitTestResult {
    /// Creates a new empty hit test result.
    #[must_use]
    pub fn new() -> Self {
        Self { path: Vec::new() }
    }

    /// Adds an entry to the hit test path.
    pub fn add(&mut self, entry: BoxHitTestEntry) {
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

    /// Clears all hit entries.
    pub fn clear(&mut self) {
        self.path.clear();
    }
}

/// Individual hit test entry for box protocol.
#[derive(Debug, Clone)]
pub struct BoxHitTestEntry {
    /// Target identifier.
    pub target_id: u64,
    /// Transform from target to root coordinates.
    pub transform: Matrix4,
}

impl BoxHitTestEntry {
    /// Creates a new hit test entry.
    #[must_use]
    pub fn new(target_id: u64, transform: Matrix4) -> Self {
        Self {
            target_id,
            transform,
        }
    }

    /// Creates a hit test entry with identity transform.
    #[must_use]
    pub fn with_id(target_id: u64) -> Self {
        Self::new(target_id, Matrix4::IDENTITY)
    }
}

/// Driver-supplied child recursion for the box hit-test walk.
///
/// `(index, position_override, local_transform)`:
/// - `position_override`: `Some(p)` tests the child at the exact position
///   `p` (the parent already transformed it — clip / transform objects);
///   `None` tests at the child's laid-out position (the driver subtracts
///   the child's `RenderState.offset`).
/// - `local_transform`: the FORWARD (paint-direction) transform
///   [`RawBoxHitTestContext`]'s own ctx-level stack accumulated before this call
///   (`None` when nothing was pushed). The driver pushes its inverse onto
///   the shared `HitTestResult` for the duration of the recursive call —
///   see [`RawBoxHitTestContext::hit_test_child`] — so a render object that calls
///   `ctx.push_offset`/`ctx.push_transform`/`ctx.with_transform` before
///   testing a child gets that push folded into `HitTestEntry.transform`
///   instead of silently discarded.
///
/// Returns whether the child subtree was hit.
pub type HitTestChildCallback<'a> =
    &'a mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool;

/// Box-protocol hit-test context: local-space position, the entry
/// path under construction, the live child recursion supplied by the
/// pipeline driver, and the transform stack (with a cached composition,
/// see [`RawBoxHitTestContext::current_transform`]).
///
/// # Transform accumulation
///
/// `current_transform()` previously folded the
/// entire `transform_stack: Vec<Matrix4>` via
/// `iter().fold(IDENTITY, |acc, t| acc * t)` -- O(N) matrix-multiply
/// chain on every hit-test entry. Hit testing is hot-path; a 30-deep
/// tree paid 30 mat-mults per entry.
///
/// The fix is a cached composition: alongside the explicit `transform_stack`, the ctx maintains
/// `composed_transform: Matrix4` updated incrementally on
/// `push_transform` (one mat-mult) and recomputed on `pop_transform`
/// (one full re-fold over the now-shorter stack). Per-call cost
/// drops from O(stack_depth) to O(1) for queries, and pops stay
/// O(stack_depth) but amortize across the matched push.
///
/// # Reaching the driver
///
/// `composed_transform` used to be purely local bookkeeping: nothing ever
/// read it except an `add_self` that was itself dead in production, and which
/// has since been deleted along with every other writer into the protocol-level
/// hit result (issue #844) — render objects register through
/// [`HitTestContext::register_self_hit_entry`], which the driver reads.
/// [`hit_test_child`](Self::hit_test_child)
/// and [`hit_test_child_at_layout_offset`](Self::hit_test_child_at_layout_offset)
/// now hand `composed_transform` to the driver's [`HitTestChildCallback`]
/// on every call, so a push made via `push_transform`/`push_offset` (or
/// the `with_transform`/`with_offset` scope helpers) actually reaches
/// `HitTestEntry.transform`.
///
/// [`HitTestContext::register_self_hit_entry`]: crate::context::HitTestContext::register_self_hit_entry
pub struct RawBoxHitTestContext<'ctx, A: Arity, P: ParentData> {
    position: Offset,
    result: BoxHitTestResult,
    /// Live recursion into the pipeline's hit-test walk. `None` in
    /// leaf test fixtures — child tests then report a miss.
    child_callback: Option<HitTestChildCallback<'ctx>>,
    /// The laid-out rects of the children, when the walk lends them (ADR-0440).
    child_rects: super::ChildRects<'ctx>,
    /// Inline for the one or two levels a hit visit pushes, so a
    /// transformed child costs no allocation.
    transform_stack: smallvec::SmallVec<[Matrix4; 2]>,
    /// Cached composition of `transform_stack` in push-order. Kept in
    /// sync with the stack via `push_transform` (multiply in) and
    /// `pop_transform` (full re-fold over the truncated stack).
    composed_transform: Matrix4,
    _phantom: std::marker::PhantomData<(&'ctx (), A, P)>,
}

impl<A: Arity, P: ParentData> std::fmt::Debug for RawBoxHitTestContext<'_, A, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `child_callback` is the driver's live hit-test recursion; report
        // the position, accumulated result, and transform state.
        f.debug_struct("RawBoxHitTestContext")
            .field("position", &self.position)
            .field("result", &self.result)
            .field("transform_stack", &self.transform_stack)
            .field("composed_transform", &self.composed_transform)
            .finish_non_exhaustive()
    }
}

impl<'ctx, A: Arity, P: ParentData> RawBoxHitTestContext<'ctx, A, P> {
    /// Creates a new box hit test context.
    #[must_use]
    pub fn new(position: Offset) -> Self {
        Self {
            position,
            result: BoxHitTestResult::new(),
            child_callback: None,
            child_rects: super::ChildRects::NONE,
            transform_stack: smallvec::SmallVec::new(),
            composed_transform: Matrix4::IDENTITY,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Creates a context wired to the pipeline driver's child
    /// recursion — the production constructor (the `new` form is for
    /// leaf-only test fixtures).
    pub fn with_child_callback(position: Offset, callback: HitTestChildCallback<'ctx>) -> Self {
        Self {
            position,
            result: BoxHitTestResult::new(),
            child_callback: Some(callback),
            child_rects: super::ChildRects::NONE,
            transform_stack: smallvec::SmallVec::new(),
            composed_transform: Matrix4::IDENTITY,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Gives the context the laid-out rects of the children the walk lends
    /// (ADR-0440).
    #[must_use]
    pub(crate) fn with_child_rects(mut self, child_rects: super::ChildRects<'ctx>) -> Self {
        self.child_rects = child_rects;
        self
    }

    /// The laid-out rects of the children the walk lent.
    pub(crate) fn child_rects(&self) -> super::ChildRects<'ctx> {
        self.child_rects
    }

    /// Returns the current accumulated transform.
    ///
    /// O(1) -- reads the cached composition. See the type-level doc for
    /// the incremental-composition design.
    #[must_use]
    pub fn current_transform(&self) -> Matrix4 {
        self.composed_transform
    }

    /// Recomputes [`Self::composed_transform`] from `transform_stack`.
    /// Used by `pop_transform` because matrix inversion to "subtract"
    /// the popped factor is more expensive (and more numerically
    /// fraught) than a full re-fold over a typically-shallow stack.
    #[inline]
    fn recompute_composed(&mut self) {
        self.composed_transform = self
            .transform_stack
            .iter()
            .fold(Matrix4::IDENTITY, |acc, t| acc * *t);
    }

    /// The FORWARD transform to hand the driver for the next child call,
    /// or `None` when nothing is pushed — an empty stack must stay `None`
    /// rather than `Some(IDENTITY)` so the driver's hot path (the
    /// overwhelming majority of render objects, which never touch
    /// `push_transform`/`push_offset`) skips the `with_paint_transform`
    /// scope entirely instead of pushing a no-op identity onto the shared
    /// `HitTestResult` stack on every single child recursion.
    #[inline]
    fn local_transform_for_driver(&self) -> Option<Matrix4> {
        if self.transform_stack.is_empty() {
            None
        } else {
            Some(self.composed_transform)
        }
    }
}

impl<'ctx, A: Arity, P: ParentData> HitTestContextApi<'ctx, BoxProtocol, A, P>
    for RawBoxHitTestContext<'ctx, A, P>
{
    fn position(&self) -> &Offset {
        &self.position
    }

    fn is_hit(&self, bounds: Rect) -> bool {
        bounds.contains(Point::new(self.position.dx, self.position.dy))
    }

    fn hit_test_child(&mut self, index: usize, position: Offset) -> bool {
        let local_transform = self.local_transform_for_driver();
        match self.child_callback.as_mut() {
            Some(callback) => callback(index, Some(position), local_transform),
            None => false,
        }
    }

    fn hit_test_child_at_layout_offset(&mut self, index: usize) -> bool {
        let local_transform = self.local_transform_for_driver();
        match self.child_callback.as_mut() {
            Some(callback) => callback(index, None, local_transform),
            None => false,
        }
    }

    fn push_transform(&mut self, transform: Matrix4) {
        // Keep the cached composition in sync. One mat-mult
        // per push amortizes O(stack_depth) hit-test queries down
        // to O(1).
        self.transform_stack.push(transform);
        self.composed_transform *= transform;
    }

    fn pop_transform(&mut self) {
        // A popped factor cannot be "un-multiplied" cheaply
        // (would require matrix inverse + multiply, ~5x cost of a
        // forward fold and numerically fragile). Full re-fold over
        // the now-shorter stack is the cleanest fix; hit-test stacks
        // measure ~20-40 deep in practice, well within
        // matrix-multiply burst budgets.
        self.transform_stack.pop();
        self.recompute_composed();
    }
}
