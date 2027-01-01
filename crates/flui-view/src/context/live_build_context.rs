//! The build-time [`BuildContext`]/[`LifecycleContext`] implementation a
//! behavior constructs during [`BuildOwner::build_scope`](crate::owner::BuildOwner):
//! a borrowed view of the live tree and the element's reads, plus the shared
//! [`BuildCapabilities`] it carries.

use std::{
    any::{Any, TypeId},
    rc::Rc,
};

use flui_foundation::{ElementId, RenderId};
use flui_interaction::focus::FocusManager;

use super::build_context::{BuildContext, LifecycleContext};
use crate::{
    element::Notification,
    reactive::{ElementReads, Reactive, ReadScope, ScopeRef},
    tree::ElementTree,
};

/// Look up the nearest value of `type_id` above `reader`, record in the graph's ledger that the
/// reader looked it up and read `fields` of it, and lend the value to `read`. `false` when
/// nothing above publishes the type, which is recorded as a lookup that found no provider, so a
/// later provider above wakes the reader.
///
/// The lookup is an edge from here on (ADR-0549 §1), before the value is lent, so it stands
/// also when `read` panics over the value: the end of the build half decides what a build that
/// did not finish keeps. With `asked`, the fields it holds when `read` returns or unwinds are
/// recorded too.
pub(crate) fn read_inherited(
    tree: &ElementTree,
    reader: ElementId,
    graph: &Reactive,
    type_id: TypeId,
    fields: crate::view::FieldSet,
    asked: Option<&std::cell::Cell<crate::view::FieldSet>>,
    read: &mut dyn FnMut(&dyn Any),
) -> bool {
    let provided = tree
        .enclosing_provider(reader, type_id)
        .and_then(|provider| tree.get(provider))
        .and_then(crate::tree::ElementNode::element_opt)
        .and_then(crate::view::ElementBase::as_inherited)
        .and_then(|accessor| accessor.provided(type_id));
    let Some(provided) = provided else {
        graph.look_up(reader, None, crate::view::FieldSet::NONE);
        return false;
    };
    // An element that publishes several values keeps one field per type: the reader records
    // that field, whatever the caller named.
    let record = |fields| {
        if let Some(source) = provided.source {
            graph.look_up(reader, Some(source), provided.field.unwrap_or(fields));
        }
    };
    record(fields);
    match asked {
        None => read(provided.value),
        Some(asked) => {
            /// Records what the read asked for when it returns or unwinds.
            struct FieldRecorder<'a, F: Fn(crate::view::FieldSet)> {
                asked: &'a std::cell::Cell<crate::view::FieldSet>,
                record: F,
            }
            impl<F: Fn(crate::view::FieldSet)> Drop for FieldRecorder<'_, F> {
                fn drop(&mut self) {
                    let asked = self.asked.get();
                    if !asked.is_empty() {
                        (self.record)(asked);
                    }
                }
            }
            let _asked = FieldRecorder { asked, record };
            read(provided.value);
        }
    }
    true
}

