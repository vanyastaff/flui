//! Generic element core with arity-based child management.
//!
//! This module provides `ElementCore<V, A>`, a generic struct that contains
//! all common element state and lifecycle logic. By using this core, element
//! implementations can delegate most boilerplate to generic code.
//!
//! # Boilerplate Elimination
//!
//! ElementCore eliminates:
//! - ✅ Lifecycle boilerplate (mount/unmount/activate/deactivate) - ~40 lines
//! - ✅ View type casting boilerplate - ~10 lines
//! - ✅ PipelineOwner propagation boilerplate - ~15 lines
//! - ✅ Child management patterns - ~30 lines
//! - ✅ Trivial getters (lifecycle(), depth(), etc.) - ~10 lines
//!
//! **Total: ~105 lines eliminated per element type**
//!
//! # Example
//!
//! ```rust,ignore
//! use flui_view::element::{ElementCore, Single};
//!
//! pub struct StatelessElement<V: StatelessView> {
//!     core: ElementCore<V, Single>,  // All common state
//! }
//!
//! impl<V: StatelessView> ElementBase for StatelessElement<V> {
//!     // Simple delegations (one-liners)
//!     fn lifecycle(&self) -> Lifecycle { self.core.lifecycle() }
//!     fn mount(&mut self, p: Option<ElementId>, s: usize) { self.core.mount(p, s) }
//!
//!     // Only view-specific logic remains. Real component builds run through
//!     // BuildOwner::build_scope, which supplies a live tree-backed LiveBuildContext.
//!     fn perform_build(&mut self) {
//!         if !self.core.should_build() { return; }
//!         self.core.clear_dirty();
//!     }
//! }
//! ```

use std::{any::TypeId, cell::Cell, marker::PhantomData, rc::Rc};

use flui_foundation::{ElementId, ListenerCallback};
use flui_rendering::pipeline::PipelineCell;

use super::arity::ElementArity;
use crate::{
    element::{Lifecycle, dispatch::ViewUpdate},
    owner::ExternalBuildScheduler,
    view::View,
};

/// The `V`-independent half of [`ElementCore`]: every field except the view
/// itself, plus the cold lifecycle transitions, compiled ONCE instead of once
/// per `Element<V, A, B>` instantiation.
///
/// Why this split exists: the lifecycle methods (`mount`/`unmount`/
/// `activate`/`deactivate`/`set_pipeline_owner`)
/// run only when nodes mount or move — never per frame — yet as generic
/// methods their bodies (dominated by `tracing` callsite machinery) were
/// duplicated into every one of the 130+ view-type instantiations in
/// `flui-widgets`, 13.7% of that crate's LLVM lines. The only `V`-dependence
/// in any of those bodies is `TypeId::of::<V>()` inside a log line, so the
/// bodies live here, take the `TypeId` as a runtime value, and the generic
/// methods on [`ElementCore`] are `#[inline]` forwarders. Hot paths
/// (`should_build`, the dirty flag, view access) stay on the generic type —
/// they are field reads that inline to nothing either way.
pub(crate) struct CoreState {
    /// Current lifecycle state (Initial, Active, Inactive, or Defunct).
    pub(super) lifecycle: Lifecycle,

    /// Depth in the element tree (root = 0), stamped by
    /// [`ElementTree`](crate::tree::ElementTree) through
    /// [`ElementBase::set_depth`](crate::view::ElementBase::set_depth)
    /// whenever the node's depth is set, before `mount` and on every move.
    /// Held in 32 bits, which share a word with the lifecycle and the owed
    /// build: a tree four billion elements deep does not fit in memory.
    pub(super) depth: u32,

    /// The build this element is owed.
    /// A listener between frames does not touch it: its rebuild handle queues
    /// the element on the external build inbox, and the drain marks it dirty.
    owed: Cell<OwedBuild>,

    /// Whether the element's last deactivation ended a lookup of a publishing element: its
    /// activation then runs `did_change_dependencies` before its next build, since what it finds
    /// depends on where it stands (ADR-0549 §1).
    lookups_ended: bool,

    /// Owner-local handle to the render tree's `PipelineOwner`, propagated
    /// from parent elements. Typed directly -- no `Arc<dyn Any>` erasure --
    /// since `PipelineCell` is already a concrete, non-generic type.
    pub(super) pipeline_owner: Option<PipelineCell>,

