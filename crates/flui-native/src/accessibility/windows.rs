//! UIA accessibility for Windows, via `accesskit_windows`.
//!
//! Implements [`PlatformAccessibility`] by wrapping
//! [`accesskit_windows::SubclassingAdapter`], which subclasses the window
//! procedure to answer `WM_GETOBJECT` — the message UI Automation clients
//! (Narrator, NVDA, JAWS) send to discover a window's accessibility tree.
//! The subclassing variant is chosen deliberately: it needs no edits to the
//! backend's own `window_proc`, so the integration stays additive to a
//! backend this repository can only type-check (see the honesty note below).
//!
//! # The activation model differs from AT-SPI
//!
//! UIA has no attach/detach session: the adapter's activation handler fires
//! the first time any client asks for the tree, and **nothing ever fires a
//! deactivation** — there is no "the screen reader left" signal to stop
//! semantics assembly on. Once a client has asked, assembly stays enabled
//! for the window's lifetime. That is the platform's shape, not an
//! oversight; AT-SPI's explicit deactivation is the outlier.
//!
//! # What executes it
//!
//! A UIA client driving the generated counter on a real window reads this
//! adapter's tree, invokes the button and reads the new count back. That is a
//! manual check on a Windows desktop, not a CI job; CI only type-checks this module. The
//! retention and dispatch rules it relies on are executed on every host via
//! [`BridgeShared`]'s own tests.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::{ActionHandler, ActivationHandler, TreeUpdate};
use accesskit_windows::SubclassingAdapter;
use windows::Win32::Foundation::HWND;

use super::bridge::{Action, Activation, BridgeShared};
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::windows::ModalLoops;
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
    platform::PlatformAccessibility,
};

/// UIA accessibility for one window.
pub struct WindowsAccessibility {
    shared: Arc<BridgeShared>,
    /// The adapter needs `&mut` to publish, and the capability is shared
    /// behind an `Rc`, so the mutability lives here rather than in the
    /// trait. `Option` because the adapter's lifetime is deliberately
    /// shorter than the capability's: `detach` (window teardown)
    /// or [`Drop`] takes it out, and every later call through
    /// a still-live `Rc` clone is a guarded no-op instead of a touch of
    /// torn-down subclass state.
    adapter: RefCell<Option<SubclassingAdapter>>,
}

impl WindowsAccessibility {
    /// Subclass `hwnd` and answer UIA clients for it.
    ///
    /// Must be called on the thread that owns `hwnd` (Win32 subclassing is
    /// thread-affine); the window constructor is that thread. Constructing
    /// with no assistive technology running is inert — the adapter answers
    /// `WM_GETOBJECT` only when a client actually asks.
    #[must_use]
    pub(crate) fn new(hwnd: HWND) -> Self {
        let shared = Arc::new(BridgeShared::new());
        let adapter = SubclassingAdapter::new(
            hwnd,
            AskingAgain(Activation(Arc::clone(&shared))),
            AskingAgain(Action(Arc::clone(&shared))),
        );

        Self {
            shared,
            adapter: RefCell::new(Some(adapter)),
        }
    }
}

/// One of the bridge's AccessKit handlers, which UIA reaches outside FLUI's
/// procedures: on the owner thread it tells the thread's modal loops that the
/// platform's code ran, since the composition root's listener it calls may
/// move a deadline. On another thread (an action UIA delivers there) it tells
/// nothing: what that listener hands the owner wakes it.
struct AskingAgain<H>(H);

impl<H: ActivationHandler> ActivationHandler for AskingAgain<H> {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        os_entry(
            "AccessKit's activation",
            (),
            AfterPanic::Answer(|()| None),
            || {
                let _ask_again = ModalLoops::ask_again_on_this_thread();
                self.0.request_initial_tree()
            },
        )
    }
}

