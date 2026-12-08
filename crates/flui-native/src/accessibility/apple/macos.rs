//! NSAccessibility for macOS, via `accesskit_macos`.
//!
//! Implements [`PlatformAccessibility`] by wrapping
//! [`accesskit_macos::SubclassingAdapter`], which dynamically subclasses the
//! window's content `NSView` to implement the `NSAccessibility` protocol
//! VoiceOver queries. Subclassing is chosen for the same reason as on
//! Windows: it needs no edits to the backend's own view class, keeping the
//! integration additive to the native backend.
//!
//! # The activation model differs from AT-SPI
//!
//! Like UIA, NSAccessibility has no attach/detach session: the activation
//! handler fires the first time VoiceOver (or any client) asks for the
//! tree, and nothing ever fires a deactivation. Once asked, semantics
//! assembly stays enabled for the window's lifetime — the platform's shape,
//! not an oversight.
//!
//! # View focus state
//!
//! `WindowAccessibility::focus_changed` is wired from the
//! window's key-status delegate path (`handle_focus_gained` /
//! `handle_focus_lost` in `window.rs`), so VoiceOver's notion of the
//! focused view tracks the key window — load-bearing in any multi-window
//! application.
//!
//! # Verification scope
//!
//! The native exit-policy check executes adapter creation and
//! last-window/explicit-quit teardown on macOS. Its native weak references
//! must clear after autorelease-pool drain. `BridgeShared` tests cover retention
//! and dispatch mechanics independently. These checks do not certify a VoiceOver
//! client session, tree announcements, or action delivery end to end.

#![expect(
    unsafe_code,
    reason = "calls the operating system directly, which has no safe wrapper"
)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::TreeUpdate;
use accesskit_macos::SubclassingAdapter;

use crate::accessibility::bridge::{Action, Activation, BridgeShared};
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
    platform::PlatformAccessibility,
};

/// NSAccessibility for one window.
pub struct MacosAccessibility {
    shared: Arc<BridgeShared>,
    /// The adapter needs `&mut` to publish, and the capability is shared
    /// behind an `Rc`, so the mutability lives here rather than in the
    /// trait. `Option` because the adapter's lifetime is deliberately
    /// shorter than the capability's: `detach` (window teardown,
    /// **before** the content view is released) or [`Drop`] takes it out,
    /// and every later call through a still-live `Rc` clone is a guarded
    /// no-op instead of a dereference of a dead view.
    adapter: RefCell<Option<SubclassingAdapter>>,
}

impl Drop for MacosAccessibility {
    fn drop(&mut self) {
        let adapter = self.adapter.get_mut().take();
        drop(adapter);
    }
}

impl MacosAccessibility {
    /// Subclass `view` (a live `NSView*`) and answer VoiceOver for it.
    ///
    /// # Safety
    ///
    /// `view` must be a valid, live `NSView` pointer, and it must outlive
    /// the returned value — the adapter unhooks its dynamic subclass on
    /// drop, which dereferences the view. The window constructor satisfies
    /// both: it passes the content view it just installed, and the window's
    /// `Drop` calls [`detach`](crate::host::WindowAccessibility::detach)
    /// before it releases the view, and keeps the view if that detach fails;
    /// the order the window's fields drop in plays no part. Must be called on
    /// the main thread (AppKit affinity), which the window constructor also
    /// is.
    #[must_use]
    unsafe fn new(view: *mut std::ffi::c_void) -> Self {
        let shared = Arc::new(BridgeShared::new());
        // SAFETY: forwarded contract — see this function's own `# Safety`.
        let adapter = unsafe {
            SubclassingAdapter::new(
                view,
                Activation(Arc::clone(&shared)),
                Action(Arc::clone(&shared)),
            )
        };

        Self {
            shared,
            adapter: RefCell::new(Some(adapter)),
        }
    }
}

impl crate::host::WindowAccessibility for MacosAccessibility {
    /// Unhook and drop the adapter now, on the caller's (main) thread —
    /// the deterministic half of teardown, called by the window's own
    /// `Drop` **before** it releases the window (and with it the content
    /// view the subclass dereferences on unhook). Every later call through
    /// a still-live capability `Arc` is a no-op. Idempotent.
    fn detach(&self) {
        let adapter = self.adapter.borrow_mut().take();
        drop(adapter);
    }

    /// Tell VoiceOver whether the subclassed view is in the key window.
    ///
    /// Called from the window's `windowDidBecomeKey:` /
    /// `windowDidResignKey:` delegate path (`handle_focus_gained` /
    /// `handle_focus_lost`), on the main thread.
    fn focus_changed(&self, focused: bool) {
        let events = {
            let mut adapter = self.adapter.borrow_mut();
            adapter
                .as_mut()
                .and_then(|adapter| adapter.update_view_focus_state(focused))
        };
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
        // SAFETY: the window makes its part as it opens, on the main thread,
        // after installing `window.view` as its content view; the view lives
        // until the window's own teardown, which detaches the bridge (unhooking
        // the subclass) before it releases the window and then the view.
        Rc::new(unsafe { Self::new(window.view.cast::<std::ffi::c_void>()) })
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
    fn publish(&self, update: TreeUpdate) {
        // Retained when self-contained; inside the activation's own call the
        // adapter's view state is borrowed, and the update is its answer
        // instead (`BridgeShared::publish`).
        let Some(update) = self.shared.publish(update) else {
            return;
        };
        // AccessKit's contract: `QueuedEvents` are raised OUTSIDE the
        // adapter lock, because NSAccessibility notification handlers can
        // re-enter. A shut-down capability (adapter taken by teardown)
        // drops the update instead — see the `adapter` field doc.
        let events = {
            let mut adapter = self.adapter.borrow_mut();
            adapter
                .as_mut()
                .and_then(|adapter| adapter.update_if_active(move || update))
        };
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