    /// This element's own `ElementId`, stamped at slab insertion.
    pub(super) self_id: Option<ElementId>,

    /// Handle for scheduling THIS element's rebuild from a listener callback
    /// fired outside a frame; captured at mount.
    pub(super) external_scheduler: Option<ExternalBuildScheduler>,

    /// Where the view this element was mounted for was created, copied from
    /// [`View::creation_site`] at mount (zero-sized without sites).
    pub(super) site: flui_foundation::CreationSite,
}

/// The element user code runs for: what a function compiled once needs of an
/// [`ElementCore`] (ADR-0405).
#[derive(Clone, Copy)]
pub(crate) struct Building<'a> {
    pub(super) core: &'a CoreState,
    /// The type of the element's view, which a panic is reported under.
    pub(super) view_type: TypeId,
}

/// The build an element is owed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwedBuild {
    /// None: it shows what it was last built from.
    Nothing,
    /// Its first one, before which it owns no render object and no child.
    First,
    /// Another one, for whatever marked it.
    Another,
}

impl CoreState {
    /// Whether the element is owed a build.
    pub(super) fn is_dirty(&self) -> bool {
        self.owed.get() != OwedBuild::Nothing
    }

    /// Whether the build the element is owed is its first one.
    fn awaits_first_build(&self) -> bool {
        self.owed.get() == OwedBuild::First
    }

    /// Owes the element a build. One that waits for its first still does.
    pub(super) fn mark_dirty(&self) {
        if !self.awaits_first_build() {
            self.owed.set(OwedBuild::Another);
        }
    }

    /// Notes that a build ran to its end.
    pub(super) fn clear_dirty(&self) {
        self.owed.set(OwedBuild::Nothing);
    }

    fn new() -> Self {
        Self {
            lifecycle: Lifecycle::Initial,
            depth: 0,
            owed: Cell::new(OwedBuild::First),
            lookups_ended: false,
            pipeline_owner: None,
            self_id: None,
            external_scheduler: None,
            site: flui_foundation::CreationSite::unknown(),
        }
    }

    fn set_depth(&mut self, depth: usize) {
        self.depth =
            u32::try_from(depth).expect("BUG: an element tree is never 2^32 elements deep");
    }

    fn mount(&mut self, owner: &mut crate::ElementOwner<'_>, view_type: TypeId) {
        debug_assert!(
            self.lifecycle.is_initial(),
            "BUG: mount from {:?} — mount runs once, \
             on a freshly created element; reuse goes through activate()",
            self.lifecycle
        );
        self.lifecycle = Lifecycle::Active;

        // Capture the handle that lets an out-of-frame listener tick schedule
        // THIS element's rebuild (see `create_mark_dirty_callback`). Stamped
        // here — after `set_self_id` ran at slab insertion — so the callback
        // built in a behavior's `on_mount` (e.g. `AnimatedBehavior`) already
        // sees it.
        self.external_scheduler = Some(owner.external_scheduler());

        // Children will be mounted during perform_build
        tracing::debug!(
            "ElementCore::mount lifecycle={:?} depth={} view_type={:?}",
            self.lifecycle,
            self.depth,
            view_type
        );
    }

    fn unmount(&mut self, view_type: TypeId) {
        self.lifecycle = Lifecycle::Defunct;

        tracing::debug!(
            "ElementCore::unmount lifecycle={:?} view_type={:?}",
            self.lifecycle,
            view_type
        );
    }

    fn activate(&mut self, view_type: TypeId) {
        debug_assert!(
            self.lifecycle.can_activate(),
            "BUG: activate from {:?} — only an Inactive element may be \
             reactivated; Defunct in particular has disposed its state",
            self.lifecycle
        );
        self.lifecycle = Lifecycle::Active;

        tracing::debug!(
            "ElementCore::activate lifecycle={:?} view_type={:?}",
            self.lifecycle,
            view_type
        );
    }

    fn deactivate(&mut self, view_type: TypeId) {
        debug_assert!(
            self.lifecycle.can_deactivate(),
            "BUG: deactivate from {:?} — only an Active element may be \
             deactivated",
            self.lifecycle
        );
        self.lifecycle = Lifecycle::Inactive;

        tracing::debug!(
            "ElementCore::deactivate lifecycle={:?} view_type={:?}",
            self.lifecycle,
            view_type
        );
    }

