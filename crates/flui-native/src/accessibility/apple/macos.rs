//! NSAccessibility for macOS, via `accesskit_macos`.
//!
//! Implements [`PlatformAccessibility`] by wrapping
//! [`accesskit_macos::SubclassingAdapter`], which dynamically subclasses the
//! window's content `NSView` to implement the `NSAccessibility` protocol
//! VoiceOver queries. Subclassing is chosen for the same reason as on
//! Windows: it needs no edits to the backend's own view class, keeping the
//! integration additive to the native backend.
//!
//! # The tree's start and end
//!
//! Like UIA, NSAccessibility has no attach/detach session: the activation
//! handler fires the first time any client asks for the tree, and AppKit
//! never says the client left. What macOS does say is whether VoiceOver and
//! Switch Control run (`NSWorkspace`'s `voiceOverEnabled` and
//! `switchControlEnabled`, which the bridge observes by key-value
//! observing). When neither does, the bridge ends the tree: it replaces its
//! adapter with one no client asked yet and deactivates, so the composition
//! root stops building semantics and the next client starts the tree again
//! (`listening`). A client of another kind (Accessibility Inspector, an
//! automation tool) shows in neither: the tree it starts lasts until VoiceOver
//! or Switch Control next stops.
//!
//! # View focus state
//!
//! `WindowAccessibility::focus_changed` is wired from the
//! window's key-status delegate path (`handle_focus_gained` /
//! `handle_focus_lost` in `window.rs`), so VoiceOver's notion of the
//! focused view tracks the key window — load-bearing in any multi-window
//! application. A new adapter starts from the focus last told.
//!
//! # Verification scope
//!
//! The native exit-policy check executes adapter creation and
//! last-window/explicit-quit teardown on macOS. Its native weak references
//! must clear after autorelease-pool drain. `BridgeShared` tests cover retention
//! and dispatch mechanics independently. The rules of a tree's end run on
//! every host in `listening`'s tests
//! (`the_tree_ends_when_no_named_technology_runs_and_starts_again`,
//! `a_tree_is_not_ended_inside_a_call_on_its_adapter` and the rest), and so
//! do the decisions the owner-lane turns act on (`TreeEnd::asks_again`,
//! `again_after_a_panic`, `drop_unless_inside`). A run on a Mac (the parity
//! row "The tree ends when no assistive technology listens") held the
//! key-value observation, the read of `NSWorkspace` on the owner lane and the
//! adapter an end makes, by a tree that ended and started again. No test or
//! run reaches the rest of what only a live AppKit bridge does: the focus a
//! new adapter is made with, the turns that read again or drop an adapter a
//! window let go of inside its activation, and the drop that lapses when the
//! loop stops first. These checks do not certify a VoiceOver client session,
//! tree announcements, or action delivery end to end.

#![expect(
    unsafe_code,
    reason = "calls the operating system directly, which has no safe wrapper"
)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use accesskit::TreeUpdate;
use accesskit_macos::SubclassingAdapter;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSObjectProtocol,
    NSString, ns_string,
};

use super::listening::{
    AdapterSlot, BUSY_RETRY, NamedListeners, PANIC_RETRIES, TreeEnd, again_after_a_panic,
    drop_unless_inside,
};
use crate::accessibility::bridge::{Action, Activation, BridgeShared};
use crate::owner::apple::NativeOwner;
use crate::owner::apple::macos::{exec_after_on_owner, exec_async_on_owner, owner_queue};
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};
use flui_foundation::panic::catch;
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
    platform::PlatformAccessibility,
};

/// NSAccessibility for one window.
pub struct MacosAccessibility {
    shared: Arc<BridgeShared>,
    /// The adapter, which the tree's end replaces. The adapter
    /// needs `&mut` to publish, and the capability is shared behind an `Rc`,
    /// so the mutability lives here rather than in the trait. Its lifetime is
    /// deliberately shorter than the capability's: `detach` (window teardown,
    /// **before** the content view is released) takes it out, and every later
    /// call through a still-live `Rc` clone is a guarded no-op instead of a
    /// dereference of a dead view. A bridge dropped without a `detach` drops
    /// it with its other fields; the adapter keeps the view retained.
    adapter: AdapterSlot<SubclassingAdapter>,
    /// The subclassed content view, which the adapter an end makes subclasses
    /// again. Live until `detach`, after which no adapter is made.
    view: *mut c_void,
    /// The observation of who macOS says listens, removed at `detach`.
    listeners: RefCell<Option<ListenersObservation>>,
}

