//! Unified Element implementation.
//!
//! This module provides a single generic Element<V, A, B> that replaces
//! StatelessElement, ProxyElement, StatefulElement, and RenderElement.
//!
//! The Element delegates to:
//! - ElementCore<V, A> for common element logic
//! - B: ElementBehavior<V, A> for view-specific build logic

use flui_rendering::parent_data::SliverSlot;
use std::{
    any::{Any, TypeId},
    marker::PhantomData,
};

use flui_foundation::{ElementId, RenderId};

use super::{
    Single, Variable,
    arity::ElementArity,
    behavior::{ElementBehavior, InheritedBehavior, RenderBehavior, StatefulBehavior},
    dispatch::ViewUpdate,
    generic::ElementCore,
};
use crate::{
    element::Lifecycle,
    view::{ElementBase, InheritedView, RenderView, StatefulView, View},
};

// ============================================================================
// Unified Element
// ============================================================================

/// Unified element with behavior-based specialization.
///
/// # Type Parameters
///
/// * `V` - The View type
/// * `A` - The arity (Leaf, Single, Optional, Variable)
/// * `B` - The behavior (Stateless, Proxy, Stateful, Render)
///
/// # Examples
///
/// ```ignore
/// // Stateless element with single child
/// type StatelessElement<V> = Element<V, Single, StatelessBehavior>;
///
/// // Render element with variable children
/// type RenderElement<V> = Element<V, Variable, RenderBehavior<V>>;
/// ```
pub struct Element<V, A, B>
where
    V: Clone + 'static,
    A: ElementArity,
    B: ElementBehavior<V, A>,
{
    /// Generic element core handling all common logic.
    core: ElementCore<V, A>,
    /// Behavior handling view-specific logic.
    behavior: B,
    /// Marker for generic types.
    _phantom: PhantomData<V>,
}

impl<V, A, B> Element<V, A, B>
where
    V: Clone + 'static,
    A: ElementArity,
    B: ElementBehavior<V, A>,
{
    /// Create a new Element with the given view and behavior.
    pub fn new(view: std::rc::Rc<V>, behavior: B) -> Self {
        Self {
            core: ElementCore::new(view),
            behavior,
            _phantom: PhantomData,
        }
    }

    /// Get a reference to the element core.
    pub fn core(&self) -> &ElementCore<V, A> {
        &self.core
    }

    /// Get a mutable reference to the element core.
    pub fn core_mut(&mut self) -> &mut ElementCore<V, A> {
        &mut self.core
    }

    /// Get a reference to the behavior.
    pub fn behavior(&self) -> &B {
        &self.behavior
    }

    /// Get a mutable reference to the behavior.
    pub fn behavior_mut(&mut self) -> &mut B {
        &mut self.behavior
    }
}

impl<V, A, B> std::fmt::Debug for Element<V, A, B>
where
    V: Clone + 'static,
    A: ElementArity,
    B: ElementBehavior<V, A> + std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Use the behavior's kind name so type aliases like `StatelessElement`
        // and `StatefulElement` render with a familiar struct name. The core
        // is flattened into the same struct so `Debug` output keeps the
        // `lifecycle` field accessible at the top level.
        f.debug_struct(self.behavior.debug_kind())
            .field("lifecycle", &self.core.lifecycle())
            .field("depth", &self.core.depth())
            .field("behavior", &self.behavior)
            .finish()
    }
}

// ============================================================================
// ElementBase Implementation
// ============================================================================

