//! UIA accessibility for Windows, via `accesskit_windows`.
//!
//! - [`WindowsAccessibility`]: one window's bridge, which implements
//!   [`PlatformAccessibility`] over an [`accesskit_windows::Adapter`];
//! - [`UiaWindows`]: the bridges' hook on FLUI's window class, which hands a
//!   bridge the messages its adapter follows: `WM_GETOBJECT`, by which a UI
//!   Automation client (Narrator, NVDA, JAWS) asks for a window's tree, the
//!   window's focus, and the setting changes that tell whether anyone still
//!   listens.
//!
//! FLUI owns the window class, so the adapter needs no subclass of the
//! window's procedure (`accesskit_windows::SubclassingAdapter`). A subclass
//! goes on a window that was never shown and stays for the window's life,
//! and the adapter in it, once asked, never asks its activation handler
//! again: a tree that ended could not start a second time.
//!
//! # When a tree starts and ends
//!
//! UIA has no attach or detach session. The adapter asks its activation
//! handler for a tree the first time a client sends `WM_GETOBJECT`, and
//! nothing says that the client left. A screen reader that starts or stops
//! sets `SPI_SETSCREENREADER`, which every window hears as
//! `WM_SETTINGCHANGE`; when Windows then reports neither a screen reader nor
//! a listening UIA client, the bridge ends its tree and takes a new adapter
//! that was not asked yet ([`WindowsAccessibility::listeners_changed`]). The
//! next client's question starts the tree again.
//!
//! # What executes it
//!
//! A UIA client driving the generated counter on a real window reads this
//! adapter's tree, invokes the button and reads the new count back. That is a
//! manual check on a Windows desktop, not a CI job. The retention and
//! dispatch rules it relies on are executed on every host via
//! [`BridgeShared`]'s own tests.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::{ActionHandler, TreeUpdate};
use accesskit_windows::{Adapter, QueuedEvents};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_GETOBJECT,
    WM_NCDESTROY,
};

use super::bridge::{Action, Activation, BridgeShared};
use crate::host::WindowAccessibility;
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::windows::{
    ModalLoops, WindowBridges, WindowMessages, WindowRef, WindowStep, WindowTable,
};
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
    platform::PlatformAccessibility,
};

/// The bridge of each window of FLUI's class on a thread, and the class's
/// hook that hands each its messages. A bridge is made as its window opens
/// and forgotten as the window is destroyed.
#[derive(Debug, Default)]
pub(crate) struct UiaWindows {
    windows: WindowTable<Rc<WindowsAccessibility>>,
}

impl UiaWindows {
    /// The bridge of `window`, cloned out so that no borrow is held while UI
    /// Automation or the composition root's listeners run.
    fn bridge_of(&self, window: WindowRef) -> Option<Rc<WindowsAccessibility>> {
        self.windows.read(window, Rc::clone)
    }

    /// The bridge of the window `hwnd` names.
    fn bridge_by_handle(&self, hwnd: HWND) -> Option<Rc<WindowsAccessibility>> {
        self.bridge_of(self.windows.window_of(hwnd)?)
    }

    /// Detach a bridge the table handed out, with no borrow held.
    fn retire(taken: Option<(WindowRef, Rc<WindowsAccessibility>)>) {
        if let Some((_, bridge)) = taken {
            bridge.detach();
        }
    }
}

impl WindowBridges for UiaWindows {
    fn open(&self, window: WindowRef) -> Rc<dyn WindowAccessibility> {
        let bridge = Rc::new(WindowsAccessibility::new(window.hwnd()));
        let replaced = self.windows.put(window, Rc::clone(&bridge));
        Self::retire(replaced.map(|bridge| (window, bridge)));
        bridge
    }
}

#[expect(
    unsafe_code,
    reason = "the window class's hook trait declares its message entry `unsafe`"
)]
impl WindowMessages for UiaWindows {
    /// The bridge follows the keyboard, and a screen reader that starts or
    /// stops changes a system setting.
    fn step(&self, window: WindowRef, step: WindowStep) {
        match step {
            WindowStep::SettingChanged => {
                if let Some(bridge) = self.bridge_of(window) {
                    bridge.setting_changed();
                }
            }
            WindowStep::FocusGained | WindowStep::FocusLost => {
                if let Some(bridge) = self.bridge_of(window) {
                    bridge.set_focused(step == WindowStep::FocusGained);
                }
            }
            WindowStep::Rescaled
            | WindowStep::ScaleApplied
            | WindowStep::Resized(_)
            | WindowStep::Minimized
            | WindowStep::Painting
            | WindowStep::SizeMoveStarted
            | WindowStep::SizeMoveEnded
            | WindowStep::Session(_)
            | WindowStep::PointerLocked(_)
            | WindowStep::PlacementChanged
            | WindowStep::PopupOpened(_)
            | WindowStep::PopupHidden(_)
            | WindowStep::Closed => {}
        }
    }