impl MacosAccessibility {
    /// Subclass `view` (a live `NSView*`) and answer VoiceOver for it, as
    /// the bridge `this` will be; `main` proves the main thread.
    ///
    /// # Safety
    ///
    /// `view` must be a valid, live `NSView` pointer that no adapter
    /// subclasses yet, and it must outlive the returned value's `detach`:
    /// the adapter unhooks its dynamic subclass on drop, which dereferences
    /// the view, and the adapter an end makes subclasses it again. The window
    /// constructor satisfies both: it passes the content view it just
    /// installed, and the window's `Drop` calls
    /// [`detach`](crate::host::WindowAccessibility::detach) before it
    /// releases the view, and keeps the view if that detach fails; the order
    /// the window's fields drop in plays no part.
    #[must_use]
    unsafe fn new(view: *mut c_void, this: Weak<Self>, main: MainThreadMarker) -> Self {
        let shared = Arc::new(BridgeShared::new());
        // SAFETY: the caller hands a live view no adapter subclasses yet
        // (`# Safety` above), and `main` proves the main thread.
        let adapter = unsafe { unasked_adapter(view, &shared, false) };
        Self {
            shared,
            adapter: AdapterSlot::new(adapter),
            view,
            listeners: RefCell::new(Some(ListenersObservation::new(this, main))),
        }
    }

    /// Who macOS says listens may have changed: read it, and end the tree
    /// when neither VoiceOver nor Switch Control runs. On the main thread.
    fn listeners_changed(&self) -> TreeEnd {
        let workspace = NSWorkspace::sharedWorkspace();
        let listeners = NamedListeners {
            voice_over: workspace.isVoiceOverEnabled(),
            switch_control: workspace.isSwitchControlEnabled(),
        };
        let end = self
            .adapter
            .listeners_changed(&self.shared, listeners, |focused| {
                // SAFETY: the slot makes an adapter only before `detach`, while
                // the view is live (see `new`), after the one before it
                // dropped, and on the main thread this bridge lives on.
                unsafe { unasked_adapter(self.view, &self.shared, focused) }
            });
        if end == TreeEnd::Ended {
            tracing::debug!(
                "neither VoiceOver nor Switch Control runs: the window's accessibility tree ended"
            );
        }
        end
    }
}

/// Drop `adapter`, which AppKit's activation is inside, once that call
/// returned: offered on a later turn of the owner lane, and again after
/// [`BUSY_RETRY`] while an activation still runs there, a nested run loop's
/// included (`listening::drop_unless_inside`). A loop that stops first, as
/// the last window's close stops it, lets the offer lapse: the adapter and
/// the view it retains are then released with the process.
fn drop_after_activation(adapter: SubclassingAdapter, shared: Arc<BridgeShared>) {
    /// Offer `adapter` to be dropped after [`BUSY_RETRY`].
    fn offer(adapter: NativeOwner<SubclassingAdapter>, shared: Arc<BridgeShared>) {
        exec_after_on_owner(owner_queue(), BUSY_RETRY, move || {
            if let Some(adapter) = drop_unless_inside(adapter, &shared) {
                offer(adapter, shared);
            }
        });
    }

    // AppKit's activation runs on the main thread, so off it no call is
    // inside the adapter.
    let Some(main) = MainThreadMarker::new() else {
        drop(adapter);
        return;
    };
    offer(NativeOwner::new(adapter, main), shared);
}

/// An adapter over `view` that no client asked yet, for a view whose focus
/// is `focused`.
///
/// # Safety
///
/// `view` must be a valid, live `NSView` pointer that no other adapter
/// subclasses now, and the caller must be on the main thread.
unsafe fn unasked_adapter(
    view: *mut c_void,
    shared: &Arc<BridgeShared>,
    focused: bool,
) -> SubclassingAdapter {
    // SAFETY: `SubclassingAdapter::new` needs a valid, unreleased `NSView`
    // that no adapter subclasses, on the main thread: the caller's contract
    // (`# Safety` above).
    let mut adapter = unsafe {
        SubclassingAdapter::new(
            view,
            Activation(Arc::clone(shared)),
            Action(Arc::clone(shared)),
        )
    };
    // An adapter no client asked only records the focus.
    if let Some(events) = adapter.update_view_focus_state(focused) {
        events.raise();
    }
    adapter
}

