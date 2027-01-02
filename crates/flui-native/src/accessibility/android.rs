//! TalkBack for Android, via `accesskit_android`'s low-level [`Adapter`]
//! (`docs/gaps.md#no-accessibility-on-mobile-and-the-web`).
//!
//! `FluiView` is FLUI's own view (ADR-0348), so the accessibility delegate it
//! installs (ADR-0255 decision 3) hands the framework a node provider that
//! forwards `createAccessibilityNodeInfo`, `findFocus` and `performAction` to
//! the adapter itself: AccessKit's injecting adapter and its dex are not
//! used. The view reaches the adapter through the accessibility slot of its
//! [`JavaView`], which this bridge fills as the window opens.
//!
//! # Threads
//!
//! The adapter lives on the Java main thread, in a
//! [`ProvidedTree`] made there by the first call that reaches it and pinned
//! to that thread, which every other thread reaches as
//! nothing. The node provider's calls arrive there and are answered at once
//! from the tree the adapter holds. A publish from the owner thread retains
//! a self-contained update and posts the update to the main thread, where
//! it is applied and its events raised. The posts run in order, so the
//! adapter applies the updates in the order the owner published them, and
//! neither thread waits for the other.
//!
//! The adapter is borrowed only on the main thread and never across an
//! event raise: TalkBack answers an event by asking for node info, which
//! re-enters the provider. A call that finds it borrowed anyway is
//! [`Busy`](crate::accessibility::provided_tree::Busy) and answers as a view with no tree.
//!
//! # While a service listens
//!
//! `FluiView` reports whether any accessibility service is enabled
//! (`AccessibilityManager.isEnabled()`, asked as its accessibility-state
//! listener fires, as the view enters the window and as the bridge arrives),
//! which reaches [`ViewAccessibility::services_changed`]. As one is
//! reported, the composition root is told and builds the whole tree, so a
//! service's first question through the node provider finds it; when none
//! is, the adapter drops its tree and the composition root, told on the
//! main thread with nothing borrowed, stops building it, so a publish posts
//! nothing. A question while none is enabled (Assist structure, the autofill
//! framework's compatibility mode, a hover posted before the report) is
//! answered from a placeholder and starts nothing ([`ProvidedTree`]). Touch
//! exploration ending is not a stop: another service (Switch Access, Select
//! to Speak) still reads the tree without it.
//!
//! # Explore by touch
//!
//! Explore by touch reaches the adapter from the native input queue, which
//! NativeActivity takes before any view: the loop offers a finger hovering
//! over the touchscreen to [`JavaView::explore_by_touch`], and the hover is
//! applied on the main thread like a publish (ADR-0255 decision 3). The
//! published adapter keeps where TalkBack's cursor is to itself, so this
//! bridge reports no assistive focus.
//!
//! # The frame around the cursor
//!
//! The framework draws the frame of accessibility focus over what it draws
//! itself, which is nothing in a window whose surface NativeActivity took, so
//! `FluiReaderFrame` shows one in a panel window of its own while a service's
//! cursor is on a node, and each applied update places it again.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use accesskit::TreeUpdate;
use accesskit_android::{Adapter, PlatformAction, QueuedEvents};
use jni::objects::JObject;
use jni::{Env, jni_sig, jni_str};

use crate::accessibility::bridge::BridgeShared;
use crate::accessibility::provided_tree::{AdapterWithHandlers, ProvidedAdapter, ProvidedTree};
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::view::View;
use crate::android_sdk::android::view::accessibility::{
    AccessibilityEvent, AccessibilityNodeInfo, AccessibilityRecord,
};
use crate::android_sdk::java::util::Collection;
use crate::owner::android::ActivityRef;
use crate::owner::android::java_view::{JavaView, ViewAccessibility};
use flui_semantics::platform::{
    AccessibilityActionListener, AccessibilityActivationListener, PlatformAccessibility,
    RouteChange, RouteChangeSupport,
};

impl ProvidedAdapter for Adapter {
    type Events = QueuedEvents;