// `V: View` is required so `current_key_hash` can forward to
// `View::key()`. Every `Element<V, A, B>` ever boxed as `dyn ElementBase`
// originates from `View::create_element()`, so its `V` is always a
// `View` — the bound exiles no real instantiation, it just makes the
// already-true invariant visible to the type system.
impl<V, A, B> ElementBase for Element<V, A, B>
where
    V: View + Clone + 'static,
    A: ElementArity,
    B: ElementBehavior<V, A>,
{
    // ========================================================================
    // Simple Delegations to ElementCore
    // ========================================================================

    fn view_type_id(&self) -> TypeId {
        TypeId::of::<V>()
    }

    fn view_type_name(&self) -> &'static str {
        core::any::type_name::<V>()
    }

    fn debug_kind(&self) -> &'static str {
        self.behavior.debug_kind()
    }

    fn creation_site(&self) -> flui_foundation::CreationSite {
        self.core.creation_site()
    }

    fn inspect_view(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        View::inspect(self.core.view(), out);
    }

    fn current_key_hash(&self) -> Option<u64> {
        // The View configuration always lives in `ElementCore`; read its
        // key and hash it. `View::key()` returns `None` for keyless
        // views — keyed reconciliation then falls back to positional
        // matching for this child.
        self.core
            .view()
            .key()
            .map(flui_foundation::ViewKey::key_hash)
    }

    fn current_key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        // Expose the underlying `&dyn ViewKey`
        // so the reconciler can do semantic `key_eq` on a hash hit and
        // reject silent collisions across distinct keys with the same
        // `u64`. `core.view().key()` already returns
        // `Option<&dyn ViewKey>` — forward directly.
        self.core.view().key()
    }

    fn set_self_id(&mut self, id: ElementId) {
        // Forward to `ElementCore::set_self_id` so the
        // Variable-arity reconciler stamp can use the real parent id.
        self.core.set_self_id(id);
    }

    fn lifecycle(&self) -> Lifecycle {
        self.core.lifecycle()
    }

    fn depth(&self) -> usize {
        self.core.depth()
    }

    fn set_depth(&mut self, depth: crate::view::ElementDepth) {
        self.core.set_depth(depth.get());
    }

    fn mark_needs_build(&mut self) {
        self.core.mark_dirty();
    }

    fn is_dirty(&self) -> bool {
        self.core.is_dirty()
    }

    fn set_pipeline_owner(&mut self, owner: flui_rendering::pipeline::PipelineCell) {
        self.core.set_pipeline_owner(owner);
    }

    fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell> {
        // Hand the core's `PipelineCell` to the slab `insert` path so it
        // can propagate it to a freshly-inserted child before mount. A
        // cheap `Rc` clone -- no `Arc<dyn Any>` erase-then-downcast needed.
        self.core.pipeline_owner().cloned()
    }

    fn child_render_id(&self) -> Option<RenderId> {
        // A `RenderObjectElement` (`RenderBehavior`) returns its own
        // `render_id` — its children attach their `RenderObject`s under
        // it. Every other behavior returns `None` for `render_id`, so the
        // `or_else` falls through to the pass-through `parent_render_id`
        // this element itself received (the nearest ancestor render
        // object). `ElementTree::insert` reads this for a new child.
        self.behavior
            .render_id()
            .or_else(|| self.core.child_parent_render_id())
    }

    fn set_parent_render_id(&mut self, parent_id: Option<RenderId>) {
        self.core.set_parent_render_id(parent_id);
    }
    fn child_sliver_slot(&self, slot: usize) -> Option<SliverSlot> {
        // Mirrors `child_render_id`'s three cases, in priority order: a
        // sparse host mints the slot (it is also a render element, so this
        // arm must come first); any other render element resets it — its
        // children attach under it, not under the sliver; a component
        // element passes through what it received.
        if self.behavior.hosts_sparse_children() {
            Some(self.behavior.sliver_slot_for_child(slot))
        } else if self.behavior.render_id().is_some() {
            None
        } else {
            self.core.sliver_slot()
        }
    }
    fn set_sliver_slot(&mut self, slot: Option<SliverSlot>) {
        self.core.set_sliver_slot(slot);
    }
    fn sliver_slot(&self) -> Option<SliverSlot> {
        self.core.sliver_slot()
    }
    fn sliver_slot_for_child(&self, logical: usize) -> SliverSlot {
        self.behavior.sliver_slot_for_child(logical)
    }

    fn hosts_sparse_children(&self) -> bool {
        self.behavior.hosts_sparse_children()
    }

    // ========================================================================
    // Inherited-element protocol
    //
    // Delegates to the behavior; only `InheritedBehavior<V>` returns
    // `Some(...)`. Every other behavior keeps the trait-default `None`.
    // ========================================================================

    fn as_inherited(&self) -> Option<&dyn crate::element::InheritedElementAccess> {
        self.behavior.as_inherited_access()
    }

    fn as_inherited_mut(&mut self) -> Option<&mut dyn crate::element::InheritedElementAccess> {
        self.behavior.as_inherited_access_mut()
    }

    fn take_provided_scope_stale(&mut self) -> bool {
        self.behavior.take_provided_scope_stale()
    }

    // ========================================================================
    // Ancestor-finder protocol
    //
    // Both accessors route through the behavior. `view_as_any` is
    // uniform across every behavior — the View configuration always
    // lives in `ElementCore` — so we hand out the core's view directly.
    // `state_as_any` is behavior-specific: only `StatefulBehavior<V>`
    // overrides the default `None`.
    // ========================================================================

    fn view_as_any(&self) -> Option<&dyn Any> {
        Some(self.core.view() as &dyn Any)
    }

    fn state_as_any(&self) -> Option<&dyn Any> {
        self.behavior.state_as_any()
    }

    // ========================================================================
    // RenderObject-finder protocol
    //
    // Routes through the behavior. Only `RenderBehavior<V>` overrides
    // the default `None` — and even then, returns `None` until
    // `on_mount` ran with a `PipelineOwner` in scope. Stateless / Proxy
    // / Inherited / Stateful / Animation behaviors all keep the
    // trait-default `None`.
    // ========================================================================

    fn render_id(&self) -> Option<RenderId> {
        self.behavior.render_id()
    }

    // Routes through the behavior. Only `ParentDataBehavior` overrides the
    // default `None`, surfacing the view's configured parent-data so the
    // `ElementTree` insert/update seam can write it onto the child render node.
    fn parent_data_config(&self) -> Option<Box<dyn flui_rendering::parent_data::ParentData>> {
        self.behavior.parent_data_config(&self.core)
    }

    fn apply_parent_data_config(
        &self,
        parent_data: &mut dyn flui_rendering::parent_data::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        self.behavior
            .apply_parent_data_config(&self.core, parent_data)
    }

    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn rebox_child_parent_data(
        &self,
        pipeline: &mut flui_rendering::pipeline::PipelineOwner,
        child: flui_foundation::RenderId,
    ) -> bool {
        self.behavior
            .rebox_child_parent_data(&self.core, pipeline, child)
    }

    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn parent_data_layout(&self) -> Option<std::alloc::Layout> {
        self.behavior.parent_data_layout()
    }

    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        self.behavior.parent_data_type_id(&self.core)
    }

    fn parent_data_debug_type_name(&self) -> Option<&'static str> {
        self.behavior.parent_data_debug_type_name(&self.core)
    }

    fn parent_data_typical_ancestor_description(&self) -> Option<&'static str> {
        self.behavior
            .parent_data_typical_ancestor_description(&self.core)
    }

    fn parent_data_storage_type_name(&self) -> Option<&'static str> {
        self.behavior.parent_data_storage_type_name(&self.core)
    }

    // ========================================================================
    // Notification handler protocol
    //
    // Routes through the behavior. The trait-default `false` keeps
    // non-listener elements out of the bubble walk. Production
    // listener behaviors (e.g. a future NotificationListener<N> widget)
    // override `ElementBehavior::on_notification` to translate the
    // object-safe `(TypeId, &dyn Any)` shape into the typed
    // `NotifiableElement<N>` callback at the impl site — single dyn
    // boundary at dispatch only.
    // ========================================================================

    fn on_notification(&self, type_id: std::any::TypeId, notification: &dyn Any) -> bool {
        self.behavior.on_notification(type_id, notification)
    }

    // ========================================================================
    // Dependency-change typed-hook dispatch
    //
    // Routes through the behavior. Only `StatefulBehavior<V>` and
    // `AnimatedBehavior<V>` override the default no-op — they forward
    // to `ViewState::did_change_dependencies` on the owned state. Other
    // behaviors (Stateless, Proxy, Inherited, Render) own no state, so
    // the scheduled rebuild alone is the right response.
    // ========================================================================

    fn notify_dependency_change(&mut self, owner: &mut crate::ElementOwner<'_>) {
        self.behavior.did_change_dependencies(&self.core, owner);
    }

    // ========================================================================
    // Lifecycle Methods with Behavior Hooks
    // ========================================================================

    fn update(&mut self, new_view: &dyn View, owner: &mut crate::ElementOwner<'_>) {
        // The previous view goes to `on_view_updated`, for state hooks (e.g.
        // `ViewState::did_update_view`) and `InheritedBehavior`'s dependent
        // notification. An offer of the view the element already holds
        // touches nothing, so there is no behavior to tell.
        match self.core.update_view(new_view) {
            ViewUpdate::Replaced { previous } => {
                self.behavior.on_update(&self.core, owner);
                self.behavior.on_view_updated(&self.core, &previous, owner);
            }
            ViewUpdate::Equal => {
                self.behavior.on_update(&self.core, owner);
                self.behavior
                    .on_view_updated(&self.core, self.core.view(), owner);
            }
            ViewUpdate::Unchanged | ViewUpdate::Mismatch => {}
        }
    }

    fn build_into_views(&mut self, owner: &mut crate::ElementOwner<'_>) -> crate::view::ChildViews {
        self.behavior.build_into_views(&mut self.core, owner)
    }

    fn mount(
        &mut self,
        parent: Option<ElementId>,
        slot: usize,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        self.core
            .set_creation_site(View::creation_site(self.core.view()));
        self.core.mount(parent, slot, owner);
        self.behavior.on_mount(&mut self.core, owner);
    }

    fn unmount(&mut self, owner: &mut crate::ElementOwner<'_>) {
        self.behavior.on_unmount(&mut self.core, owner);
        self.core.unmount(owner);
    }

    fn activate(&mut self, owner: &mut crate::ElementOwner<'_>) {
        self.core.activate();
        self.behavior.on_activate(&mut self.core, owner);
    }

    fn deactivate(&mut self, owner: &mut crate::ElementOwner<'_>) {
        self.behavior.on_deactivate(&mut self.core, owner);
        self.core.deactivate();
    }
}