/// Build-time [`BuildContext`] backed by a live, borrowed read view of the
/// real [`ElementTree`].
///
/// Replaces the empty process-shared dummy that made `depend_on` /
/// `find_ancestor_*` / notification dispatch inert in production. The
/// building element is extracted from the slab by value for the duration
/// of its `build()`
/// (see [`ElementNode::element`](crate::tree::ElementNode)), so this can
/// hold a shared `&ElementTree` without aliasing: ancestor walks read every
/// live node, and the in-flight node reads back as a hole via
/// [`element_opt`](crate::tree::ElementNode::element_opt).
///
/// An inherited lookup is an edge of the graph's ledger from the lookup on
/// (ADR-0549 §1). `mark_needs_build` during build is a forbidden no-op.
/// Owner- and presentation-scoped capabilities a `BuildContext` is handed
/// rather than computing or selecting from ambient state.
///
/// They are bundled because every field is minted at the same place
/// (`make_build_ctx`) from the element core and its exact `BuildOwner`;
/// threading them separately would obscure that shared ownership origin.
/// What the owner lends for the whole build pass is borrowed, so a build
/// pays for a handle only when a hook asks for one; what lives in the
/// owner itself or in the element's core, which the build borrows mutably
/// around the context, is a shared handle cloned here.
pub(crate) struct BuildCapabilities<'b> {
    /// The exact focus manager owned by the surrounding build owner.
    pub(crate) focus_manager: &'b Rc<FocusManager>,
    /// The tap regions of the presentation's gesture binding.
    pub(crate) tap_regions: &'b Rc<flui_interaction::pointer::TapRegionRegistry>,
    pub(crate) lifecycle_handle: &'b Option<crate::LifecycleHandle>,
    pub(crate) window_handle: &'b Option<crate::WindowHandle>,
    /// The binding's async task driver.
    pub(crate) async_driver: &'b Option<flui_scheduler::AsyncDriver>,
    /// The binding's post-frame capability.
    pub(crate) post_frame_handle: &'b Option<flui_scheduler::PostFrameHandle>,
    /// The presentation capabilities `LifecycleContext` hands out.
    pub(crate) presentation: &'b crate::owner::PresentationCapabilities,
    /// The host's flush registry; crate-private, for `Persisted`.
    pub(crate) flush_registry: &'b Option<crate::flush_registry::FlushRegistry>,
    /// The UI runtime's fresh-hit-test capability, narrowed from its interaction
    /// dispatch handle.
    pub(crate) hit_test_handle: &'b Option<flui_interaction::pointer::HitTestHandle>,
    /// The render tree this element is mounted in, cloned from its own
    /// `ElementCore` — see `make_build_ctx` for why not from the tree node.
    pub(crate) pipeline_owner: Option<flui_rendering::pipeline::PipelineCell>,
    /// The presentation's keep-alive table, so an item can take a hold on the
    /// lazy sliver child it lives inside from `init_state`.
    pub(crate) keep_alive: &'b crate::owner::KeepAliveHolds,
    /// The presentation's unmount hooks, for `on_unmount` from `init_state`.
    pub(crate) unmount_hooks: &'b crate::owner::UnmountHooks,
    /// The owner's reactive graph with the building element as its reader:
    /// the sink every signal read in this build subscribes through.
    pub(crate) reads: ElementReads<'b>,
}

pub(crate) struct LiveBuildContext<'b> {
    element_id: ElementId,
    depth: usize,
    tree: &'b ElementTree,
    /// Borrowed scheduler for minting a [`crate::RebuildHandle`] on demand in
    /// [`LifecycleContext::rebuild_handle`]. `build` sees this context as a
    /// `BuildContext`, which cannot acquire one, so borrowing avoids an atomic
    /// `Arc` clone/drop on every element build.
    external_scheduler: &'b crate::owner::ExternalBuildScheduler,
    /// What the binding and the element's core handed this context.
    capabilities: BuildCapabilities<'b>,
}

impl<'b> LiveBuildContext<'b> {
    /// Construct a build-time context for `element_id` (at `depth`) over a
    /// borrowed view of `tree`.
    pub(crate) fn new(
        element_id: ElementId,
        depth: usize,
        tree: &'b ElementTree,
        external_scheduler: &'b crate::owner::ExternalBuildScheduler,
        capabilities: BuildCapabilities<'b>,
    ) -> Self {
        Self {
            element_id,
            depth,
            tree,
            external_scheduler,
            capabilities,
        }
    }

    /// Walk strict-ancestors (parent and up), invoking `predicate` on each
    /// live ancestor element. The in-flight node (extracted during build)
    /// is skipped via [`element_opt`](crate::tree::ElementNode::element_opt).
    fn walk_strict_ancestors<R>(
        &self,
        mut predicate: impl FnMut(&dyn crate::view::ElementBase) -> std::ops::ControlFlow<R>,
    ) -> Option<R> {
        let mut current = self.element_id;
        loop {
            let parent_id = self.tree.get(current)?.parent()?;
            if let Some(elem) = self.tree.get(parent_id)?.element_opt()
                && let std::ops::ControlFlow::Break(result) = predicate(elem)
            {
                return Some(result);
            }
            current = parent_id;
        }
    }