    fn update_if_active(&mut self, update: TreeUpdate) -> Option<QueuedEvents> {
        Adapter::update_if_active(self, move || update)
    }
}

/// The part of the bridge the Java main thread holds: the adapter, which the
/// view's node provider, the owner's posted updates and the accessibility
/// manager's notice reach.
struct NodeProvider {
    shared: Arc<BridgeShared>,
    /// Made by the first call that reaches it, on the Java main thread, and
    /// bound to that thread: every call into the adapter runs there.
    tree: OnceLock<(std::thread::ThreadId, ProvidedTree<Adapter>)>,
}

impl NodeProvider {
    /// The tree, made on first use. Java main thread; `None` elsewhere.
    fn tree(&self) -> Option<&ProvidedTree<Adapter>> {
        let current = std::thread::current().id();
        let (owner, tree) = self
            .tree
            .get_or_init(|| (current, ProvidedTree::new(Arc::clone(&self.shared))));
        (*owner == current).then_some(tree)
    }

    /// Run `f` with the adapter, or answer `None` when a call on this thread
    /// is already inside it. Java main thread.
    fn with<R>(&self, f: impl FnOnce(&mut AdapterWithHandlers<Adapter>) -> R) -> Option<R> {
        let answer = self.tree()?.with(f);
        if answer.is_err() {
            tracing::warn!(
                target: "flui_native::android",
                "TalkBack re-entered the node provider while a call was inside the adapter"
            );
        }
        answer.ok()
    }

    /// Run `f` with the adapter; then, with the adapter free, raise the
    /// events `f` made. Java main thread.
    fn raising<R>(
        &self,
        env: &mut Env<'_>,
        host: &JObject<'_>,
        f: impl FnOnce(&mut AdapterWithHandlers<Adapter>) -> (Option<QueuedEvents>, R),
    ) -> Option<R> {
        let (events, answer) = self.with(f)?;
        raise(env, host, events);
        Some(answer)
    }

    /// Apply `update`, which an adapter whose tree ended drops. Java main
    /// thread.
    fn apply(&self, env: &mut Env<'_>, host: &JObject<'_>, update: TreeUpdate) {
        let Some(tree) = self.tree() else {
            return;
        };
        let Ok(events) = tree.apply(update) else {
            tracing::warn!(
                target: "flui_native::android",
                "an update reached the adapter while a call was inside it and was dropped"
            );
            return;
        };
        raise(env, host, events);
    }

    /// Hand the adapter one touch-exploration hover. Java main thread.
    fn hover(&self, env: &mut Env<'_>, host: &JObject<'_>, action: i32, x: f32, y: f32) {
        self.raising(env, host, |adapter_with_handlers| {
            let events = adapter_with_handlers.adapter.on_hover_event(
                &mut adapter_with_handlers.activation,
                action,
                x,
                y,
            );
            (events, ())
        });
    }
}

/// Raise `events` against `host`, after the adapter's lock was released.
///
/// The work they report is already done, so a failed raise changes no
/// answer: it is logged, and the exception it left is cleared so the next
/// call on this environment runs.
fn raise(env: &mut Env<'_>, host: &JObject<'_>, events: Option<QueuedEvents>) {
    let Some(events) = events else {
        return;
    };
    if let Err(error) = events.raise(env, host) {
        if env.exception_check() {
            env.exception_describe();
            env.exception_clear();
        }
        tracing::warn!(
            target: "flui_native::android",
            %error,
            "TalkBack's accessibility events were not raised"
        );
    }
}

/// Mark `info`, the node the adapter made, as clickable while it offers a
/// click: the adapter adds the action and leaves the property unset, by which
/// services and test tools that read no action list tell a control from a
/// text.
fn mark_clickable<'local>(
    env: &mut Env<'local>,
    info: JObject<'local>,
) -> jni::errors::Result<JObject<'local>> {
    if !info.is_null() {
        let node = env.as_cast::<AccessibilityNodeInfo<'_>>(&info)?;
        let click = AccessibilityNodeInfo::ACTION_CLICK(env)?;
        if node.get_actions(env)? & click != 0 {
            node.set_clickable(env, true)?;
        }
    }
    Ok(info)
}