// ============================================================================
// Convenience Methods for Element<V, Variable, RenderBehavior<V>>
// ============================================================================

// ============================================================================
// StatefulElement-specific methods
// ============================================================================

impl<V> Element<V, Single, StatefulBehavior<V>>
where
    V: StatefulView,
{
    /// The state, once the element's first build has created it.
    pub fn state(&self) -> Option<&V::State> {
        self.behavior.state()
    }

    /// The state, mutably, once the element's first build has created it.
    pub fn state_mut(&mut self) -> Option<&mut V::State> {
        self.behavior.state_mut()
    }
}

// ============================================================================
// InheritedElement-specific methods
// ============================================================================

impl<V> Element<V, Single, InheritedBehavior<V>>
where
    V: InheritedView,
{
    /// Get the provided data.
    pub fn data(&self) -> &V::Data {
        self.behavior.data()
    }

    /// What `dependent` is recorded as reading from this provider (its depth
    /// and the fields it read), if it depends on it.
    #[cfg(any(test, feature = "testing"))]
    pub fn dependent(&self, dependent: ElementId) -> Option<&crate::element::DependentEntry> {
        self.behavior.dependent(dependent)
    }
}

// ============================================================================
// RenderElement-specific methods
// ============================================================================

impl<V> Element<V, Variable, RenderBehavior<V>>
where
    V: RenderView,
    flui_rendering::storage::RenderNode:
        From<Box<dyn flui_rendering::traits::RenderObject<V::Protocol>>>,
{
    /// Get the RenderId of this element's RenderObject.
    pub fn render_id(&self) -> Option<RenderId> {
        self.behavior.render_id()
    }

    /// Set the [`PipelineCell`](flui_rendering::pipeline::PipelineCell) for
    /// this element.
    pub fn set_pipeline_owner(&mut self, owner: flui_rendering::pipeline::PipelineCell) {
        self.core.set_pipeline_owner(owner);
    }
}