impl crate::host::WindowAccessibility for MacosAccessibility {
    /// Unhook and drop the adapter now, on the caller's (main) thread, and
    /// stop observing who listens. This is the deterministic half of
    /// teardown, called by the window's own `Drop` **before** it releases
    /// the window and with it the content view the subclass dereferences on
    /// unhook. A window closed from inside the adapter's activation (the
    /// root's listener) leaves the adapter to [`drop_after_activation`]:
    /// AppKit is inside it, and it keeps the view retained until it drops, or
    /// until the process ends if the loop stops first.
    /// Every later call through a still-live capability `Rc` is a no-op.
    /// Idempotent.
    fn detach(&self) {
        let shared = Arc::clone(&self.shared);
        self.adapter.detach(&self.shared, move |adapter| {
            drop_after_activation(adapter, shared);
        });
        let listeners = self.listeners.borrow_mut().take();
        drop(listeners);
    }

    /// Tell VoiceOver whether the subclassed view is in the key window.
    ///
    /// Called from the window's `windowDidBecomeKey:` /
    /// `windowDidResignKey:` delegate path (`handle_focus_gained` /
    /// `handle_focus_lost`), on the main thread.
    fn focus_changed(&self, focused: bool) {
        self.adapter.set_focused(focused);
        let events = self
            .adapter
            .with(|adapter| adapter.update_view_focus_state(focused))
            .flatten();
        if let Some(events) = events {
            events.raise();
        }
    }

    /// AppKit places the nodes from the subclassed view's own position.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}
}

/// Each AppKit window's content view is subclassed for VoiceOver as the
/// window opens, on the main thread.
impl crate::host::Accessibility<crate::owner::apple::macos::ContentViewRef> for MacosAccessibility {
    fn for_window(
        window: &crate::owner::apple::macos::ContentViewRef,
    ) -> Rc<dyn crate::host::WindowAccessibility> {
        let main = MainThreadMarker::new()
            .expect("BUG: a macOS window makes its accessibility bridge on the main thread");
        let view = window.view.cast::<c_void>();
        // SAFETY: the window makes its part as it opens, on the main thread,
        // after installing `window.view` as its content view; the view lives
        // until the window's own teardown, which detaches the bridge (unhooking
        // the subclass) before it releases the window and then the view.
        Rc::new_cyclic(|this| unsafe { Self::new(view, Weak::clone(this), main) })
    }
}

impl std::fmt::Debug for MacosAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacosAccessibility")
            .field("active", &self.shared.is_active())
            .finish_non_exhaustive()
    }
}

impl PlatformAccessibility for MacosAccessibility {
    fn publish(&self, update: &TreeUpdate) {
        // Inside the activation's own call the adapter's view state is
        // borrowed, and the update is its answer instead
        // (`BridgeShared::publish`).
        let Some(handed) = self.shared.publish(update) else {
            return;
        };
        // AccessKit's contract: `QueuedEvents` are raised OUTSIDE the
        // adapter lock, because NSAccessibility notification handlers can
        // re-enter. A shut-down capability (adapter taken by teardown)
        // drops the update instead — see the `adapter` field doc.
        let events = self
            .adapter
            .with(|adapter| adapter.update_if_active(move || handed.take()))
            .flatten();
        if let Some(events) = events {
            events.raise();
        }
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

    fn route_change_support(&self) -> flui_semantics::platform::RouteChangeSupport {
        Self::ROUTE_CHANGE
    }
}

impl MacosAccessibility {
    /// NSAccessibility tells an application nothing of VoiceOver's cursor
    /// ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    pub(crate) const ASSISTIVE_FOCUS: flui_semantics::platform::AssistiveFocusSupport =
        flui_semantics::platform::AssistiveFocusSupport::Unreported;