/// Raise a window state change from `host`, carrying `name` as its text, as
/// a native screen does when it opens.
fn send_window_state_changed(
    env: &mut Env<'_>,
    host: &JObject<'_>,
    name: Option<&str>,
) -> jni::errors::Result<()> {
    let view = env.as_cast::<View<'_>>(host)?;
    let parent = view.get_parent(env)?;
    // A view detached since the change was posted has no window to tell.
    if parent.is_null() {
        return Ok(());
    }
    let kind = AccessibilityEvent::TYPE_WINDOW_STATE_CHANGED(env)?;
    let event = AccessibilityEvent::obtain(env, kind)?;
    let context = view.get_context(env)?;
    let package = env
        .as_cast::<Context<'_>>(&context)?
        .get_package_name(env)?;
    event.set_package_name(env, &package)?;
    let record = env.as_cast::<AccessibilityRecord<'_>>(&event)?;
    record.set_source(env, host)?;
    if let Some(name) = name {
        let text = record.get_text(env)?;
        let name = env.new_string(name)?;
        env.as_cast::<Collection<'_>>(&text)?.add(env, &name)?;
    }
    parent.request_send_accessibility_event(env, host, &event)?;
    Ok(())
}

impl ViewAccessibility for NodeProvider {
    fn node_info<'local>(
        &self,
        env: &mut Env<'local>,
        host: &JObject<'_>,
        virtual_view_id: i32,
    ) -> jni::errors::Result<JObject<'local>> {
        let info = self
            .with(|adapter_with_handlers| {
                adapter_with_handlers
                    .adapter
                    .create_accessibility_node_info(
                        &mut adapter_with_handlers.activation,
                        env,
                        host,
                        virtual_view_id,
                    )
            })
            .unwrap_or_else(|| Ok(JObject::null()))?;
        mark_clickable(env, info)
    }

    fn find_focus<'local>(
        &self,
        env: &mut Env<'local>,
        host: &JObject<'_>,
        focus_type: i32,
    ) -> jni::errors::Result<JObject<'local>> {
        let info = self
            .with(|adapter_with_handlers| {
                adapter_with_handlers.adapter.find_focus(
                    &mut adapter_with_handlers.activation,
                    env,
                    host,
                    focus_type,
                )
            })
            .unwrap_or_else(|| Ok(JObject::null()))?;
        mark_clickable(env, info)
    }

    fn perform_action(
        &self,
        env: &mut Env<'_>,
        host: &JObject<'_>,
        virtual_view_id: i32,
        action: i32,
        arguments: &JObject<'_>,
    ) -> jni::errors::Result<bool> {
        // The bundle is read before the adapter is taken.
        let Some(action) = PlatformAction::from_java(env, action, arguments)? else {
            return Ok(false);
        };
        // Taken means answered `true`, with the events raised.
        Ok(self
            .raising(env, host, |adapter_with_handlers| {
                let events = adapter_with_handlers.adapter.perform_action(
                    &mut adapter_with_handlers.action,
                    virtual_view_id,
                    &action,
                );
                let taken = events.is_some();
                (events, taken)
            })
            .unwrap_or(false))
    }

    fn services_changed(&self, enabled: bool) {
        if let Some(tree) = self.tree() {
            tree.services_changed(enabled);
        }
    }

    /// TalkBack explores by touch only while a service is reported; the hover
    /// is applied on the Java main thread, after what was posted before it.
    fn explore(self: Arc<Self>, view: &Arc<JavaView>, action: i32, x: f32, y: f32) -> bool {
        if !self.shared.is_active() {
            return false;
        }
        view.post(move |env, view| {
            self.hover(env, view, action, x, y);
            Ok(())
        });
        true
    }
}