impl<H: ActionHandler> ActionHandler for AskingAgain<H> {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        os_entry(
            "an AccessKit action",
            (),
            AfterPanic::Answer(|()| ()),
            || {
                let _ask_again = ModalLoops::ask_again_on_this_thread();
                self.0.do_action(request);
            },
        );
    }
}

impl crate::host::WindowAccessibility for WindowsAccessibility {
    /// Unhook and drop the adapter now, on the caller's (owner) thread,
    /// called by the window's own `Drop` **before** it destroys the HWND, so
    /// the subclass is removed while the window still exists. Every later call
    /// through a still-live capability `Rc` is a no-op. Idempotent.
    fn detach(&self) {
        let adapter = self.adapter.borrow_mut().take();
        drop(adapter);
    }

    /// The subclassed procedure sees `WM_SETFOCUS` and `WM_KILLFOCUS` itself.
    fn focus_changed(&self, _: bool) {}

    /// UI Automation places the nodes from the window's client area, which it
    /// reads through the HWND.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}

    fn setting_changed(&self) {
        Self::setting_changed(self);
    }
}

/// Each Win32 window subclasses its own procedure for UIA, on the thread
/// that created it, where the table's position makes the bridge.
impl crate::host::Accessibility<crate::owner::windows::WindowRef> for WindowsAccessibility {
    fn for_window(
        window: &crate::owner::windows::WindowRef,
    ) -> Rc<dyn crate::host::WindowAccessibility> {
        Rc::new(Self::new(window.hwnd()))
    }
}

impl std::fmt::Debug for WindowsAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsAccessibility")
            .field("active", &self.shared.is_active())
            .finish_non_exhaustive()
    }
}