    fn set_pipeline_owner(&mut self, owner: PipelineCell, view_type: TypeId) {
        self.pipeline_owner = Some(owner);
        tracing::debug!(
            "ElementCore::set_pipeline_owner received PipelineCell for view_type={:?}",
            view_type
        );
    }

    pub(super) fn rebuild_handle(&self) -> crate::RebuildHandle {
        match (self.external_scheduler.clone(), self.self_id) {
            (Some(scheduler), Some(element)) => crate::RebuildHandle::new(scheduler, element),
            _ => crate::RebuildHandle::inert(),
        }
    }

    fn create_mark_dirty_callback(&self, reason: crate::RebuildReason) -> ListenerCallback {
        let handle = self.rebuild_handle();
        std::rc::Rc::new(move || {
            handle.schedule(reason);
        })
    }
}

/// Generic element core with arity-based child management.
///
/// This struct contains all common element state and lifecycle logic,
/// parameterized by:
/// - `V`: The View type (must be Clone + 'static)
/// - `A`: The arity type (Leaf, Single, Optional, Variable)
///
/// # Type Parameters
///
/// * `V` - The View type this element manages. Must be cloneable because Views
///   are recreated each build cycle.
/// * `A` - The arity type (Leaf/Single/Optional/Variable) determining how many
///   children this element can have.
///
/// # Design Pattern
///
/// ElementCore is used as a **composition pattern**, not inheritance:
///
/// ```rust,ignore
/// pub struct StatelessElement<V: StatelessView> {
///     core: ElementCore<V, Single>,  // Composition
/// }
/// ```
///
/// This preserves object safety (ElementBase has no generics) while
/// enabling generic code internally.
pub struct ElementCore<V, A>
where
    V: Clone + 'static,
    A: ElementArity,
{
    /// The current View configuration, in the shared allocation the
    /// [`BoxedView`](crate::BoxedView) that offered it holds: an update
    /// takes the new allocation instead of copying the view.
    view: Rc<V>,

    /// Everything `V`-independent — lifecycle, depth, dirty flag, owner
    /// links — lives in the non-generic [`CoreState`] so its cold methods
    /// are compiled once, not once per view type. See `CoreState`'s docs.
    ///
    /// The `(self_id, depth)` pair stamped here is what `setState` pushes
    /// onto the dirty heap that
    /// [`BuildOwner::build_scope`](crate::owner::BuildOwner) drains.
    //
    // Children are slab-resident nodes addressed by
    // `ElementId` in the single [`ElementTree`](crate::tree::ElementTree);
    // a node's child list is its
    // [`ElementNode::child_ids`](crate::tree::ElementNode). `A: ElementArity`
    // enforces the child-count constraint at the type level and carries no
    // storage. The build half returns OWNED child
    // views (`build_into_views`); the reconcile half runs against the slab
    // in `BuildOwner::build_scope`.
    state: CoreState,

    /// Phantom data for generic parameter A.
    _phantom: PhantomData<A>,
}