    fn destroyed(&self, window: WindowRef) {
        Self::retire(self.windows.take(window.identity()));
    }

    fn answers(&self, msg: u32, _wparam: WPARAM) -> bool {
        msg == WM_GETOBJECT
    }

    /// Answers a client's question for the tree; one for another object of
    /// the window (its caption, its scroll bars) is the default procedure's.
    /// A menu or a size-and-move loop is heard, not answered: it takes the
    /// keyboard from the window's content without a word of the focus, so the
    /// tree has none while one runs.
    unsafe fn message(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        match msg {
            WM_GETOBJECT => return self.bridge_by_handle(hwnd)?.answer(wparam, lparam),
            WM_ENTERMENULOOP | WM_ENTERSIZEMOVE => {
                if let Some(bridge) = self.bridge_by_handle(hwnd) {
                    bridge.set_in_loop(true);
                }
            }
            WM_EXITMENULOOP | WM_EXITSIZEMOVE => {
                if let Some(bridge) = self.bridge_by_handle(hwnd) {
                    bridge.set_in_loop(false);
                }
            }
            WM_NCDESTROY => Self::retire(self.windows.take_handle(hwnd)),
            _ => {}
        }
        None
    }
}

/// UIA accessibility for one window.
pub struct WindowsAccessibility {
    shared: Arc<BridgeShared>,
    hwnd: HWND,
    /// Whether the window has the keyboard, as it last told.
    focused: Cell<bool>,
    /// Whether a menu or a size-and-move loop runs, which takes the keyboard
    /// from the window's content.
    in_loop: Cell<bool>,
    /// The adapter, taken out for each call on it and put back after. The
    /// call that asks for the first tree runs the composition root's
    /// listener, and whatever that listener does to the window meanwhile
    /// finds no adapter and does nothing to it.
    adapter: Cell<Option<Adapter>>,
    /// The window let go of the bridge: the adapter is not put back, and
    /// every later call through a still-live `Rc` clone does nothing.
    detached: Cell<bool>,
}

impl WindowsAccessibility {
    /// The bridge of the window `hwnd` names, which no client asked yet. The
    /// adapter does nothing until its first `WM_GETOBJECT`.
    fn new(hwnd: HWND) -> Self {
        Self::over(Arc::new(BridgeShared::new()), hwnd)
    }

    /// The bridge of the window `hwnd` names over the shared state `shared`.
    pub(crate) fn over(shared: Arc<BridgeShared>, hwnd: HWND) -> Self {
        let adapter = Self::unasked_adapter(&shared, hwnd, false);
        Self {
            shared,
            hwnd,
            focused: Cell::new(false),
            in_loop: Cell::new(false),
            adapter: Cell::new(Some(adapter)),
            detached: Cell::new(false),
        }
    }

    /// An adapter no client asked yet, for a window whose focus is `focused`.
    fn unasked_adapter(shared: &Arc<BridgeShared>, hwnd: HWND, focused: bool) -> Adapter {
        Adapter::new(hwnd, focused, AskingAgain(Action(Arc::clone(shared))))
    }

    /// Answer a client's `WM_GETOBJECT`, asking the composition root for the
    /// tree when none runs. `None` for a question that is not about the tree,
    /// and for one asked from inside the activation, whose tree is not made
    /// yet: the default procedure answers those.
    fn answer(&self, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        // Converted with the adapter back in place: UIA may send another
        // `WM_GETOBJECT` from inside the conversion.
        self.ask(wparam, lparam).map(Into::into)
    }

    /// The adapter's answer to a `WM_GETOBJECT`, not yet handed to UIA.
    fn ask(&self, wparam: WPARAM, lparam: LPARAM) -> Option<impl Into<LRESULT> + use<>> {
        let focused = self.content_has_keyboard();
        let mut adapter = self.adapter.take()?;
        let answer =
            adapter.handle_wm_getobject(wparam, lparam, &mut Activation(Arc::clone(&self.shared)));
        self.put_back(adapter);
        // The listener may have moved the focus while the adapter was out.
        if self.content_has_keyboard() != focused {
            self.publish_focus();
        }
        answer
    }

