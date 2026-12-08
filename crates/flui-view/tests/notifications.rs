//! Acceptance + edge-case tests for `BuildContext::dispatch_notification`
//! and the object-safe `ElementBase::on_notification` handler protocol.
//!
//! Dispatch walks the ancestor chain, invokes each listener's typed
//! callback, and stops bubbling when a listener returns `true`.
//!
//! Single `dyn` boundary at dispatch. `Notification` is a marker
//! trait; `ElementBase::on_notification(type_id, &dyn Any) -> bool` is the
//! object-safe handler that lives on every Element. The typed
//! `NotifiableElement<N>` extension wrapper is sugar — internally the
//! dispatcher only walks via the object-safe shape.
//!
//! Tree shape under test: Root[NotificationListener] →
//! NotificationListener[middle] → Recorder. From the recorder's build the test
//! dispatches via `ctx.dispatch_notification(ScrollNotification {..})`.

use std::{
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use flui_foundation::{ElementId, RenderId};
use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::Lifecycle;
use flui_view::testing::{Recorder, Recording};
use flui_view::{
    ElementBase, Notification, RebuildReason, RenderView, View, ViewExt,
    element::NotificationElementBase,
};
use std::cell::RefCell;
use std::rc::Rc;

// ============================================================================
// Custom Notification types under test
// ============================================================================

#[derive(Debug, Clone)]
struct ScrollNotification {
    delta: f64,
}

impl Notification for ScrollNotification {}

// ============================================================================
// Test fixtures
// ============================================================================

/// The render leaf the dispatching recorder builds, so its build chain bottoms out.
#[derive(Clone)]
struct LeafView;

impl RenderView for LeafView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for LeafView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A NotificationListener<N> View that handles notifications of type `N`.
///
/// Owns a typed callback `Fn(&N) -> bool`. The listener's element overrides
/// the object-safe `ElementBase::on_notification(type_id, &dyn Any)` to
/// downcast and invoke the typed callback. This proves the marker
/// `Notification` trait + the object-safe handler protocol round-trip
/// correctly.
struct NotificationListener<N: Notification> {
    on_notification: Arc<dyn Fn(&N) -> bool + Send + Sync>,
    _marker: PhantomData<N>,
}

impl<N: Notification> NotificationListener<N> {
    fn new<F: Fn(&N) -> bool + Send + Sync + 'static>(f: F) -> Self {
        Self {
            on_notification: Arc::new(f),
            _marker: PhantomData,
        }
    }
}

impl<N: Notification> Clone for NotificationListener<N> {
    fn clone(&self) -> Self {
        Self {
            on_notification: Arc::clone(&self.on_notification),
            _marker: PhantomData,
        }
    }
}

impl<N: Notification> View for NotificationListener<N> {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::Notification(Box::new(NotificationListenerElement {
            on_notification: Arc::clone(&self.on_notification),
            depth: 0,
            lifecycle: Lifecycle::Initial,
            _marker: PhantomData,
        }))
    }
}

/// Hand-rolled `ElementBase` impl that overrides `on_notification` to
/// match the marker-trait dispatch protocol. Used only by integration
/// tests — production NotificationListener wiring is out of scope here.
///
/// The element keeps just enough state to participate in the ancestor
/// walk (depth + lifecycle) and to expose its `view_type_id`. Building
/// is a no-op since the tests never trigger `perform_build` on it.
struct NotificationListenerElement<N: Notification> {
    on_notification: Arc<dyn Fn(&N) -> bool + Send + Sync>,
    depth: usize,
    lifecycle: Lifecycle,
    _marker: PhantomData<N>,
}