impl<V, A> ElementCore<V, A>
where
    V: Clone + 'static,
    A: ElementArity,
{
    /// Create a new ElementCore with the given view.
    ///
    /// # Arguments
    ///
    /// * `view` - The initial View configuration
    ///
    /// # Returns
    ///
    /// A new ElementCore in Initial lifecycle state.
    pub fn new(view: Rc<V>) -> Self {
        Self {
            view,
            state: CoreState::new(),
            _phantom: PhantomData,
        }
    }

    /// The view-independent state, for the helpers that do not name `V`
    /// (ADR-0405).
    pub(crate) fn state(&self) -> &CoreState {
        &self.state
    }

    /// The view-independent half with the type of the view.
    pub(crate) fn building(&self) -> Building<'_> {
        Building {
            core: &self.state,
            view_type: TypeId::of::<V>(),
        }
    }

    /// Set this element's own `ElementId`. Called by
    /// [`crate::tree::ElementTree`] immediately after slab insertion
    /// via [`crate::view::ElementBase::set_self_id`].
    pub(crate) fn set_self_id(&mut self, id: ElementId) {
        self.state.self_id = Some(id);
    }

    /// This element's own `ElementId`, stamped at slab insertion via
    /// [`Self::set_self_id`]. `None` for a hand-rolled element that bypassed
    /// `ElementTree::insert` / `mount_root_*` (not slab-addressable).
    ///
    /// Read by the behaviors to anchor the live build-time
    /// [`LiveBuildContext`](crate::context::BuildContext) ancestor walk at the real
    /// node; the in-flight element is extracted by value during build,
    /// so this id addresses the now-empty slot the walk skips.
    pub(crate) fn self_id(&self) -> Option<ElementId> {
        self.state.self_id
    }

    // NOTE: the production build/reconcile path reads `self_id` through
    // the element surface stamped by `set_self_id`; external consumers
    // (the build-time `LiveBuildContext` anchor) go through [`Self::self_id`].

    // ========================================================================
    // Lifecycle Methods (eliminates ~40 lines of boilerplate per element)
    // ========================================================================

    /// Record this element's depth in the element tree (root = 0).
    ///
    /// Called by [`crate::tree::ElementTree`] through
    /// [`crate::view::ElementBase::set_depth`] whenever it sets the node's
    /// depth: before `mount`, and again when a GlobalKey retake or a reparent
    /// moves the subtree. The tree owns the value and stamps it.
    #[inline]
    pub(crate) fn set_depth(&mut self, depth: usize) {
        self.state.set_depth(depth);
    }

    /// Mount this element into the tree.
    ///
    /// Sets lifecycle to Active and records the parent. The depth is not
    /// derived here: the tree stamps it through
    /// [`ElementBase::set_depth`](crate::view::ElementBase::set_depth) before
    /// mount. Child reconciliation stays centralized in
    /// `BuildOwner::build_scope`.
    ///
    /// # Arguments
    ///
    /// * `_parent` - The parent ElementId (if any); not stored
    /// * `_slot` - The element's sibling slot index; not stored
    /// * `owner` - Split-borrow handle into the BuildOwner. Kept on the
    ///   signature so behavior `on_mount` hooks can register global keys,
    ///   child managers, listeners, or other owner-backed resources while
    ///   child reconciliation remains centralized in `BuildOwner::build_scope`.
    #[inline]
    pub(crate) fn mount(
        &mut self,
        _parent: Option<ElementId>,
        _slot: usize,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        self.state.mount(owner, TypeId::of::<V>());
    }

    /// Unmount this element (permanently removed).
    ///
    /// Sets lifecycle to Defunct. Children are slab-resident nodes:
    /// the [`ElementTree`](crate::tree::ElementTree) drives the
    /// deepest-first id-unmount of descendants (via
    /// `BuildOwner::finalize_tree` / `collect_elements_to_unmount`), so
    /// this element does not free a child subtree itself. The
    /// split-borrow `owner` handle is kept on the signature so behavior
    /// `on_unmount` hooks (GlobalKey deregistration, dependent-set
    /// cleanup) still run through the unified `Element::unmount`.
    #[inline]
    pub(crate) fn unmount(&mut self, _owner: &mut crate::ElementOwner<'_>) {
        self.state.unmount(TypeId::of::<V>());
    }

    /// Activate this element (re-inserted into tree).
    ///
    /// Sets lifecycle to Active. Child activation is the slab's job
    /// (descendants are independent nodes), not a recursive walk from
    /// here.
    #[inline]
    pub(crate) fn activate(&mut self) {
        self.state.activate(TypeId::of::<V>());
    }

    /// Deactivate this element (temporarily removed from tree).
    ///
    /// Sets lifecycle to Inactive. Child deactivation is the slab's
    /// job (descendants are independent nodes), not a recursive walk from
    /// here.
    #[inline]
    pub(crate) fn deactivate(&mut self) {
        self.state.deactivate(TypeId::of::<V>());
    }

    /// Remembers that the element's deactivation ended a lookup of a publishing element.
    pub(crate) fn note_lookups_ended(&mut self) {
        self.state.lookups_ended = true;
    }

    /// Whether the element's last deactivation ended a lookup, which this answer forgets.
    pub(crate) fn take_lookups_ended(&mut self) -> bool {
        std::mem::take(&mut self.state.lookups_ended)
    }

    // ========================================================================
    // View Update (eliminates type casting boilerplate ~10 lines)
    // ========================================================================

    /// Update this element with a new View of the same type.
    ///
    /// Dispatch routes through
    /// `crate::element::dispatch::dispatch_view_update` (`pub(crate)`),
    /// which discriminates on the concrete `TypeId` and only then
    /// downcasts by reference and clones the typed view. On type mismatch
    /// the dispatch returns [`ViewUpdate::Mismatch`] without `tracing::warn!`; the
    /// caller (reconciler) replaces the element rather than
    /// continuing with stale state.
    ///
    /// # Arguments
    ///
    /// * `new_view` - The new View configuration
    ///
    /// # Returns
    ///
    /// What the update did: [`ViewUpdate::Mismatch`] when the type did not
    /// match (the caller replaces the element), [`ViewUpdate::Unchanged`]
    /// when the view offered is the one the element already holds,
    /// [`ViewUpdate::Equal`] when it compares equal under
    /// [`View::should_skip_rebuild`] (kept as it was), and
    /// [`ViewUpdate::Replaced`] otherwise, with the view held before.
    pub(crate) fn update_view(&mut self, new_view: &dyn View) -> ViewUpdate<V>
    where
        V: View,
    {
        crate::element::dispatch::dispatch_view_update(self, new_view)
    }

    /// Whether `shared` is the allocation the stored view lives in. The
    /// element holds that allocation, so a different view can never be
    /// mistaken for it.
    pub(crate) fn is_taken_from(&self, shared: &Rc<dyn View>) -> bool {
        std::ptr::addr_eq(Rc::as_ptr(&self.view), Rc::as_ptr(shared))
    }

    // ========================================================================
    // Dispatch-internal setters
    //
    // These are `pub(crate)` because `crate::element::dispatch` needs to
    // mutate `ElementCore::view` and `ElementCore::dirty` without
    // ElementCore::update_view's body owning them. A future dispatch
    // function-body rewrite may retire these
    // setters; until then they keep the dispatch module free of
    // direct field access to ElementCore's private state.
    // ========================================================================

    /// Replace the stored view. Used by
    /// [`crate::element::dispatch::dispatch_view_update`] after the
    /// `TypeId`-guarded downcast matches `V`.
    pub(crate) fn replace_view_for_dispatch(&mut self, view: Rc<V>) -> Rc<V> {
        std::mem::replace(&mut self.view, view)
    }

    /// Mark the element as needing rebuild. Used by
    /// [`crate::element::dispatch::dispatch_view_update`] after the
    /// view is replaced.
    pub(crate) fn mark_dirty_for_dispatch(&self) {
        self.state.mark_dirty();
    }

    // Child management lives outside the element. It only PRODUCES its
    // child views (`build_into_views`, on the behavior);
    // [`BuildOwner::build_scope`](crate::owner::BuildOwner) turns them into
    // elements of the slab-resident [`ElementTree`](crate::tree::ElementTree):
    // a first build mounts and builds the subtree depth first, a later one
    // matches the views against the children it has
    // ([`reconcile_children_by_id`](crate::tree::id_reconcile)) and queues
    // those that need a build. No element ever holds a `&mut` into the slab
    // across a second slab mutation.

    // ========================================================================
    // Pipeline Owner (eliminates propagation boilerplate ~15 lines)
    // ========================================================================

    /// Set the [`PipelineCell`] for this element.
    ///
    /// `PipelineCell` is already a concrete, non-generic type, so this no
    /// longer needs the `Arc<dyn Any>` erase-then-downcast dance the `_any`
    /// name used to flag -- it takes the handle directly.
    #[inline]
    pub(crate) fn set_pipeline_owner(&mut self, owner: PipelineCell) {
        self.state.set_pipeline_owner(owner, TypeId::of::<V>());
    }

    // ========================================================================
    // Getters (eliminates trivial getters ~10 lines)
    // ========================================================================

    /// Get the current lifecycle state.
    pub fn lifecycle(&self) -> Lifecycle {
        self.state.lifecycle
    }

    /// Get the depth in the element tree (root = 0), as last stamped by
    /// [`ElementBase::set_depth`](crate::view::ElementBase::set_depth).
    pub fn depth(&self) -> usize {
        usize::try_from(self.state.depth).expect("BUG: a 32-bit depth fits in usize")
    }

    /// Where the mounted view was created; unknown before mount.
    #[must_use]
    pub fn creation_site(&self) -> flui_foundation::CreationSite {
        self.state.site
    }

    /// Records the mounted view's creation site.
    pub(crate) fn set_creation_site(&mut self, site: flui_foundation::CreationSite) {
        self.state.site = site;
    }

    /// Get a reference to the current View.
    pub fn view(&self) -> &V {
        &self.view
    }

    /// The shared allocation the current view lives in: the one the
    /// [`BoxedView`](crate::BoxedView) that offered it holds, so the element
    /// keeps no copy of its own.
    pub(crate) fn shared_view(&self) -> &Rc<V> {
        &self.view
    }

    /// Check if this element should build.
    ///
    /// Returns `true` if dirty and lifecycle allows building.
    pub fn should_build(&self) -> bool {
        self.state.is_dirty() && self.state.lifecycle.can_build()
    }

    /// Check if this element is dirty (needs rebuild).
    pub fn is_dirty(&self) -> bool {
        self.state.is_dirty()
    }

    /// Whether the build this element is owed is its first one.
    pub(crate) fn awaits_first_build(&self) -> bool {
        self.state.awaits_first_build()
    }

    /// Mark this element as needing a rebuild.
    pub(crate) fn mark_dirty(&mut self) {
        self.state.mark_dirty();
    }

    /// Clear the dirty flag.
    ///
    /// Should be called after perform_build completes.
    pub(crate) fn clear_dirty(&mut self) {
        self.state.clear_dirty();
    }

    /// Create a callback that schedules this element's rebuild.
    ///
    /// Used by `AnimatedBehavior` (and any behavior driving rebuilds from a
    /// `Listenable`): the returned callback is registered with the listenable,
    /// so a `notify_listeners` fired between frames (an animation tick) queues
    /// the element on the external build inbox and requests a frame. The drain
    /// in [`BuildOwner::build_scope`](crate::owner::BuildOwner) marks the element
    /// dirty, so the callback holds no reference to the element's own state.
    ///
    /// The `ExternalBuildScheduler` + `self_id` are captured by value, so the
    /// callback is `'static` and needs no access to the owner when it fires. A
    /// callback created before mount (no scheduler / `self_id` yet) is inert:
    /// the element is dirty from creation and builds when it mounts.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let mark_dirty = core.create_mark_dirty_callback(RebuildReason::AnimationTick);
    /// let _subscription = animation.listen(mark_dirty);
    /// ```
    pub fn create_mark_dirty_callback(&self, reason: crate::RebuildReason) -> ListenerCallback {
        self.state.create_mark_dirty_callback(reason)
    }

    /// An owned, `'static` [`crate::RebuildHandle`] for this element.
    ///
    /// Inert until the element is mounted: before `ElementTree::insert` stamps
    /// `self_id` and `on_mount` installs the scheduler there is nothing to
    /// schedule. After mount the handle stays valid for the element's lifetime,
    /// and remains a safe no-op after unmount.
    ///
    /// This is the single source of the out-of-frame rebuild capability;
    /// [`create_mark_dirty_callback`](Self::create_mark_dirty_callback) is a thin
    /// `Listenable`-shaped wrapper over it, so `AnimatedView` and an async
    /// builder ride the same channel.
    #[must_use]
    pub fn rebuild_handle(&self) -> crate::RebuildHandle {
        self.state.rebuild_handle()
    }

    /// Get the [`PipelineCell`], if set.
    ///
    /// `PipelineCell` is a lock-free, closure-scoped handle, not a lock
    /// guard.
    pub fn pipeline_owner(&self) -> Option<&PipelineCell> {
        self.state.pipeline_owner.as_ref()
    }

    // `ElementCore` owns no child graph. Children are slab-resident;
    // traverse them via `tree.get(id).child_ids()` on the single
    // [`ElementTree`](crate::tree::ElementTree).
}

impl<V, A> std::fmt::Debug for ElementCore<V, A>
where
    V: Clone + 'static,
    A: ElementArity,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElementCore")
            .field("view_type", &TypeId::of::<V>())
            .field("lifecycle", &self.state.lifecycle)
            .field("depth", &self.state.depth)
            .field("owed", &self.state.owed.get())
            .field("has_pipeline_owner", &self.state.pipeline_owner.is_some())
            .finish_non_exhaustive()
    }
}