    /// Put the adapter back after a call on it, unless the window let go of
    /// the bridge during the call.
    fn put_back(&self, adapter: Adapter) {
        if !self.detached.get() {
            self.adapter.set(Some(adapter));
        }
    }

    /// The window took or lost the keyboard.
    fn set_focused(&self, focused: bool) {
        self.focused.set(focused);
        self.publish_focus();
    }

    /// A menu or a size-and-move loop started or ended.
    fn set_in_loop(&self, in_loop: bool) {
        self.in_loop.set(in_loop);
        self.publish_focus();
    }

    /// Whether what the window shows has the keyboard: what a new adapter
    /// starts from.
    fn content_has_keyboard(&self) -> bool {
        self.focused.get() && !self.in_loop.get()
    }

    /// Tell the adapter whether the tree has the focus; while it asks for its
    /// first tree, [`Self::ask`] tells it afterwards.
    fn publish_focus(&self) {
        let focused = self.content_has_keyboard();
        self.with_adapter(|adapter| adapter.update_window_focus_state(focused));
    }

    /// Run `change` on the adapter, unless it is taken out, and raise the
    /// events the change queued.
    ///
    /// The adapter is put back before raising events (and on unwind via a
    /// drop guard) so a panic never permanently drops the UIA adapter while
    /// `is_active()` stays `true`.
    fn with_adapter(&self, change: impl FnOnce(&mut Adapter) -> Option<QueuedEvents>) {
        let Some(adapter) = self.adapter.take() else {
            return;
        };
        let mut guard = std::mem::DropGuard::new(adapter, |adapter| self.put_back(adapter));
        let events = change(&mut guard);
        drop(guard);
        if let Some(events) = events {
            events.raise();
        }
    }

    /// A system setting changed: while a tree runs, ask Windows who still
    /// listens to it.
    fn setting_changed(&self) {
        if self.shared.is_active() {
            let (screen_reader, uia_client) = query_windows_assistive_listening();
            self.listeners_changed(screen_reader, uia_client);
        }
    }