    /// NSAccessibility has no notice of a new screen an application raises, so a route
    /// change is spoken as an announcement.
    pub(crate) const ROUTE_CHANGE: flui_semantics::platform::RouteChangeSupport =
        flui_semantics::platform::RouteChangeSupport::Announced;
}

/// The key paths of `NSWorkspace` that say whether VoiceOver and Switch
/// Control run.
fn listener_key_paths() -> [&'static NSString; 2] {
    [
        ns_string!("voiceOverEnabled"),
        ns_string!("switchControlEnabled"),
    ]
}

/// A bridge, reachable from the thread key-value observing tells on and
/// touched on the main thread only.
type BridgeOnMain = Arc<NativeOwner<Weak<MacosAccessibility>>>;

/// A bridge's key-value observation of who macOS says listens, removed when
/// dropped.
struct ListenersObservation {
    observer: Retained<ListenersObserver>,
}

impl ListenersObservation {
    /// Observe both key paths for `bridge`.
    fn new(bridge: Weak<MacosAccessibility>, main: MainThreadMarker) -> Self {
        let observer = ListenersObserver::new(Arc::new(NativeOwner::new(bridge, main)));
        let workspace = NSWorkspace::sharedWorkspace();
        for key_path in listener_key_paths() {
            // SAFETY: `observer` is an `NSObject` that implements
            // `observeValueForKeyPath:ofObject:change:context:`, and it is
            // removed for both key paths before it is released (`Drop`). The
            // context is null: the observer has no other observation.
            unsafe {
                workspace.addObserver_forKeyPath_options_context(
                    &observer,
                    key_path,
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
        }
        Self { observer }
    }
}

impl Drop for ListenersObservation {
    fn drop(&mut self) {
        let workspace = NSWorkspace::sharedWorkspace();
        for key_path in listener_key_paths() {
            // SAFETY: `observer` was added for exactly these key paths in
            // `new`, and this drop removes each once; removing an observation
            // that was never added would raise.
            unsafe { workspace.removeObserver_forKeyPath(&self.observer, key_path) };
        }
    }
}

/// Read who listens on the owner lane, where `bridge` lives, after `delay`,
/// with `panics_left` reads to spare after an end that panicked.
///
/// A busy bridge reads again ([`TreeEnd::asks_again`]). An end that panicked
/// is contained here and read again, a bounded number of times
/// (`listening::again_after_a_panic`): what it left, a bridge that reads
/// active again or a slot with no adapter, the next read sets right.
fn ask_on_owner(bridge: BridgeOnMain, delay: Option<Duration>, panics_left: u32) {
    let turn = move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let Some(live) = bridge.get(main).upgrade() else {
            return;
        };
        let again = match catch(|| live.listeners_changed()) {
            Ok(end) => end.asks_again().map(|delay| (delay, panics_left)),
            Err(panic) => {
                tracing::warn!(
                    panics_left,
                    "the end of the window's accessibility tree panicked; who listens is read again"
                );
                drop(panic);
                again_after_a_panic(panics_left)
            }
        };
        if let Some((delay, left)) = again {
            ask_on_owner(bridge, Some(delay), left);
        }
    };
    match delay {
        Some(delay) => exec_after_on_owner(owner_queue(), delay, turn),
        None => exec_async_on_owner(owner_queue(), turn),
    }
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; the ivars are Rust
    // values the class drops in its `dealloc` (`ContainedIvars`), and they are
    // `Send + Sync`, since key-value observing tells on the thread that
    // changed the value.
    #[unsafe(super(NSObject))]
    #[name = "FLUIAssistiveListenersObserver"]
    #[ivars = ContainedIvars<BridgeOnMain>]
    /// The key-value observer of one bridge's `NSWorkspace` key paths.
    struct ListenersObserver;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for ListenersObserver {}

    impl ListenersObserver {
        /// A key path changed: the bridge reads both on the owner lane, so a
        /// change told on another thread reaches it too, and a bridge inside
        /// a call is not ended under it.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            os_entry(
                "observeValueForKeyPath:ofObject:change:context:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    let bridge: &BridgeOnMain = self.ivars();
                    ask_on_owner(Arc::clone(bridge), None, PANIC_RETRIES);
                },
            );
        }
    }
);

impl ListenersObserver {
    fn new(bridge: BridgeOnMain) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ContainedIvars::new(bridge));
        // SAFETY: `init` is `NSObject`'s designated initializer, sent once to
        // the instance just allocated with its ivars set.
        unsafe { msg_send![super(this), init] }
    }
}