impl PlatformAccessibility for WindowsAccessibility {
    fn publish(&self, update: TreeUpdate) {
        if tracing::enabled!(tracing::Level::TRACE) {
            let nodes: Vec<_> = update
                .nodes
                .iter()
                .map(|(id, node)| (id.0, node.role(), node.children().len()))
                .collect();
            tracing::trace!(
                full = update.tree.is_some(),
                focus = update.focus.0,
                ?nodes,
                "publishing an accessibility update"
            );
        }
        // Retained when self-contained; inside the activation's own call the
        // adapter's subclass state is borrowed, and the update is its answer
        // instead ([`BridgeShared::publish`]).
        let Some(update) = self.shared.publish(update) else {
            return;
        };
        // AccessKit's contract: `QueuedEvents` must be raised OUTSIDE any
        // borrow the tree state lives behind, because UIA event handlers can
        // re-enter. Hence the explicit guard drop before `raise`. A
        // shut-down capability (adapter taken by teardown) drops the update
        // instead (see the `adapter` field doc).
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

impl WindowsAccessibility {
    /// Called from `WM_SETTINGCHANGE`: if the bridge is currently active and
    /// Windows reports neither an active screen reader (`SPI_GETSCREENREADER`)
    /// nor any listening UI Automation clients (`UiaClientsAreListening`),
    /// deactivate the bridge so the composition root stops assembling
    /// semantics on every frame.
    pub(crate) fn setting_changed(&self) {
        if !self.shared.is_active() {
            return;
        }
        let (screen_reader, uia_listening) = query_windows_assistive_listening();
        Self::deactivate_if_unheard(&self.shared, screen_reader, uia_listening);
    }

    /// Pure deactivation rule tested independently of live OS state:
    /// deactivate only when both `SPI_GETSCREENREADER` and
    /// `UiaClientsAreListening` report nobody listening.
    pub(crate) fn deactivate_if_unheard(
        shared: &Arc<BridgeShared>,
        screen_reader: bool,
        uia_listening: bool,
    ) {
        if !screen_reader && !uia_listening {
            shared.deactivate();
        }
    }

    /// UI Automation tells an application nothing of the screen reader's cursor
    /// ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    pub(crate) const ASSISTIVE_FOCUS: flui_semantics::platform::AssistiveFocusSupport =
        flui_semantics::platform::AssistiveFocusSupport::Unreported;

    /// UI Automation has no notice of a new screen an application raises, so a route
    /// change is spoken as an announcement.
    pub(crate) const ROUTE_CHANGE: flui_semantics::platform::RouteChangeSupport =
        flui_semantics::platform::RouteChangeSupport::Announced;
}

/// Query Windows for whether a screen reader (`SPI_GETSCREENREADER`) or any
/// UI Automation client (`UiaClientsAreListening`) is currently listening.
#[expect(
    unsafe_code,
    reason = "calls Win32 SystemParametersInfoW and UiaClientsAreListening directly"
)]
fn query_windows_assistive_listening() -> (bool, bool) {
    use windows::Win32::UI::Accessibility::UiaClientsAreListening;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETSCREENREADER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };

    let mut screen_reader: i32 = 0;
    // SAFETY: `screen_reader` is a valid stack `BOOL` (`i32`) out-parameter for
    // `SPI_GETSCREENREADER`; if the query fails, treat it conservatively as
    // active so we do not deactivate spuriously.
    let sr_ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some((&raw mut screen_reader).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let screen_reader_active = sr_ok.is_err() || screen_reader != 0;
    // SAFETY: `UiaClientsAreListening` takes no arguments and returns `BOOL`.
    let uia_listening = unsafe { UiaClientsAreListening() }.as_bool();
    (screen_reader_active, uia_listening)
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;

    use accesskit::{ActionHandler, ActionRequest, ActivationHandler, NodeId, TreeId};

    use super::{Action, Activation, BridgeShared};

    /// AccessKit calls the handlers from its UIA vtable methods, which are
    /// `extern "system"`: a panic of the composition root's listener is
    /// contained by the handler, which answers as if no listener ran.
    /// Red-check: call the listener outside `os_entry` (the panic unwinds
    /// out of the handler, and under UIA aborts the process).
    #[test]
    fn a_panicking_listener_stays_inside_its_handler() {
        let shared = Arc::new(BridgeShared::new());
        shared.set_activation_listener(Arc::new(|_| panic!("activation listener")));
        shared.set_action_listener(Arc::new(|_| panic!("action listener")));

        let contained = catch_unwind(AssertUnwindSafe(|| {
            let initial = Activation(Arc::clone(&shared)).request_initial_tree();
            Action(Arc::clone(&shared)).do_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(1),
                data: None,
            });
            initial
        }));

        let initial = contained.expect("a listener's panic unwound out of its handler");
        assert!(initial.is_none(), "a failed activation answers no tree");
        assert!(
            !shared.is_active(),
            "the root never heard of the activation whose listener failed"
        );
    }

    #[test]
    fn deactivate_if_unheard_stays_active_while_either_signal_is_true() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let shared = Arc::new(BridgeShared::new());
        let events = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&events);
        shared.set_activation_listener(Arc::new(move |active| {
            if active {
                counter.fetch_add(1, Ordering::Relaxed);
            } else {
                counter.fetch_add(10, Ordering::Relaxed);
            }
        }));

        let _ = Activation(Arc::clone(&shared)).request_initial_tree();
        assert!(shared.is_active(), "precondition: activation turns it on");

        super::WindowsAccessibility::deactivate_if_unheard(&shared, true, false);
        assert!(
            shared.is_active(),
            "active screen reader keeps the bridge active"
        );

        super::WindowsAccessibility::deactivate_if_unheard(&shared, false, true);
        assert!(
            shared.is_active(),
            "listening UIA client keeps the bridge active"
        );

        super::WindowsAccessibility::deactivate_if_unheard(&shared, false, false);
        assert!(
            !shared.is_active(),
            "bridge deactivates once neither screen reader nor UIA client listens"
        );
        assert_eq!(
            events.load(Ordering::Relaxed),
            11,
            "listener observes one activation (+1) and one deactivation (+10)"
        );
    }
}