    /// Windows reports whether a screen reader runs (`SPI_GETSCREENREADER`)
    /// and whether a UIA client listens (`UiaClientsAreListening`): with
    /// neither, end the tree, so the composition root stops assembling
    /// semantics every frame.
    ///
    /// The adapter is replaced by one that was not asked yet before the
    /// composition root is told. The old one never asks for a tree again,
    /// and the next client would read the last one it held, never updated. A
    /// root whose listener panics then still leaves a bridge that answers
    /// the next client.
    pub(crate) fn listeners_changed(&self, screen_reader: bool, uia_client: bool) {
        if screen_reader || uia_client {
            return;
        }
        let Some(ended) = self.adapter.take() else {
            // Detached, or a client is asking for the tree at this moment.
            return;
        };
        self.put_back(Self::unasked_adapter(
            &self.shared,
            self.hwnd,
            self.content_has_keyboard(),
        ));
        drop(ended);
        self.shared.deactivate();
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

/// The bridge's action handler, which UIA calls outside FLUI's procedures: on
/// the owner thread it tells the thread's modal loops that the platform's
/// code ran, since the composition root's listener it calls may move a
/// deadline. On another thread (an action UIA delivers there) it tells
/// nothing: what that listener hands the owner wakes it.
struct AskingAgain<H>(H);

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

impl WindowAccessibility for WindowsAccessibility {
    /// Drop the adapter, called by the window's own `Drop` before it destroys
    /// the HWND and by the class's hook as the HWND is destroyed.
    fn detach(&self) {
        self.detached.set(true);
        drop(self.adapter.take());
    }

    /// The class's hook hears the window's focus itself ([`UiaWindows`]).
    fn focus_changed(&self, _: bool) {}

    /// UI Automation places the nodes from the window's client area, which it
    /// reads through the HWND.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}
}

/// Each window of FLUI's class has the bridge the class's hook keeps for it.
/// A thread whose storage is torn down has no class: a window opened there
/// gets a bridge no message reaches.
impl crate::host::Accessibility<WindowRef> for WindowsAccessibility {
    fn for_window(window: &WindowRef) -> Rc<dyn WindowAccessibility> {
        match crate::owner::windows::window_bridges() {
            Some(bridges) => bridges.open(*window),
            None => Rc::new(Self::new(window.hwnd())),
        }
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
    fn publish(&self, update: &TreeUpdate) {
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
        // Inside the activation's own call the adapter is taken out, and the
        // update is its answer instead ([`BridgeShared::publish`]).
        if let Some(offered_update) = self.shared.publish(update) {
            self.with_adapter(|adapter| adapter.update_if_active(move || offered_update.take()));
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
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;

    use accesskit::{ActionHandler, ActionRequest, ActivationHandler, NodeId, TreeId};

    use flui_foundation::sync::CrossThreadMutex;
    use flui_semantics::platform::PlatformAccessibility;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Accessibility::UiaRootObjectId;
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_EXITMENULOOP, WM_EXITSIZEMOVE,
    };

    use super::{Action, Activation, BridgeShared, UiaWindows, WindowsAccessibility};
    use crate::host::WindowAccessibility;
    use crate::owner::windows::{
        WindowBridges as _, WindowIdentity, WindowMessages as _, WindowRef, WindowStep,
    };

    /// AccessKit calls the handlers from its UIA vtable methods, which are
    /// `extern "system"`: a panic of the composition root's listener is
    /// contained by the handler, which answers as if no listener ran.
    /// Red-check: call the listener outside `os_entry` (the panic unwinds
    /// out of the handler, and under UIA aborts the process).
    /// ```diff windows
    /// src/accessibility/bridge.rs
    ///      fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
    /// +        self.0.notify_activation(true);
    /// ```
    #[test]
    fn a_panicking_listener_stays_inside_its_handler() {
        let shared = Arc::new(BridgeShared::new());
        shared.set_activation_listener(Arc::new(|_| panic!("activation listener")));
        shared.set_action_listener(Arc::new(|_| panic!("action listener")));

        let contained = flui_foundation::panic::catch(|| {
            let initial = Activation(Arc::clone(&shared)).request_initial_tree();
            Action(Arc::clone(&shared)).do_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(1),
                data: None,
            });
            initial
        });

        let initial = contained.expect("a listener's panic unwound out of its handler");
        assert!(initial.is_none(), "a failed activation answers no tree");
        assert!(
            !shared.is_active(),
            "the root never heard of the activation whose listener failed"
        );
    }

    /// The bridge of no window, with what its composition root was told and
    /// whether the bridge answers a client's question.
    fn bridge() -> (WindowsAccessibility, Arc<CrossThreadMutex<Vec<bool>>>) {
        let bridge = WindowsAccessibility::new(HWND::default());
        let told = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&told);
        bridge.set_activation_listener(Arc::new(move |active| log.lock().push(active)));
        (bridge, told)
    }

    /// A client asks for the tree, as its `WM_GETOBJECT` does.
    fn asks_for_the_tree(bridge: &WindowsAccessibility) -> bool {
        bridge
            .ask(WPARAM(0), LPARAM(UiaRootObjectId as isize))
            .is_some()
    }

    #[test]
    fn a_tree_runs_while_a_screen_reader_or_a_client_listens() {
        let (bridge, told) = bridge();
        assert!(asks_for_the_tree(&bridge));
        for (screen_reader, uia_client) in [(true, false), (false, true), (true, true)] {
            bridge.listeners_changed(screen_reader, uia_client);
            assert!(
                bridge.is_active(),
                "screen reader {screen_reader}, UIA client {uia_client}"
            );
        }
        bridge.listeners_changed(false, false);
        assert!(!bridge.is_active(), "nobody listens");
        assert_eq!(*told.lock(), [true, false]);
    }

    /// A screen reader started again after the tree ended gets a tree that
    /// is kept up to date: the composition root is asked for it as on the
    /// first question. Red-check: keep the asked adapter in
    /// `listeners_changed`, which answers its last tree and asks nobody.
    /// ```diff windows
    /// src/accessibility/windows.rs
    /// -        self.put_back(Self::unasked_adapter(
    /// -            &self.shared,
    /// -            self.hwnd,
    /// -            self.content_has_keyboard(),
    /// -        ));
    /// -        drop(ended);
    /// +        self.put_back(ended);
    /// ```
    #[test]
    fn a_client_that_asks_after_the_tree_ended_starts_it_again() {
        let (bridge, told) = bridge();
        for round in 1..=2 {
            assert!(asks_for_the_tree(&bridge), "round {round}: an answer");
            assert!(bridge.is_active(), "round {round}: the tree runs");
            bridge.listeners_changed(false, false);
            assert!(!bridge.is_active(), "round {round}: the tree ended");
        }
        assert_eq!(*told.lock(), [true, false, true, false]);
    }

    /// Red-check: have a loop's end give the focus back whatever the window
    /// told meanwhile. The tree then has a focus the window lost, and the
    /// client hears nothing when the window takes it again.
    /// ```diff windows
    /// src/accessibility/windows.rs
    ///          self.in_loop.set(in_loop);
    /// +        if !in_loop {
    /// +            self.focused.set(true);
    /// +        }
    /// ```
    #[test]
    fn the_tree_has_the_focus_while_no_loop_takes_the_keyboard_from_it() {
        let (bridge, _) = bridge();
        let mut told = Vec::new();
        let mut tell = |change: &dyn Fn()| {
            change();
            told.push(bridge.content_has_keyboard());
        };
        tell(&|| bridge.set_focused(true));
        tell(&|| bridge.set_in_loop(true));
        tell(&|| bridge.set_in_loop(false));
        assert_eq!(told, [true, false, true], "a menu opened and closed");

        let mut told = Vec::new();
        let mut tell = |change: &dyn Fn()| {
            change();
            told.push(bridge.content_has_keyboard());
        };
        tell(&|| bridge.set_in_loop(true));
        tell(&|| bridge.set_focused(false));
        tell(&|| bridge.set_in_loop(false));
        tell(&|| bridge.set_focused(true));
        assert_eq!(
            told,
            [false, false, false, true],
            "the user left while it was open, and came back"
        );
    }

    /// What the class tells of a window moves the focus of that window's tree:
    /// the keyboard, and the loops that take it without a word of it.
    /// Red-check: leave `WM_ENTERSIZEMOVE` out of the hook.
    /// ```diff windows
    /// src/accessibility/windows.rs
    /// -            WM_ENTERMENULOOP | WM_ENTERSIZEMOVE => {
    /// +            WM_ENTERMENULOOP => {
    /// ```
    #[test]
    #[expect(
        unsafe_code,
        reason = "the window class's hook trait declares its message entry `unsafe`"
    )]
    fn a_window_that_has_the_keyboard_gives_its_tree_the_focus() {
        let hook = UiaWindows::default();
        let source = AtomicU64::new(1);
        let open = |handle: usize| {
            let (identity, ()) = WindowIdentity::admit(&source, || ());
            let window = WindowRef::new(HWND(std::ptr::without_provenance_mut(handle)), identity);
            let _ = hook.open(window);
            window
        };
        let (window, other) = (open(0x10), open(0x20));
        let has = |window| {
            let bridge = hook.bridge_of(window).expect("the window's bridge");
            bridge.content_has_keyboard()
        };
        assert!(!has(window), "a window that opens has not told of it");
        hook.step(window, WindowStep::FocusGained);
        assert!(has(window) && !has(other), "the window it is told of alone");
        for (starts, ends) in [
            (WM_ENTERMENULOOP, WM_EXITMENULOOP),
            (WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE),
        ] {
            for (message, expected) in [(starts, false), (ends, true)] {
                // SAFETY: the messages carry no pointer, and the hook reads no
                // window for them.
                let answer = unsafe { hook.message(window.hwnd(), message, WPARAM(0), LPARAM(0)) };
                assert_eq!(answer, None, "{message:#x} is heard, not answered");
                assert_eq!(has(window), expected, "{message:#x}");
            }
        }
        hook.step(window, WindowStep::FocusLost);
        assert!(!has(window));
    }

    /// The composition root's listener may close the window it is told about:
    /// the bridge lets go of the adapter once the adapter's call returns, and
    /// a later question finds none.
    #[test]
    fn a_bridge_detached_inside_the_activation_answers_nothing_after_it() {
        thread_local! {
            static CLOSING: RefCell<Weak<WindowsAccessibility>> = const { RefCell::new(Weak::new()) };
        }
        let bridge = Rc::new(WindowsAccessibility::new(HWND::default()));
        CLOSING.set(Rc::downgrade(&bridge));
        bridge.set_activation_listener(Arc::new(|_| {
            CLOSING
                .with_borrow(Weak::upgrade)
                .expect("the bridge under test")
                .detach();
        }));
        assert!(
            asks_for_the_tree(&bridge),
            "the question the listener ran in"
        );
        assert!(
            !asks_for_the_tree(&bridge),
            "the window let go of the bridge"
        );
    }
}