/// TalkBack for the window over one `FluiView`.
pub struct AndroidAccessibility {
    shared: Arc<BridgeShared>,
    provider: Arc<NodeProvider>,
    view: Arc<JavaView>,
    /// Set by `detach`: a later publish reaches no view.
    detached: AtomicBool,
}

/// The Activity's window answers TalkBack through its view's node provider,
/// which this fills as the window opens.
impl crate::host::Accessibility<ActivityRef> for AndroidAccessibility {
    fn for_window(window: &ActivityRef) -> Rc<dyn crate::host::WindowAccessibility> {
        let shared = Arc::new(BridgeShared::new());
        let provider = Arc::new(NodeProvider {
            shared: Arc::clone(&shared),
            tree: OnceLock::new(),
        });
        window
            .view
            .provide_accessibility(Arc::clone(&provider) as Arc<dyn ViewAccessibility>);
        Rc::new(Self {
            shared,
            provider,
            view: Arc::clone(&window.view),
            detached: AtomicBool::new(false),
        })
    }
}

impl crate::host::WindowAccessibility for AndroidAccessibility {
    /// The view stops answering through this bridge; a window opened over it
    /// since keeps its own. Idempotent.
    fn detach(&self) {
        if !self.detached.swap(true, Ordering::AcqRel) {
            let provider: Arc<dyn ViewAccessibility> = Arc::clone(&self.provider) as _;
            self.view.withdraw_accessibility(&provider);
        }
    }

    /// Android follows the window's focus itself.
    fn focus_changed(&self, _focused: bool) {}

    /// Android places the nodes from the view's own position.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}
}

impl PlatformAccessibility for AndroidAccessibility {
    fn publish(&self, update: &TreeUpdate) {
        // One published from inside the activation is its answer and goes no
        // further (`BridgeShared::publish`).
        let Some(offered_update) = self.shared.publish(update) else {
            return;
        };
        // An inactive adapter drops what it is handed, so nothing is copied
        // for it or posted.
        if self.detached.load(Ordering::Acquire) || !self.shared.is_active() {
            return;
        }
        let update = offered_update.take();
        let provider = Arc::clone(&self.provider);
        self.view.post(move |env, view| {
            provider.apply(env, view, update);
            // The frame around the screen reader's node follows the tree.
            env.call_method(view, jni_str!("nodesChanged"), jni_sig!("()V"), &[])
                .map(drop)
        });
    }

    fn is_active(&self) -> bool {
        self.shared.is_active()
    }

    fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
        self.shared.set_activation_listener(listener);
    }

    fn set_action_listener(&self, listener: AccessibilityActionListener) {
        self.shared.set_action_listener(listener);
    }

    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        Self::ASSISTIVE_FOCUS
    }

    fn route_change_support(&self) -> RouteChangeSupport {
        Self::ROUTE_CHANGE
    }

    /// Android's notice of a new window state, with the route's name as its
    /// text, which TalkBack reads as the screen it moved to.
    fn route_changed(&self, change: RouteChange) {
        if self.detached.load(Ordering::Acquire) || !self.shared.is_active() {
            return;
        }
        let name = change.name().map(str::to_owned);
        // A failed call leaves the screen unannounced; the view's post logs
        // it and clears the exception it left.
        self.view
            .post(move |env, view| send_window_state_changed(env, view, name.as_deref()));
    }
}

impl AndroidAccessibility {
    /// The published `accesskit_android` tracks TalkBack's cursor but tells
    /// the application nothing of it
    /// ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    pub(crate) const ASSISTIVE_FOCUS: flui_semantics::platform::AssistiveFocusSupport =
        flui_semantics::platform::AssistiveFocusSupport::Unreported;

    /// A route change is a window state change TalkBack reads; a run on a
    /// device has not checked it yet.
    pub(crate) const ROUTE_CHANGE: RouteChangeSupport = RouteChangeSupport::Native;
}

impl std::fmt::Debug for AndroidAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidAccessibility")
            .field("active", &self.shared.is_active())
            .finish_non_exhaustive()
    }
}