impl<N: Notification> ElementBase for NotificationListenerElement<N> {
    fn view_type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<NotificationListener<N>>()
    }

    fn lifecycle(&self) -> Lifecycle {
        self.lifecycle
    }

    fn depth(&self) -> usize {
        self.depth
    }

    fn set_depth(&mut self, depth: flui_view::ElementDepth) {
        self.depth = depth.get();
    }

    fn mark_needs_build(&mut self) {}

    fn set_pipeline_owner(&mut self, _owner: flui_rendering::pipeline::PipelineCell) {}

    fn set_parent_render_id(&mut self, _parent_id: Option<RenderId>) {}

    fn update(&mut self, _new_view: &dyn View, _owner: &mut flui_view::ElementOwner<'_>) {}

    fn build_into_views(
        &mut self,
        _owner: &mut flui_view::ElementOwner<'_>,
    ) -> flui_view::ChildViews {
        flui_view::ChildViews::none()
    }

    fn mount(
        &mut self,
        _parent: Option<ElementId>,
        _slot: usize,
        _owner: &mut flui_view::ElementOwner<'_>,
    ) {
        self.lifecycle = Lifecycle::Active;
    }

    fn unmount(&mut self, _owner: &mut flui_view::ElementOwner<'_>) {
        self.lifecycle = Lifecycle::Defunct;
    }

    fn activate(&mut self, _owner: &mut flui_view::ElementOwner<'_>) {
        self.lifecycle = Lifecycle::Active;
    }

    fn deactivate(&mut self, _owner: &mut flui_view::ElementOwner<'_>) {
        self.lifecycle = Lifecycle::Inactive;
    }

    /// Override the object-safe handler protocol: if `type_id` matches
    /// `N`, downcast and dispatch to the typed callback. Otherwise return
    /// `false` so the bubble walks past this listener (it doesn't handle
    /// this notification type).
    ///
    /// The runtime-type check on `N` happens before the listener's callback
    /// is invoked.
    fn on_notification(&self, type_id: std::any::TypeId, notification: &dyn std::any::Any) -> bool {
        if type_id != std::any::TypeId::of::<N>() {
            return false;
        }
        let Some(typed) = notification.downcast_ref::<N>() else {
            return false;
        };
        (self.on_notification)(typed)
    }
}

impl<N: Notification> NotificationElementBase for NotificationListenerElement<N> {}

// ============================================================================
// Helpers
// ============================================================================

fn create_tree_and_owner() -> (Rc<RefCell<ElementTree>>, Rc<RefCell<BuildOwner>>) {
    let tree = Rc::new(RefCell::new(ElementTree::new()));
    let owner = Rc::new(RefCell::new(BuildOwner::new()));
    (tree, owner)
}

// ============================================================================
// Happy path — listener fires and bubble stops on `true` return
// ============================================================================

pub(crate) fn dispatch_notification_calls_handler_and_stops_on_true() {
    // Tree shape: Root[outer-listener] → Inner[middle-listener] → Recorder.
    // The inner listener returns `true`. The outer listener MUST NOT fire.
    // This locks down the "stops on true" semantics.
    let (tree, owner) = create_tree_and_owner();

    let outer_called = Arc::new(AtomicBool::new(false));
    let inner_called = Arc::new(AtomicBool::new(false));
    let received_delta = Arc::new(flui_foundation::sync::CrossThreadLock::new(0.0_f64));

    let outer_listener = {
        let outer_called = Arc::clone(&outer_called);
        NotificationListener::<ScrollNotification>::new(move |_n| {
            outer_called.store(true, Ordering::Release);
            true
        })
    };
    let outer_id = tree.borrow_mut().mount_root(
        &outer_listener.boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let inner_listener = {
        let inner_called = Arc::clone(&inner_called);
        let received_delta = Arc::clone(&received_delta);
        NotificationListener::<ScrollNotification>::new(move |n| {
            inner_called.store(true, Ordering::Release);
            *received_delta.lock() = n.delta;
            true
        })
    };
    let inner_id = tree.borrow_mut().insert(
        &inner_listener.boxed(),
        outer_id,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let dispatcher = Recorder::new(LeafView, &Recording::new()).on_build(|ctx| {
        ctx.dispatch_notification(&ScrollNotification { delta: 42.0 });
    });
    let dispatcher_id = tree.borrow_mut().insert(
        &dispatcher.boxed(),
        inner_id,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(dispatcher_id, 2, RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());

    assert!(
        inner_called.load(Ordering::Acquire),
        "inner (nearest) listener must fire on dispatch"
    );
    assert_eq!(
        *received_delta.lock(),
        42.0,
        "inner listener must receive the typed notification with its data"
    );
    assert!(
        !outer_called.load(Ordering::Acquire),
        "outer listener must NOT fire after inner returns true (bubble stops)"
    );
}

// ============================================================================
// Bubble continues on false — listener returns false, walk reaches root
// ============================================================================

// ============================================================================
// No handler in chain — walk completes cleanly without panic
// ============================================================================

// ============================================================================
// Wrong-type listener — bubble passes through without invoking it
// ============================================================================