    /// Nearest in-scope `InheritedElement` whose view type is `type_id`, in
    /// **O(1)**.
    ///
    /// Reads the building element's own resolved inherited scope
    /// ([`ElementNode::inherited`](crate::tree::ElementNode)) — a node field
    /// that survives the `build_scope` element hole — rather than walking the
    /// ancestor chain. For a non-provider that scope is its parent's set, so
    /// the result is the nearest strict-ancestor provider.
    fn find_inherited_provider(&self, type_id: TypeId) -> Option<ElementId> {
        self.tree.enclosing_provider(self.element_id, type_id)
    }
}

impl super::build_context::sealed::Sealed for LiveBuildContext<'_> {}

/// Every read subscribes the element: this context exists only for the
/// element's build half, whose reads are edges of the graph's ledger. Inside a
/// lifecycle hook's window a signal read records nothing (ADR-0549 §1).
impl ReadScope for LiveBuildContext<'_> {
    fn scope(&self) -> ScopeRef<'_> {
        ScopeRef::new(
            self.capabilities.reads.graph(),
            Some(&self.capabilities.reads),
        )
    }
}

impl BuildContext for LiveBuildContext<'_> {
    fn element_id(&self) -> ElementId {
        self.element_id
    }

    fn depth(&self) -> usize {
        self.depth
    }

    fn mounted(&self) -> bool {
        true
    }

    fn is_building(&self) -> bool {
        true
    }

    fn graph(&self, _: super::build_context::sealed::CrateToken) -> &crate::reactive::Reactive {
        self.capabilities.reads.graph()
    }

    fn depend_on_inherited(&self, type_id: TypeId, callback: &mut dyn FnMut(&dyn Any)) -> bool {
        self.depend_on_inherited_fields(
            super::build_context::sealed::CrateToken::new(),
            type_id,
            crate::view::FieldSet::ALL,
            None,
            callback,
        )
    }

    fn depend_on_inherited_fields(
        &self,
        _token: super::build_context::sealed::CrateToken,
        type_id: TypeId,
        fields: crate::view::FieldSet,
        asked: Option<&std::cell::Cell<crate::view::FieldSet>>,
        callback: &mut dyn FnMut(&dyn Any),
    ) -> bool {
        read_inherited(
            self.tree,
            self.element_id,
            self.capabilities.reads.graph(),
            type_id,
            fields,
            asked,
            callback,
        )
    }

    fn get_inherited(&self, type_id: TypeId, callback: &mut dyn FnMut(&dyn Any)) -> bool {
        let Some(provider_id) = self.find_inherited_provider(type_id) else {
            return false;
        };
        let Some(provided) = self
            .tree
            .get(provider_id)
            .and_then(super::super::tree::ElementNode::element_opt)
            .and_then(crate::view::ElementBase::as_inherited)
            .and_then(|accessor| accessor.provided(type_id))
        else {
            return false;
        };
        callback(provided.value);
        true
    }

    fn find_ancestor_element(&self, type_id: TypeId) -> Option<ElementId> {
        let mut current = self.element_id;
        loop {
            let parent_id = self.tree.get(current)?.parent()?;
            if self
                .tree
                .get(parent_id)?
                .element_opt()
                .is_some_and(|e| e.view_type_id() == type_id)
            {
                return Some(parent_id);
            }
            current = parent_id;
        }
    }

    fn find_ancestor_view(&self, type_id: TypeId, callback: &mut dyn FnMut(&dyn Any)) -> bool {
        self.walk_strict_ancestors::<()>(|elem| {
            if elem.view_type_id() == type_id
                && let Some(view_any) = elem.view_as_any()
            {
                callback(view_any);
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
        .is_some()
    }

    fn find_ancestor_state(&self, type_id: TypeId, callback: &mut dyn FnMut(&dyn Any)) -> bool {
        self.walk_strict_ancestors::<()>(|elem| {
            if let Some(state_any) = elem.state_as_any()
                && (*state_any).type_id() == type_id
            {
                callback(state_any);
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
        .is_some()
    }

    fn find_root_ancestor_state(
        &self,
        type_id: TypeId,
        callback: &mut dyn FnMut(&dyn Any),
    ) -> bool {
        let mut root_most: Option<ElementId> = None;
        let mut current = self.element_id;
        while let Some(node) = self.tree.get(current) {
            let Some(parent_id) = node.parent() else {
                break;
            };
            if self
                .tree
                .get(parent_id)
                .and_then(super::super::tree::ElementNode::element_opt)
                .and_then(crate::view::ElementBase::state_as_any)
                .is_some_and(|s| (*s).type_id() == type_id)
            {
                root_most = Some(parent_id);
            }
            current = parent_id;
        }
        let Some(matched) = root_most else {
            return false;
        };
        let Some(state_any) = self
            .tree
            .get(matched)
            .and_then(super::super::tree::ElementNode::element_opt)
            .and_then(crate::view::ElementBase::state_as_any)
        else {
            return false;
        };
        callback(state_any);
        true
    }

    fn find_render_object(&self) -> Option<RenderId> {
        self.walk_strict_ancestors(|elem| match elem.render_id() {
            Some(id) => std::ops::ControlFlow::Break(id),
            None => std::ops::ControlFlow::Continue(()),
        })
    }

    fn visit_ancestor_elements(&self, visitor: &mut dyn FnMut(ElementId) -> bool) {
        let mut current = self.element_id;
        while let Some(node) = self.tree.get(current) {
            let Some(parent_id) = node.parent() else {
                break;
            };
            if !visitor(parent_id) {
                break;
            }
            current = parent_id;
        }
    }

    fn visit_child_elements(&self, visitor: &mut dyn FnMut(ElementId)) {
        // Forbidden during build: a `LiveBuildContext` is ALWAYS mid-build, and the
        // node's `child_ids` here are the PRE-reconcile list — for an update
        // build they may be removed or reordered moments later.
        debug_assert!(
            !self.is_building(),
            "visit_child_elements cannot be called during build (a LiveBuildContext is always \
             mid-build; its child_ids are the stale pre-reconcile list)"
        );
        if let Some(node) = self.tree.get(self.element_id) {
            for &child_id in node.child_ids() {
                visitor(child_id);
            }
        }
    }

    fn mark_needs_build(&self) {
        tracing::warn!(
            "LiveBuildContext::mark_needs_build called during build — no-op (an element cannot \
             be marked dirty during its own build)"
        );
    }

    fn dispatch_notification(&self, notification: &dyn Notification) {
        let notification_any: &dyn Any = notification;
        let type_id = notification_any.type_id();
        self.walk_strict_ancestors::<()>(|ancestor| {
            if ancestor.on_notification(type_id, notification_any) {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        });
    }
}

impl LifecycleContext for LiveBuildContext<'_> {
    fn rebuild_handle(&self) -> crate::RebuildHandle {
        crate::RebuildHandle::new(self.external_scheduler.clone(), self.element_id)
    }
    fn writer_source(&self) -> crate::WriterSource {
        crate::WriterSource::new(self.capabilities.reads.graph().clone())
    }
    fn build_phase(&self) -> flui_foundation::BuildPhase {
        self.capabilities.reads.graph().build_phase()
    }
    fn async_driver(&self) -> Option<flui_scheduler::AsyncDriver> {
        self.capabilities.async_driver.clone()
    }
    fn post_frame_handle(&self) -> Option<flui_scheduler::PostFrameHandle> {
        self.capabilities.post_frame_handle.clone()
    }
    fn text_input_handle(&self) -> Option<flui_interaction::text_input::TextInputHandle> {
        self.capabilities.presentation.text_input.clone()
    }
    fn capability_erased(
        &self,
        capability: std::any::TypeId,
        name: &'static str,
    ) -> Result<Box<dyn std::any::Any>, flui_platform::Unsupported> {
        let source = self.capabilities.presentation.capabilities.clone();
        acquire_capability(source.as_deref(), capability, name)
    }
    fn announcer(&self) -> Option<flui_semantics::Announcer> {
        self.capabilities.presentation.announcer.clone()
    }
    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        self.capabilities.presentation.assistive_focus
    }
    fn haptics(&self) -> Option<flui_interaction::haptics::HapticsHandle> {
        let handle = self.capabilities.presentation.haptics.clone()?;
        Some(crate::haptics_mode::scoped(self, handle))
    }
    fn drag_and_drop(&self) -> Option<flui_interaction::drag::DragAndDrop> {
        self.capabilities.presentation.drag_and_drop.clone()
    }
    fn texture_registry(&self) -> Option<flui_layer::TextureRegistry> {
        self.capabilities.presentation.textures.clone()
    }
    fn close_guard(&self) -> Option<crate::CloseGuard> {
        self.capabilities.presentation.close_guard.clone()
    }
    fn url_owner(&self) -> Option<crate::__runtime::UrlOwnerSlot> {
        self.capabilities.presentation.url_owner.clone()
    }
    fn flush_registry_in_crate(
        &self,
        _token: super::build_context::sealed::CrateToken,
    ) -> Option<crate::flush_registry::FlushRegistry> {
        self.capabilities.flush_registry.clone()
    }
    fn hit_test_handle(&self) -> Option<flui_interaction::pointer::HitTestHandle> {
        self.capabilities.hit_test_handle.clone()
    }
    fn keep_alive_lease(&self) -> crate::owner::KeepAliveLease {
        // `init_state` runs with a `LiveBuildContext` — the same context type `build`
        // gets — so this must serve a real lease rather than refuse one. The
        // "never from a frame phase" half is a TYPE rule: `build` sees this
        // context only as `&dyn BuildContext`, which has no `keep_alive_lease`,
        // exactly as for `text_input_handle` and `focus_manager`, which are
        // acquired from `init_state` through this same context.
        self.keep_alive_handle().hold()
    }
    fn on_unmount(&self, hook: Box<dyn FnOnce()>) -> crate::UnmountHook {
        self.capabilities
            .unmount_hooks
            .register(self.element_id, hook)
    }
    fn keep_alive_handle(&self) -> crate::owner::KeepAliveHandle {
        self.capabilities.keep_alive.handle(self.element_id)
    }
    fn lifecycle_handle(&self) -> Option<crate::LifecycleHandle> {
        self.capabilities.lifecycle_handle.clone()
    }
    fn window(&self) -> Option<crate::WindowHandle> {
        self.capabilities.window_handle.clone()
    }
    fn windows(&self) -> Option<crate::Windows> {
        self.capabilities.presentation.windows.clone()
    }
    fn focus_manager(&self) -> Rc<FocusManager> {
        Rc::clone(self.capabilities.focus_manager)
    }
    fn tap_regions(&self) -> Rc<flui_interaction::pointer::TapRegionRegistry> {
        Rc::clone(self.capabilities.tap_regions)
    }
    /// Cloned at construction from the element's own `ElementCore`: during
    /// `build_scope` the element is *extracted* from its tree node, so a
    /// `BuildContext` cannot look itself up (`ElementNode::element` panics in that
    /// window). See `make_build_ctx`.
    fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell> {
        self.capabilities.pipeline_owner.clone()
    }
}

/// Resolve a typed capability from the presentation's source, or refuse it by
/// name when the runtime registered none.
pub(crate) fn acquire_capability(
    source: Option<&dyn crate::owner::CapabilitySource>,
    capability: std::any::TypeId,
    name: &'static str,
) -> Result<Box<dyn std::any::Any>, flui_platform::Unsupported> {
    match source {
        Some(source) => source.acquire(capability, name),
        None => Err(flui_platform::Unsupported::named(
            name,
            flui_platform::UnsupportedReason::NotRegistered,
        )),
    }
}
