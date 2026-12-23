//! The Win32 input: the input messages of FLUI's window class (the mouse and
//! its buttons and wheel, the pointer messages, the keyboard and its
//! characters, the keyboard layout), their decoding (`raw`) and the precision
//! touchpad (`direct_manipulation`).
//!
//! `InputWindows` is the input's hook on the class, which the Windows host
//! registers beside the window's own: it answers the input messages and the
//! precision touchpad's hit test and pacing timer, and keeps each window's
//! input (`InputWindow`: its message clock, pointer registry, touchpad
//! viewport, hover, modifiers and the keys a keystroke leaves behind) in
//! itself, keyed by the window's identity, from the class's announcement of
//! the window to its destruction. The steps of the window's own procedure the
//! input follows (its size, focus, paint and DPI, the modal size-and-move
//! loop, a setting change) reach it as the class's steps
//! (`WindowMessages::step`). What the window, drag and drop and haptics read
//! of a window's input it answers read-only (`WindowInputs`).

// The FFI half calls Win32 directly: `unsafe` is expected on Windows only,
// where it is compiled; the pure halves forbid it.
#![cfg_attr(
    windows,
    expect(unsafe_code, reason = "input is read through Win32 FFI")
)]

mod caption;
pub mod direct_manipulation;
#[cfg(any(windows, test))]
mod history;

#[cfg(windows)]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[cfg(windows)]
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{
            TME_LEAVE, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent,
        },
        WindowsAndMessaging::{
            DM_POINTERHITTEST, DefWindowProcW, ISMEX_NOSEND, InSendMessageEx, WM_CAPTURECHANGED,
            WM_CHAR, WM_INPUT, WM_INPUTLANGCHANGE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_NCDESTROY, WM_NCMOUSELEAVE, WM_POINTERCAPTURECHANGED,
            WM_POINTERDEVICECHANGE, WM_POINTERDOWN, WM_POINTERENTER, WM_POINTERLEAVE, WM_POINTERUP,
            WM_POINTERUPDATE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
            WM_XBUTTONDOWN, WM_XBUTTONUP,
        },
    },
};

use crate::input::assembly::NativeContact;
#[cfg(windows)]
use crate::input::assembly::{Assembled, ContactRegistry};
#[cfg(windows)]
use crate::owner::windows::control::OwnerPreferences;
#[cfg(windows)]
use crate::owner::windows::{
    CreatedWindow, WindowInputs, WindowMessages, WindowRef, WindowScale, WindowStep, WindowTable,
    WindowsLoop,
};
#[cfg(windows)]
use crate::owner::{window_delivery::WindowDelivery, windows::AppHooks};
#[cfg(windows)]
use flui_foundation::geometry::DevicePixelRatio;
#[cfg(windows)]
use flui_platform::input::keyboard::Modifiers;

#[cfg(windows)]
use keystroke_queue::{
    drain_dead_char, drain_translated_chars, restore_translated_sys_chars,
    take_translated_sys_chars,
};

/// The mouse's contact, given the primary mouse identity: outside the 32-bit
/// range of `WM_POINTER` ids. A mouse reaches the window by `WM_POINTER` under
/// `EnableMouseInPointer` and by the legacy `WM_MOUSE*` messages (a host that
/// keeps them, or a cursor moved by `SetCursorPos`), and a touchpad pans under
/// the same cursor: all of it reads as this one contact, so its hover, presses
/// and pans share one pointer.
pub(crate) const MOUSE_CONTACT: NativeContact = NativeContact(1 << 32);

/// The input position of the Windows host's table: the loop answers it, with
/// the active keyboard layout and the platform handler its change reaches.
#[cfg(windows)]
impl crate::host::Input<WindowsLoop> for WindowsLoop {
    fn keyboard_layout(_: &WindowsLoop) -> String {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW;
        // SAFETY: `buffer` is a stack-local, zero-initialized `[u16; 9]`
        // sized to `KL_NAMELENGTH`, the exact size this API requires;
        // `&mut buffer` gives it a valid, correctly-sized out-parameter, and
        // it is only read (`is_ok()` branch) after the call reports success.
        unsafe {
            let mut buffer = [0u16; 9]; // KL_NAMELENGTH = 9
            if GetKeyboardLayoutNameW(&mut buffer).is_ok() {
                String::from_utf16_lossy(
                    &buffer[..buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len())],
                )
            } else {
                String::new()
            }
        }
    }

    fn on_keyboard_layout_change(owner: &WindowsLoop, callback: Box<dyn FnMut()>) {
        owner.register_layout_callback("on_keyboard_layout_change", callback);
    }
}

/// The input of the windows of FLUI's class on one owner thread: the input's
/// hook on the class, and each window's input, keyed by the window's identity,
/// from the class's announcement of the window ([`WindowMessages::created`])
/// to its destruction ([`WindowMessages::destroyed`], or `WM_NCDESTROY` for a
/// window whose destruction was not announced). A message, step or read for a
/// window it does not hold finds nothing and does nothing.
#[cfg(windows)]
#[derive(Default)]
pub(crate) struct InputWindows {
    windows: WindowTable<Rc<InputWindow>>,
}

#[cfg(windows)]
impl InputWindows {
    /// The input of a class on an owner thread, with no window yet.
    pub(crate) fn new() -> Rc<Self> {
        let input = Rc::new(Self::default());
        #[cfg(test)]
        testing::made(&input);
        input
    }

    /// The input of the window `hwnd` names, held for no borrow: a message
    /// that destroys the window drops the entry, not the input the message
    /// reaches.
    fn by_handle(&self, hwnd: HWND) -> Option<Rc<InputWindow>> {
        self.of(self.windows.window_of(hwnd)?)
    }

    /// The input of `window`, while its handle still names it.
    fn of(&self, window: WindowRef) -> Option<Rc<InputWindow>> {
        self.windows.read(window, Rc::clone)
    }

    /// Forget `input`'s window: it is destroyed. What the input still holds
    /// open of the touchpad ends as cancelled first, while the window's
    /// callbacks exist; the entry is dropped with no borrow held.
    fn forget(&self, input: &InputWindow) {
        input.gone.set(true);
        input.release_touchpad(input.window.hwnd());
        let removed = self.windows.take(input.window.identity());
        drop(removed);
    }
}

/// What the input keeps of one window of FLUI's class (see
/// [`InputWindows`]). Reached only on the window's thread.
#[cfg(windows)]
struct InputWindow {
    /// The window.
    window: WindowRef,
    /// Its callbacks, which its input is dispatched to.
    delivery: Rc<WindowDelivery>,
    /// What the application gave the loop: a keyboard layout change reaches
    /// its callback.
    app_hooks: Rc<RefCell<AppHooks>>,
    /// The system preferences, which give its double-click interval and
    /// rectangle.
    preferences: Rc<dyn OwnerPreferences>,
    /// Its scale, which its procedure changes: positions arrive in device
    /// pixels.
    scale: WindowScale,
    /// The clock its messages and readings are stamped on.
    message_clock: raw::MessageClock,
    /// Whether the mouse is over its client area.
    hovered: Cell<bool>,
    /// The pointer whose last message went to one of the application's
    /// caption buttons, until it moves off the buttons, into the content or
    /// out of the window: the hover the buttons saw, which a move over the bar
    /// or a border must end, since the application hears no message there.
    caption_hover: Cell<Option<caption::CaptionPointer>>,
    /// What its pointer messages are read into. Taken out while one is read:
    /// a message that arrives meanwhile reads into buffers of its own.
    pointer_reads: Cell<raw::pointer::PointerReads>,
    /// The keyboard modifiers its last key message carried.
    modifiers: Cell<Modifiers>,
    /// Its pointer contacts and devices.
    registry: RefCell<ContactRegistry>,
    /// The precision touchpad's DirectManipulation viewport; empty when it
    /// did not initialise (the window then has no precise scrolling or
    /// trackpad gestures), after it failed, or once the window is destroyed.
    touchpad: direct_manipulation::TouchpadSlot,
    /// High half of a UTF-16 surrogate pair from an out-of-band `WM_CHAR`,
    /// held until its low half arrives in the next message (Windows splits
    /// astral-plane characters across two `WM_CHAR`s). Only the stray-char
    /// path uses this; the `WM_KEYDOWN` drain sees a whole burst at once and
    /// never needs cross-message state.
    pending_high_surrogate: Cell<Option<u16>>,
    /// Keys held down that were pressed as a dead key or whose scancode names
    /// no code, with the key each was pressed as, so its repeats and release
    /// carry that key.
    pressed_as: RefCell<crate::input::keys::PressedAs<(u16, bool)>>,
    /// Physical keys held down whose press an input method took
    /// (`VK_PROCESSKEY`): their release is no key either.
    keys_taken_by_input_method: RefCell<raw::HeldKeys>,
    /// Whether the window holds the pointer in place
    /// (`WindowStep::PointerLocked`): the mouse's motion is then its raw
    /// input, and no mouse move is delivered.
    locked: Cell<bool>,
    /// The last absolute position a raw report gave, in virtual-desktop
    /// pixels, for a device that reports positions (a remote session, a
    /// tablet in mouse mode); cleared when a lock begins.
    raw_absolute: Cell<Option<(i32, i32)>>,
    /// Whether the window is destroyed: a callback can close it, and a later
    /// window can take its handle.
    gone: Cell<bool>,
}

#[cfg(windows)]
impl InputWindow {
    /// The input of `window`, which its class just announced.
    fn new(window: &CreatedWindow) -> Self {
        let message_clock = raw::MessageClock::new();
        let click_settings = raw::click_settings(&*window.preferences, window.scale.dpi());
        let mut registry = raw::pointer_registry(message_clock.native(), click_settings);
        // What is attached as the window opens is in its first capabilities,
        // so no input announces it.
        let time = flui_platform::EventTime::from_nanos(message_clock.message_time());
        for (device, kind) in raw::attached_devices() {
            let _ = registry.add_device(device, kind, time);
        }
        Self {
            window: window.window(),
            delivery: Rc::clone(&window.delivery),
            app_hooks: Rc::clone(&window.app_hooks),
            preferences: Rc::clone(&window.preferences),
            scale: window.scale.clone(),
            registry: RefCell::new(registry),
            message_clock,
            hovered: Cell::new(false),
            caption_hover: Cell::new(None),
            pointer_reads: Cell::default(),
            modifiers: Cell::new(Modifiers::NONE),
            touchpad: direct_manipulation::TouchpadSlot::default(),
            pending_high_surrogate: Cell::new(None),
            pressed_as: RefCell::default(),
            keys_taken_by_input_method: RefCell::default(),
            gone: Cell::new(false),
            locked: Cell::new(false),
            raw_absolute: Cell::new(None),
        }
    }

    /// Its scale: its DPI over 96.
    fn scale_factor(&self) -> DevicePixelRatio {
        self.scale.ratio()
    }

    /// Whether the window is still the one this input was made for: a
    /// callback can close it and let another window take its handle.
    fn is_current(&self) -> bool {
        !self.gone.get()
    }

    /// The window's DPI changed or a system setting did: read the
    /// double-click interval and rectangle again at its DPI.
    fn measure_clicks(&self) {
        let settings = raw::click_settings(&*self.preferences, self.scale.dpi());
        self.registry.borrow_mut().set_click_settings(settings);
    }

    /// Dispatch a keyboard-layout change to the registered callback, through
    /// the call point: no borrow of the hooks is held while it runs. Its
    /// panic resumes into the window procedure, which ends the process: an
    /// unwind cannot leave it (ADR-0258 §4).
    fn dispatch_keyboard_layout_change(&self) {
        let slot = Rc::clone(&self.app_hooks.borrow().keyboard_layout_changed);
        slot.changed().or_resume(());
    }
}

#[cfg(windows)]
impl WindowMessages for InputWindows {
    /// The window's input, with its precision touchpad's viewport; then the
    /// window's input capabilities, which say whether it has one
    /// (`input::availability::windows`).
    fn created(&self, window: &CreatedWindow) {
        let input = Rc::new(InputWindow::new(window));
        input
            .delivery
            .read_devices_through(Rc::downgrade(&input), |input| {
                input.registry.borrow().devices().present()
            });
        let replaced = self.windows.put(window.window(), Rc::clone(&input));
        if let Some(replaced) = replaced {
            debug_assert!(false, "BUG: a window identity is announced once");
            tracing::error!("a window identity was announced twice; its earlier input is ended");
            replaced.gone.set(true);
            replaced.release_touchpad(replaced.window.hwnd());
        }
        if let Some(host) = direct_manipulation::create_host(
            window.hwnd,
            window.client_size,
            std::rc::Rc::clone(&window.apartment),
        ) {
            input.touchpad.install(host);
        }
        input
            .delivery
            .set_input_capabilities(crate::input::availability::windows(input.has_touchpad()));
    }

    fn step(&self, window: WindowRef, step: WindowStep) {
        let Some(input) = self.of(window) else {
            return;
        };
        let hwnd = window.hwnd();
        match step {
            WindowStep::Resized(size) => input.resize_touchpad(size),
            // What is held in a window that loses focus or is minimised sees
            // no release.
            WindowStep::Minimized | WindowStep::FocusLost => input.cancel_pointers(hwnd),
            // The frame follows the scrolling it shows.
            WindowStep::Painting => input.pump_touchpad_for_frame(hwnd),
            WindowStep::SizeMoveStarted => input.pause_touchpad(hwnd),
            WindowStep::SizeMoveEnded => input.resume_touchpad(),
            // The double-click rectangle is measured at the window's scale, and
            // the double-click time and size are settings too.
            WindowStep::Rescaled | WindowStep::SettingChanged => input.measure_clicks(),
            WindowStep::PointerLocked(locked) => {
                input.locked.set(locked);
                input.raw_absolute.set(None);
            }
            WindowStep::FocusGained
            | WindowStep::ScaleApplied
            | WindowStep::Session(_)
            | WindowStep::PlacementChanged
            | WindowStep::Closed => {}
        }
    }

    /// Whatever the precision touchpad has open ends as cancelled, and its
    /// viewport is released, while the window and its callbacks still exist;
    /// then the window's input is dropped.
    fn destroyed(&self, window: WindowRef) {
        if let Some(input) = self.of(window) {
            self.forget(&input);
        }
    }

    fn answers(&self, msg: u32, wparam: WPARAM) -> bool {
        matches!(
            msg,
            WM_MOUSEMOVE
                | WM_MOUSELEAVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_XBUTTONDOWN
                | WM_XBUTTONUP
                | WM_POINTERDOWN
                | WM_POINTERUP
                | WM_POINTERUPDATE
                | WM_POINTERENTER
                | WM_POINTERLEAVE
                | WM_POINTERCAPTURECHANGED
                | WM_POINTERDEVICECHANGE
                | WM_CAPTURECHANGED
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
                | WM_KEYDOWN
                | WM_SYSKEYDOWN
                | WM_KEYUP
                | WM_SYSKEYUP
                | WM_CHAR
                | WM_INPUTLANGCHANGE
                | WM_INPUT
                | DM_POINTERHITTEST
        ) || (msg == WM_TIMER && InputWindow::is_touchpad_timer(wparam.0))
            || caption_pointer(msg, wparam).is_some()
            || caption::client_mouse_message(msg, wparam.0).is_some()
            || caption::move_off_the_buttons(msg, wparam.0).is_some()
            || msg == WM_NCMOUSELEAVE
    }

    unsafe fn message(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        if msg == WM_NCDESTROY {
            // The window's last message: what is left of a window whose
            // destruction was not announced goes with it. Heard, not
            // answered.
            if let Some(input) = self.by_handle(hwnd) {
                self.forget(&input);
            }
            return None;
        }
        if !self.answers(msg, wparam) {
            return None;
        }
        // Held for the whole message: a callback that closes the window
        // drops the entry, not the input this message reaches.
        let input = self.by_handle(hwnd);
        if let Some(moved) = caption::move_off_the_buttons(msg, wparam.0) {
            // A move over the bar or a border: the default procedure's. Only
            // the first one after the application's buttons saw this pointer
            // ends the hover they saw.
            if let Some(input) = input.filter(|input| input.caption_hover.get() == Some(moved))
                && input.caption_buttons_are_the_applications()
            {
                input.end_caption_hover(hwnd, moved);
            }
            return None;
        }
        let caption = caption_pointer(msg, wparam);
        let caption_mouse = caption::client_mouse_message(msg, wparam.0);
        if (caption.is_some() || caption_mouse.is_some())
            && !input
                .as_deref()
                .is_some_and(InputWindow::caption_buttons_are_the_applications)
        {
            // A caption button the system draws (or of a window the input
            // does not hold): the button and its messages are the system's.
            return None;
        }
        if let Some(client) = caption {
            // Over a caption button of the application's: its pointer messages
            // are the application's button's, and the default procedure, which
            // would track the system's own button and promote them to mouse
            // messages, never sees them.
            if let Some(input) = input {
                input
                    .caption_hover
                    .set(Some(caption::CaptionPointer::Pointer(
                        (wparam.0 & 0xffff) as u32,
                    )));
                input.pointer_message(hwnd, client, wparam);
            }
            return Some(LRESULT(0));
        }
        if let Some(stand_in) = caption_mouse {
            // The same button on the legacy mouse route: the client mouse
            // message it stands for, at its point in client coordinates.
            if let Some(input) = &input {
                input
                    .caption_hover
                    .set(Some(caption::CaptionPointer::Mouse));
            }
            // SAFETY: the arguments as Win32 delivered them to the class's
            // procedure, which is `caption_mouse`'s contract too.
            return Some(unsafe { Self::caption_mouse(hwnd, stand_in, lparam, input.as_deref()) });
        }
        if msg == WM_NCMOUSELEAVE {
            // The mouse left the non-client area, which a move over a caption
            // button tracks. Heard, not answered: the default procedure ends
            // the hover of the system's own frame with it.
            if let Some(input) = input {
                input.left_non_client(hwnd);
            }
            return None;
        }
        match msg {
            DM_POINTERHITTEST => {
                // The system offers a contact to the window under it; a
                // touchpad's goes to the DirectManipulation viewport.
                if let Some(input) = input {
                    input.offer_touchpad_contact(hwnd, (wparam.0 & 0xffff) as u32);
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                if let Some(input) = input {
                    input.pump_touchpad(hwnd);
                }
                Some(LRESULT(0))
            }
            // SAFETY: the arguments as Win32 delivered them to the class's
            // procedure, which is `handle`'s contract too.
            _ => unsafe { Self::handle(hwnd, msg, wparam, lparam, input.as_deref()) },
        }
    }
}

/// What the window, drag and drop and haptics read of a window's input.
#[cfg(windows)]
impl WindowInputs for InputWindows {
    fn hovered(&self, window: WindowRef) -> Option<bool> {
        Some(self.of(window)?.hovered.get())
    }

    /// `None` too while the registry is borrowed by a message being decoded.
    fn press_kind(
        &self,
        window: WindowRef,
        press: flui_platform::input::pointer::PressId,
    ) -> Option<flui_platform::input::pointer::PointerKind> {
        let input = self.of(window)?;
        let registry = input.registry.try_borrow().ok()?;
        registry.press_origin(press).map(|origin| origin.kind)
    }

    fn has_open_press(&self, window: WindowRef) -> Option<bool> {
        let input = self.of(window)?;
        let registry = input.registry.try_borrow().ok()?;
        Some(registry.has_open_press())
    }

    /// `None` too while the registry is borrowed by a message being decoded.
    fn pen_in_range(
        &self,
        window: WindowRef,
        device: Option<flui_platform::input::pointer::DeviceId>,
    ) -> Option<u64> {
        let input = self.of(window)?;
        let registry = input.registry.try_borrow().ok()?;
        registry.pen_contact(device).map(|contact| contact.0)
    }
}

#[cfg(windows)]
impl InputWindows {
    /// A non-client mouse message over a caption button of the application's,
    /// as the client mouse message `stand_in` it stands for, at the message's
    /// screen point `lparam` in client coordinates.
    ///
    /// A move tracks the non-client area's leave (`WM_NCMOUSELEAVE`): the
    /// content's would come at once, the mouse being over no content. A press
    /// captures the mouse as the content's does, so the release reaches the
    /// application's button wherever it happens, and the moves between come
    /// as client messages.
    ///
    /// # Safety
    ///
    /// As [`handle`](Self::handle): the arguments Win32 delivered to this
    /// class's `WNDPROC` for the non-client message, on the thread that owns
    /// `hwnd`.
    unsafe fn caption_mouse(
        hwnd: HWND,
        stand_in: caption::MouseStandIn,
        lparam: LPARAM,
        ctx: Option<&InputWindow>,
    ) -> LRESULT {
        use windows::Win32::UI::Input::KeyboardAndMouse::TME_NONCLIENT;

        let Some(client) = raw::client_point_lparam(hwnd, lparam) else {
            return LRESULT(0);
        };
        let wparam = WPARAM(stand_in.wparam(raw::held_mouse_buttons()));
        if stand_in.message == WM_MOUSEMOVE {
            if let Some(ctx) = ctx {
                ctx.mouse_moved(hwnd, wparam, client, TME_LEAVE | TME_NONCLIENT);
            }
            return LRESULT(0);
        }
        // SAFETY: a client button message for the window the non-client one
        // was delivered to, on its thread: `handle`'s contract.
        unsafe { Self::handle(hwnd, stand_in.message, wparam, client, ctx) }.unwrap_or(LRESULT(0))
    }

    /// The input messages ([`WindowMessages::message`]), with `ctx`, the
    /// window's input, `None` for a window the input does not hold (one it
    /// was never told of, or already destroyed).
    ///
    /// # Safety
    ///
    /// Must only be called with arguments Win32 delivered to this class's
    /// `WNDPROC` for the message being handled, on the thread that owns
    /// `hwnd`.
    unsafe fn handle(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        ctx: Option<&InputWindow>,
    ) -> Option<LRESULT> {
        // SAFETY: see the `# Safety` section above. This single `unsafe`
        // block covers every Win32 call in the `match` below:
        // `InSendMessageEx` and `DefWindowProcW` take plain values.
        unsafe {
            let answer = match msg {
                WM_MOUSEMOVE => {
                    if let Some(ctx) = ctx {
                        // In the content: the application hears where it is.
                        ctx.caption_hover_moved_on(caption::CaptionPointer::Mouse);
                        // Its hover ends with `WM_MOUSELEAVE`.
                        ctx.mouse_moved(hwnd, wparam, lparam, TME_LEAVE);
                    }
                    LRESULT(0)
                }

                WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | windows::Win32::UI::WindowsAndMessaging::WM_XBUTTONDOWN
                | windows::Win32::UI::WindowsAndMessaging::WM_XBUTTONUP => {
                    use raw::{
                        button_message, capture_on_press, mouse_button_input, release_capture_after,
                    };
                    let Some((button, is_down)) = button_message(msg, wparam) else {
                        return Some(LRESULT(0));
                    };
                    let timed_context = ctx.map(|ctx| (ctx, ctx.message_clock.message_time()));
                    // The capture follows the native button state even with
                    // no input to deliver to, and is settled before user
                    // code runs: a release outside the client area must
                    // still reach this window, and the sequence's own
                    // release must not read as a stolen capture.
                    if is_down {
                        capture_on_press(hwnd);
                    } else {
                        release_capture_after(hwnd, wparam);
                    }
                    if let Some((ctx, time)) = timed_context {
                        let events = mouse_button_input(
                            &ctx.registry,
                            button,
                            is_down,
                            wparam,
                            lparam,
                            ctx.scale_factor(),
                            time,
                        );
                        for event in events {
                            if ctx.registry.borrow().delivers(&event) {
                                ctx.delivery.dispatch_input(event);
                            }
                        }
                        if !is_down && !ctx.registry.borrow().has_open_press() {
                            let _ = ctx.window.with_context("mouse release", |wctx| {
                                wctx.settle_deferred_covering(hwnd);
                            });
                        }
                    }
                    LRESULT(isize::from(matches!(
                        msg,
                        windows::Win32::UI::WindowsAndMessaging::WM_XBUTTONDOWN
                            | windows::Win32::UI::WindowsAndMessaging::WM_XBUTTONUP
                    )))
                }

                windows::Win32::UI::WindowsAndMessaging::WM_POINTERDOWN
                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERUP
                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERUPDATE
                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERENTER
                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERLEAVE
                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERCAPTURECHANGED => {
                    if let Some(ctx) = ctx {
                        // In the content, or out of the window: the
                        // application hears it.
                        ctx.caption_hover_moved_on(caption::CaptionPointer::Pointer(
                            (wparam.0 & 0xffff) as u32,
                        ));
                        ctx.pointer_message(hwnd, msg, wparam);
                        if matches!(
                            msg,
                            windows::Win32::UI::WindowsAndMessaging::WM_POINTERUP
                                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERLEAVE
                                | windows::Win32::UI::WindowsAndMessaging::WM_POINTERCAPTURECHANGED
                        ) && !ctx.registry.borrow().has_open_press()
                        {
                            let _ = ctx.window.with_context("pointer end", |wctx| {
                                wctx.settle_deferred_covering(hwnd);
                            });
                        }
                    }
                    // Consume the native route: DefWindowProc would promote it
                    // to a second legacy mouse event.
                    LRESULT(0)
                }

                windows::Win32::UI::WindowsAndMessaging::WM_POINTERDEVICECHANGE => {
                    if let Some(ctx) = ctx {
                        ctx.pointer_device_changed(wparam, lparam);
                    }
                    LRESULT(0)
                }

                WM_CAPTURECHANGED => {
                    // Another window, a modal loop or `WM_CANCELMODE` took
                    // the capture mid-press: this window will never see the
                    // sequence's release, so end it here.
                    if let Some(ctx) = ctx {
                        let cancels = raw::capture_changed_input(
                            hwnd,
                            lparam,
                            ctx.message_clock.message_time(),
                            &ctx.registry,
                        );
                        for cancel in cancels {
                            ctx.delivery.dispatch_input(cancel);
                        }
                        if !ctx.registry.borrow().has_open_press() {
                            let _ = ctx.window.with_context("capture lost", |wctx| {
                                wctx.settle_deferred_covering(hwnd);
                            });
                        }
                    }
                    LRESULT(0)
                }

                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                    if let Some(ctx) = ctx {
                        use crate::input::assembly::WheelAxis;
                        let axis = if msg == WM_MOUSEWHEEL {
                            WheelAxis::Vertical
                        } else {
                            WheelAxis::Horizontal
                        };
                        let time = ctx.message_clock.message_time();
                        let event = raw::mouse_wheel_input(
                            &ctx.registry,
                            hwnd,
                            axis,
                            wparam,
                            lparam,
                            ctx.scale_factor(),
                            time,
                        );
                        if let Some(event) = event {
                            ctx.delivery.dispatch_input(event);
                        }
                    }
                    LRESULT(0)
                }

                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    let key = raw::KeyMessage::new(wparam, lparam);

                    if let Some(ctx) = ctx {
                        // Read before the character drain below retrieves
                        // other messages.
                        let time = ctx.message_clock.message_time();

                        // Track modifiers.
                        ctx.modifiers.set(raw::message_modifiers());

                        // A key the input method took is its composition,
                        // not a key: nothing is dispatched for it, and no
                        // character is drained, so what a legacy input
                        // method posts for its result arrives as text of
                        // its own (the stray `WM_CHAR` arm).
                        let mut taken = ctx.keys_taken_by_input_method.borrow_mut();
                        if crate::input::keys::taken_by_input_method(key.vk) {
                            taken.press(key.scan_code, key.extended);
                            drop(taken);
                            return Some(DefWindowProcW(hwnd, msg, wparam, lparam));
                        }
                        // A press the application gets is proof the key was
                        // released where its release went unseen.
                        taken.release(key.scan_code, key.extended);
                        drop(taken);

                        // Merge the fully-translated character(s) for this
                        // keystroke into the keydown. The message loop runs
                        // `TranslateMessage` before `DispatchMessageW` (see
                        // `run`), so the WM_CHAR burst for this keydown —
                        // shift/caps/AltGr applied, dead keys resolved — is
                        // already in the queue and is drained synchronously
                        // here. Pairing model and merge rules:
                        // `crate::input::keys` module doc.
                        //
                        // A keydown sent from another thread never passed
                        // through this thread's `TranslateMessage`, so nothing
                        // queued here is its own. It takes nothing: such a
                        // keydown is what a drain below can dispatch (`PeekMessageW`
                        // delivers pending cross-thread sent messages first), and
                        // draining from there would take the outer keystroke's
                        // characters.
                        let owns_burst = InSendMessageEx(None) == ISMEX_NOSEND;
                        let translated = if owns_burst {
                            drain_translated_chars(hwnd)
                        } else {
                            None
                        };
                        // A dead key queues `WM_DEADCHAR` (`WM_SYSDEADCHAR` under
                        // Alt) instead of a character, on the layer the held
                        // modifiers select. Taking it now leaves nothing for a
                        // nested keydown during the callback to mistake for its own.
                        let stroke = (owns_burst && translated.is_none())
                            .then(|| drain_dead_char(hwnd, msg))
                            .flatten()
                            .unwrap_or(raw::Keystroke::Text(translated));
                        // The default a system keydown may skip also lives in
                        // the WM_SYSCHAR `TranslateMessage` queued for it:
                        // `DefWindowProcW` turns Alt+Space's into the system
                        // menu. Hold it before user code runs, since a
                        // handler that pumps messages (a modal API) would
                        // otherwise dispatch it before the result is known.
                        let held = if owns_burst && msg == WM_SYSKEYDOWN {
                            take_translated_sys_chars(hwnd)
                        } else {
                            Vec::new()
                        };

                        // Dispatch keyboard event via per-window callback
                        use raw::key_down_event;
                        let event = ctx.settle_pressed_as(
                            key.scan_code,
                            key.extended,
                            key_down_event(key, stroke, time),
                        );
                        let result = ctx.delivery.dispatch_input(event);
                        // A callback can close this window and create another
                        // with a recycled HWND: only while the window is the
                        // one this input was made for does the native default
                        // still target it.
                        if result.default_prevented || !ctx.is_current() {
                            // Withdrawn with its keydown: the held
                            // characters are dropped here.
                            return Some(LRESULT(0));
                        }
                        let handled = DefWindowProcW(hwnd, msg, wparam, lparam);
                        restore_translated_sys_chars(hwnd, &held);
                        return Some(handled);
                    }

                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }

                WM_KEYUP | WM_SYSKEYUP => {
                    if let Some(ctx) = ctx {
                        let time = ctx.message_clock.message_time();
                        // Track modifiers.
                        ctx.modifiers.set(raw::message_modifiers());

                        // The release of a key whose press the input method
                        // took is no key either, under `VK_PROCESSKEY` or its
                        // own. A press the application got is released for it,
                        // `VK_PROCESSKEY` included (the input method opened
                        // while the key was held), so no key stays down.
                        let key = raw::KeyMessage::new(wparam, lparam);
                        let taken = ctx
                            .keys_taken_by_input_method
                            .borrow_mut()
                            .release(key.scan_code, key.extended);
                        if taken {
                            return Some(DefWindowProcW(hwnd, msg, wparam, lparam));
                        }

                        use raw::key_up_event;
                        let event = ctx.settle_pressed_as(
                            key.scan_code,
                            key.extended,
                            key_up_event(key, time),
                        );
                        let result = ctx.delivery.dispatch_input(event);
                        if result.default_prevented || !ctx.is_current() {
                            return Some(LRESULT(0));
                        }
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }

                WM_CHAR => {
                    // Normally unreachable: the WM_KEYDOWN arm drains the
                    // paired WM_CHAR burst before it would be dispatched
                    // here. What remains is an out-of-band character with no
                    // owning keydown — Alt+numpad composition (queued by
                    // TranslateMessage of the Alt KEYUP) or a directly-sent
                    // message — dispatched as its own key-down instead of
                    // being discarded, so the text lane still receives it.
                    // Astral-plane characters arrive as two WM_CHARs; the
                    // high surrogate is parked in the window's input until
                    // its low half arrives.
                    if let Some(ctx) = ctx {
                        let (pending, text) = crate::input::keys::assemble_stray_wm_char(
                            ctx.pending_high_surrogate.get(),
                            wparam.0 as u16,
                        );
                        ctx.pending_high_surrogate.set(pending);
                        if let Some(text) = text {
                            use raw::stray_char_event;
                            let time = ctx.message_clock.message_time();
                            ctx.delivery.dispatch_input(stray_char_event(text, time));
                        }
                    }
                    LRESULT(0)
                }

                // WM_MOUSELEAVE (0x02A3), requested by WM_MOUSEMOVE.
                WM_MOUSELEAVE => {
                    if let Some(ctx) = ctx {
                        ctx.set_hovered(false);
                    }
                    LRESULT(0)
                }

                // Keyboard layout change
                WM_INPUTLANGCHANGE => {
                    if let Some(ctx) = ctx {
                        ctx.dispatch_keyboard_layout_change();
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }

                // The mouse's raw input, registered while the window holds
                // the pointer in place: its motion is the locked pointer's.
                // The default procedure frees the input either way.
                WM_INPUT => {
                    if let Some(ctx) = ctx
                        && ctx.locked.get()
                    {
                        ctx.raw_mouse_motion(lparam);
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }

                // Not an input message: the next hook's, or the default
                // procedure's.
                _ => return None,
            };
            Some(answer)
        }
    }
}

#[cfg(windows)]
mod keystroke_queue {
    //! The keystroke's queued messages: the characters `TranslateMessage` posts
    //! for the keydown `window_proc` is handling, drained or held before user code
    //! sees the keydown.

    use super::raw::Keystroke;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            DefWindowProcW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, WM_CHAR, WM_DEADCHAR,
            WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN,
        },
    };

    /// Drain the `WM_CHAR` burst `TranslateMessage` queued for the keydown
    /// currently being handled, and decode it into typeable text.
    ///
    /// Called from `window_proc`'s `WM_KEYDOWN`/`WM_SYSKEYDOWN` arm. The burst
    /// is complete at that point — the message loop runs `TranslateMessage`
    /// before `DispatchMessageW`, so every `WM_CHAR` belonging to this keystroke
    /// (two of them for an astral-plane character) is already posted. Draining
    /// filters exactly `WM_CHAR` for this window: `WM_SYSCHAR` is deliberately
    /// left queued so Alt+mnemonic accelerators still flow to `DefWindowProcW`
    /// (held across the keydown's dispatch: [`take_translated_sys_chars`]),
    /// and `WM_DEADCHAR` is taken separately by [`drain_dead_char`] (the dead-key state
    /// itself stays Windows' business). Returns `None` for keystrokes with no typeable translation
    /// (navigation keys, Ctrl chords — see `input::keys::wm_char_text`).
    pub(super) fn drain_translated_chars(hwnd: HWND) -> Option<String> {
        let mut units: Vec<u16> = Vec::new();
        let mut msg = MSG::default();

        // A plain `PM_REMOVE`, with no `PM_QS_*` mask, for this drain and the two
        // below. A `PM_QS_POSTMESSAGE` peek reads the posted queue only while its
        // `QS_POSTMESSAGE` wake bit is set, and every `GetMessage`/`PeekMessage`
        // clears that bit (`GetQueueStatus` docs), filtered or not: after the
        // retrieval of this keydown or an earlier empty drain, the masked peek
        // skips a character already queued, which then arrives as a second,
        // stray key-down. The plain peek always scans the queue. It also delivers
        // pending cross-thread sent messages first; a keydown among them owns no
        // burst and drains nothing (the `owns_burst` check in `window_proc`),
        // so it cannot take this keystroke's characters.
        // SAFETY: `msg` is a live, writable local and `PeekMessageW` writes
        // nothing else. `PM_REMOVE` only ever removes messages from this
        // thread's own queue (the wndproc runs on the queue's owning thread).
        // A sent message it delivers re-enters `window_proc`, the same
        // re-entrancy any modal Win32 call permits; nothing here holds a lock or
        // borrow across the call.
        unsafe {
            while PeekMessageW(&raw mut msg, Some(hwnd), WM_CHAR, WM_CHAR, PM_REMOVE).as_bool() {
                units.push(msg.wParam.0 as u16);
            }
        }

        crate::input::keys::wm_char_text(&units)
    }

    /// Remove the dead-character message `TranslateMessage` queued for the keydown
    /// being handled, if any: `WM_SYSDEADCHAR` for a system keydown, else
    /// `WM_DEADCHAR`. Only the notification leaves the queue; the composition
    /// itself lives in the kernel's dead-key state, which this does not touch.
    ///
    /// The dead keystroke, or `None` when there was none. It carries the accent the
    /// message's `wParam` names (the spacing character the layout prints on the key), or
    /// none for a unit that is no character on its own.
    pub(super) fn drain_dead_char(hwnd: HWND, keydown: u32) -> Option<Keystroke> {
        let kind = if keydown == WM_SYSKEYDOWN {
            WM_SYSDEADCHAR
        } else {
            WM_DEADCHAR
        };
        let mut msg = MSG::default();
        let mut found = None;
        // SAFETY: as in `drain_translated_chars`: a live writable local, and
        // `PM_REMOVE` touches only this thread's own queue.
        unsafe {
            while PeekMessageW(&raw mut msg, Some(hwnd), kind, kind, PM_REMOVE).as_bool() {
                found = Some(Keystroke::Dead(
                    u32::try_from(msg.wParam.0)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|accent| !accent.is_control()),
                ));
            }
        }
        found
    }

    /// Remove the `WM_SYSCHAR` burst `TranslateMessage` queued for a system
    /// keydown before user code sees the keydown, so a handler that pumps
    /// messages cannot hand a character to `DefWindowProcW` (which would raise
    /// `SC_KEYMENU` from it, and open the system menu for Alt+Space) before its
    /// result says whether the default runs. The same queue-ordering argument as
    /// [`drain_translated_chars`] makes the burst complete here. The burst is
    /// almost always empty or one character, so the `Vec` rarely allocates.
    pub(super) fn take_translated_sys_chars(hwnd: HWND) -> Vec<(WPARAM, LPARAM)> {
        let mut held = Vec::new();
        let mut msg = MSG::default();
        // SAFETY: as in `drain_translated_chars`: a live writable local, and
        // `PM_REMOVE` touches only this thread's own queue.
        unsafe {
            while PeekMessageW(&raw mut msg, Some(hwnd), WM_SYSCHAR, WM_SYSCHAR, PM_REMOVE)
                .as_bool()
            {
                held.push((msg.wParam, msg.lParam));
            }
        }
        held
    }

    /// Return the characters [`take_translated_sys_chars`] held for a system
    /// keydown whose default ran, to be dispatched after it as `TranslateMessage`
    /// had queued them. If the queue refuses one, it gets its default now rather
    /// than being lost.
    pub(super) fn restore_translated_sys_chars(hwnd: HWND, held: &[(WPARAM, LPARAM)]) {
        for &(wparam, lparam) in held {
            // SAFETY: posts integer character data to this thread's own live
            // window, whose wndproc is running on this thread now.
            if unsafe { PostMessageW(Some(hwnd), WM_SYSCHAR, wparam, lparam) }.is_err() {
                // SAFETY: the same live window, called synchronously on its
                // creating thread with the message `TranslateMessage` produced.
                unsafe { DefWindowProcW(hwnd, WM_SYSCHAR, wparam, lparam) };
            }
        }
    }
}

/// The window's pointer messages: `WM_POINTER*`, device arrival and removal,
/// the mouse's hover on either route, and the end of every open contact when
/// the window loses focus or is minimised.
#[cfg(windows)]
impl InputWindow {
    /// `input` of the key `(scan_code, extended)`, its key the key-down's when
    /// its scancode names no code (`KeyEvent`'s contract).
    fn settle_pressed_as(
        &self,
        scan_code: u16,
        extended: bool,
        input: flui_platform::PlatformInput,
    ) -> flui_platform::PlatformInput {
        match input {
            // Scan code 0 (input injected by virtual key alone) names no key.
            flui_platform::PlatformInput::Keyboard(event) => {
                flui_platform::PlatformInput::Keyboard(
                    self.pressed_as
                        .borrow_mut()
                        .settle((scan_code != 0).then_some((scan_code, extended)), event),
                )
            }
            other => other,
        }
    }

    /// Record whether the mouse is over the window, raising the hover change
    /// only when it changed. Every route the mouse reaches the window by
    /// reports through here: `WM_MOUSEMOVE`/`WM_MOUSELEAVE`, and `WM_POINTER*`
    /// for a mouse under `EnableMouseInPointer`.
    fn set_hovered(&self, hovered: bool) {
        if self.hovered.replace(hovered) != hovered {
            self.delivery.report_hover(hovered);
        }
    }

    /// A legacy mouse move to the client point `lparam` with the buttons of
    /// `wparam` held: the window asks for the leave of the area the move is
    /// over (`tracking`: `TME_LEAVE`, with `TME_NONCLIENT` over a caption
    /// button), the hover begins, and the move is delivered.
    fn mouse_moved(
        &self,
        hwnd: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
        tracking: TRACKMOUSEEVENT_FLAGS,
    ) {
        // A locked pointer's motion is its raw input, not a move.
        if self.locked.get() {
            return;
        }
        let time = self.message_clock.message_time();
        let mut leave = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: tracking,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `leave` is a stack local with `cbSize` set, read by the call
        // and not kept; `hwnd` is the window the message was sent to. A window
        // whose leave cannot be tracked keeps its hover until the next leave.
        let _ = unsafe { TrackMouseEvent(&raw mut leave) };
        self.set_hovered(true);
        let events =
            raw::mouse_move_input(&self.registry, wparam, lparam, self.scale_factor(), time);
        for event in events {
            if self.registry.borrow().delivers(&event) {
                self.delivery.dispatch_input(event);
            }
        }
    }

    /// Whether the window's caption buttons are the application's, as the
    /// window answers it (`WindowChrome`): its chrome regions answer the
    /// system's hit test. A window the window's hook no longer holds has none.
    fn caption_buttons_are_the_applications(&self) -> bool {
        crate::owner::windows::window_chrome()
            .and_then(|chrome| chrome.regions_answer_the_hit_test(self.window))
            .unwrap_or(false)
    }

    /// `WM_NCMOUSELEAVE`: the mouse left the non-client area a move over a
    /// caption button tracked. The hover ends unless the mouse is still over
    /// the window: it went from the button into the content, whose own move
    /// keeps the hover and tracks the content's leave, whichever of the two
    /// messages the window takes first.
    fn left_non_client(&self, hwnd: HWND) {
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint};

        let mut cursor = windows::Win32::Foundation::POINT::default();
        // SAFETY: `cursor` is a stack local out-parameter; `WindowFromPoint`
        // takes the point by value and the handle it answers is only compared.
        let still_over =
            unsafe { GetCursorPos(&raw mut cursor).is_ok() && WindowFromPoint(cursor) == hwnd };
        if still_over {
            return;
        }
        // Settled before the leave below reaches user code.
        self.set_hovered(false);
        // Out of the window from a button: the hover the button saw ends.
        if self.caption_hover.get() == Some(caption::CaptionPointer::Mouse) {
            self.end_caption_hover(hwnd, caption::CaptionPointer::Mouse);
        }
    }

    /// `pointer`'s message reached the application other than through a
    /// caption button: whatever hover the buttons saw of it, the application
    /// now hears where it is.
    fn caption_hover_moved_on(&self, pointer: caption::CaptionPointer) {
        if self.caption_hover.get() == Some(pointer) {
            self.caption_hover.set(None);
        }
    }

    /// The hover the application's caption buttons saw of `pointer` ends: it
    /// moved over the bar or a border, which the application hears nothing of,
    /// or out of the window. The pointer leaves the application's input at the
    /// point it was last delivered at, once; the next the application hears of
    /// it is its next move into the content or over a button. A pointer's
    /// leave reads its packets, which the non-client message being handled
    /// carries.
    fn end_caption_hover(&self, hwnd: HWND, pointer: caption::CaptionPointer) {
        use windows::Win32::UI::WindowsAndMessaging::WM_POINTERLEAVE;

        self.caption_hover.set(None);
        let inputs = match pointer {
            caption::CaptionPointer::Mouse => {
                raw::mouse_leave_input(&self.registry, self.message_clock.message_time())
            }
            caption::CaptionPointer::Pointer(raw) => {
                self.pointer_input(hwnd, WM_POINTERLEAVE, raw, raw::is_mouse_pointer(raw))
            }
        };
        for input in inputs {
            if self.registry.borrow().delivers(&input) {
                self.delivery.dispatch_input(input);
            }
        }
    }

    /// The input `message` of pointer `raw` makes, read before any callback
    /// runs; `mouse` when it is the mouse's.
    fn pointer_input(&self, hwnd: HWND, message: u32, raw: u32, mouse: bool) -> Assembled {
        let window = raw::pointer::PointerWindow {
            hwnd,
            scale: self.scale_factor(),
            clock: &self.message_clock,
            registry: &self.registry,
        };
        let mut reads = self.pointer_reads.take();
        let inputs = reads.input(window, message, (raw, mouse));
        self.pointer_reads.set(reads);
        inputs
    }

    /// A `WM_POINTER*` `message` for the pointer `wparam` names.
    fn pointer_message(&self, hwnd: HWND, message: u32, wparam: WPARAM) {
        use windows::Win32::UI::WindowsAndMessaging::{WM_POINTERCAPTURECHANGED, WM_POINTERLEAVE};

        let raw = (wparam.0 & 0xffff) as u32;
        let mouse = raw::is_mouse_pointer(raw);
        // The mouse's hover follows the messages that carry it. A capture
        // change says nothing about where it is, and no message follows it
        // (a press dragged outside sends no leave while it is held), so the
        // hover is read from the cursor once its input is delivered.
        let hover =
            (mouse && message != WM_POINTERCAPTURECHANGED).then_some(message != WM_POINTERLEAVE);
        let inputs = self.pointer_input(hwnd, message, raw, mouse);
        // The hover is settled before any of the message's input reaches user
        // code: a callback that pumps messages may see the cursor come back,
        // and nothing written after it may undo that.
        if let Some(hovered) = hover {
            self.set_hovered(hovered);
        }
        for input in inputs {
            // A locked pointer's motion is its raw input, not a move.
            if mouse
                && self.locked.get()
                && matches!(
                    input,
                    flui_platform::PlatformInput::Pointer(
                        flui_platform::input::pointer::PointerEvent::Move(_)
                    )
                )
            {
                continue;
            }
            let deliver = self.registry.borrow().delivers(&input);
            if deliver {
                self.delivery.dispatch_input(input);
            }
        }
        if mouse && message == WM_POINTERCAPTURECHANGED {
            self.reconcile_hover(hwnd);
        }
    }

    /// `WM_INPUT` while the window holds the pointer in place: the mouse's
    /// motion as the locked pointer's raw motion. A relative report is the
    /// device's own counts; an absolute one (a remote session, a tablet in
    /// mouse mode) is the cursor's move across the virtual desktop since the
    /// last, which the system has already accelerated. A report that is not
    /// the mouse's, or moved nothing, delivers nothing.
    fn raw_mouse_motion(&self, lparam: LPARAM) {
        use flui_platform::input::pointer::{MotionAcceleration, MotionDelta};
        use windows::Win32::UI::Input::{
            GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, MOUSE_VIRTUAL_DESKTOP, RAWINPUT,
            RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
        };

        let time = self.message_clock.message_time();
        let mut input = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        // SAFETY: `lparam` is the `HRAWINPUT` of the `WM_INPUT` being handled
        // (this function's caller); the buffer is a live `RAWINPUT`, `size`
        // its length, and the call writes at most that many bytes.
        let read = unsafe {
            GetRawInputData(
                HRAWINPUT(lparam.0 as *mut core::ffi::c_void),
                RID_INPUT,
                Some((&raw mut input).cast()),
                &raw mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX || read == 0 || input.header.dwType != RIM_TYPEMOUSE.0 {
            return;
        }
        // SAFETY: the header says the union holds the mouse's report.
        let mouse = unsafe { input.data.mouse };
        let (dx, dy, acceleration) = if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 {
            let virtual_desktop = mouse.usFlags.0 & MOUSE_VIRTUAL_DESKTOP.0 != 0;
            // SAFETY: plain metric queries.
            let (width, height) = unsafe {
                if virtual_desktop {
                    (
                        GetSystemMetrics(SM_CXVIRTUALSCREEN),
                        GetSystemMetrics(SM_CYVIRTUALSCREEN),
                    )
                } else {
                    (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
                }
            };
            // Normalized to 0..=65535 across the desktop.
            let at = (
                (i64::from(mouse.lLastX) * i64::from(width) / 65_535) as i32,
                (i64::from(mouse.lLastY) * i64::from(height) / 65_535) as i32,
            );
            let Some(before) = self.raw_absolute.replace(Some(at)) else {
                return;
            };
            (
                f64::from(at.0) - f64::from(before.0),
                f64::from(at.1) - f64::from(before.1),
                MotionAcceleration::System,
            )
        } else {
            (
                f64::from(mouse.lLastX),
                f64::from(mouse.lLastY),
                MotionAcceleration::None,
            )
        };
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let Ok(delta) = MotionDelta::try_new(dx, dy) else {
            return;
        };
        let motion = self.registry.borrow().raw_motion(
            raw::SURFACE,
            None,
            MOUSE_CONTACT,
            crate::input::assembly::ReadingTime::epoch(flui_platform::EventTime::from_nanos(time)),
            delta,
            acceleration,
        );
        if let Some(motion) = motion {
            self.delivery.dispatch_input(motion);
        }
    }

    /// The window lost the mouse capture: no message may say where the
    /// cursor went, so the hover is what the cursor is over now.
    fn reconcile_hover(&self, hwnd: HWND) {
        self.set_hovered(cursor_over_client(hwnd));
    }

    /// `WM_POINTERDEVICECHANGE`: a removed device ends its contacts and
    /// leaves; an arriving one is announced.
    fn pointer_device_changed(&self, wparam: WPARAM, lparam: LPARAM) {
        use flui_platform::{EventTime, PlatformInput, input::pointer::PointerEvent};
        use windows::Win32::{
            Foundation::HANDLE,
            UI::WindowsAndMessaging::{PDC_ARRIVAL, PDC_REMOVAL},
        };

        let device = raw::native_device(lparam);
        let time = EventTime::from_nanos(self.message_clock.message_time());
        let mut inputs = Vec::new();
        if wparam.0 == PDC_REMOVAL as usize {
            let (ended, removed) = self.registry.borrow_mut().remove_device(device, time);
            inputs.extend(ended.into_iter().map(|(_, input)| input));
            inputs.extend(
                removed.map(|change| PlatformInput::Pointer(PointerEvent::DeviceRemoved(change))),
            );
        } else if wparam.0 == PDC_ARRIVAL as usize
            && let Some(kind) = raw::native_device_kind(HANDLE(lparam.0 as *mut core::ffi::c_void))
        {
            let added = self.registry.borrow_mut().add_device(device, kind, time);
            inputs.extend(
                added.map(|change| PlatformInput::Pointer(PointerEvent::DeviceAdded(change))),
            );
        }
        for input in inputs {
            self.delivery.dispatch_input(input);
        }
    }

    /// End every open pointer sequence and touchpad manipulation as
    /// `FocusLost`: the window lost focus or was minimised, so the releases
    /// may never reach it. What still arrives for an ended contact is an
    /// orphan and delivers nothing.
    fn cancel_pointers(&self, hwnd: HWND) {
        use crate::input::assembly::NativeCancel;
        use flui_platform::EventTime;

        // The touchpad first: its manipulation ends through the registry.
        self.cancel_touchpad(hwnd);
        let time = EventTime::from_nanos(self.message_clock.message_time());
        let cancels =
            self.registry
                .borrow_mut()
                .cancel_surface(raw::SURFACE, time, NativeCancel::FocusLost);
        for cancel in cancels {
            self.delivery.dispatch_input(cancel);
        }
    }
}

/// Whether the cursor is over `hwnd`'s client area, the window on top there;
/// `false` when the cursor cannot be read.
#[cfg(windows)]
fn cursor_over_client(hwnd: HWND) -> bool {
    use windows::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ScreenToClient,
        UI::WindowsAndMessaging::{GetClientRect, GetCursorPos, WindowFromPoint},
    };
    let mut cursor = POINT::default();
    let mut client = RECT::default();
    // SAFETY: every out pointer addresses a live local; `hwnd` is the window
    // whose procedure is running.
    unsafe {
        if GetCursorPos(&raw mut cursor).is_err() || WindowFromPoint(cursor) != hwnd {
            return false;
        }
        ScreenToClient(hwnd, &raw mut cursor).as_bool()
            && GetClientRect(hwnd, &raw mut client).is_ok()
            && cursor.x >= client.left
            && cursor.x < client.right
            && cursor.y >= client.top
            && cursor.y < client.bottom
    }
}

#[cfg(windows)]
mod raw {
    //! Win32 message conversion to owned platform input.
    //!
    //! `window_proc` unpacks every mouse and keyboard message through these
    //! functions:
    //!
    //! - **Pointers** are copied out of each message into plain
    //!   [`NativeReading`]s and assembled by the shared
    //!   [`pointer_assembly`](crate::input::assembly), which owns contact
    //!   and device identity, held buttons, click counting and the clock choice.
    //!   This file only reads the OS.
    //! - **Modifiers** are the queue-synchronized key state (`GetKeyState`), which
    //!   Win32 advances as each input message is retrieved — the state that held
    //!   when this message was generated. `GetAsyncKeyState` would report the
    //!   keyboard at processing time instead, so a queued Shift+click whose Shift
    //!   was released before the click was processed would lose its Shift.
    //! - **Capture** belongs to a press sequence: [`capture_on_press`] captures
    //!   the mouse on a button press and [`release_capture_after`] releases it
    //!   once no button stays held, so a drag released outside the client area
    //!   still delivers its release (at client coordinates outside the client
    //!   rectangle, sign-extended by `get_x_lparam`). A capture taken away while
    //!   a button is held ends the sequence with a cancel
    //!   ([`capture_changed_input`]). That is the legacy `WM_*BUTTON*` route; on
    //!   the `WM_POINTER` route the system captures the pointer for its press.
    //! - Mouse samples retain the retrieved message's generation time, rebased
    //!   onto the shared monotonic epoch before any reentrant callbacks run.
    //!   `WM_POINTER*` readings are stamped from their performance count when
    //!   the source reports one, so a coalesced burst keeps its own spacing.

    pub(super) mod pointer;

    use std::cell::RefCell;

    use flui_platform::{
        EventTime,
        input::keyboard::Modifiers as KeyboardModifiers,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState},
        input::pointer::{PenTool, PointerButton, PointerButtons, PointerKind},
    };
    use windows::Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        System::SystemInformation::GetTickCount64,
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_CONTROL,
                VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                GetMessageTime, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
                WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
            },
        },
    };

    use crate::input::assembly::{
        Assembled, ClickSettings, ClockChoice, ContactRegistry, CounterAnchor, DecodeError,
        NativeCancel, NativeClock, NativeDevice, NativeReading, NativeSurface, NativeTime,
        QpcTicks, ReadingAction, ReadingTime, WheelAxis, WheelReading, decode,
    };

    /// Rebases the queue's wrapping millisecond timestamp, and pointer readings'
    /// performance-counter timestamps, onto the shared epoch.
    /// The owner snapshots a sample before callback-capable native or user calls.
    pub(crate) struct MessageClock {
        native: NativeClock,
        /// The latest stamp the window delivered, coarse or precise: a message
        /// stamp never precedes it. A key in the same system tick as a
        /// `WM_POINTER` sample before it reads an earlier millisecond tick than
        /// that sample's performance count.
        last_ns: std::cell::Cell<u64>,
    }

    /// The performance counter read now, with its frequency.
    fn performance_anchor() -> Option<CounterAnchor> {
        use windows::Win32::System::Performance::{
            QueryPerformanceCounter, QueryPerformanceFrequency,
        };
        let (mut count, mut frequency) = (0_i64, 0_i64);
        // SAFETY: both out pointers address initialized locals that outlive
        // the calls, which only write one `i64` each.
        unsafe {
            QueryPerformanceFrequency(&raw mut frequency).ok()?;
            QueryPerformanceCounter(&raw mut count).ok()?;
        }
        Some(CounterAnchor {
            count: QpcTicks(u64::try_from(count).ok()?),
            frequency: u64::try_from(frequency).ok()?.try_into().ok()?,
        })
    }

    impl MessageClock {
        pub(crate) fn new() -> Self {
            // SAFETY: argument-free monotonic system uptime query.
            let uptime_ms = unsafe { GetTickCount64() };
            // The counter and the epoch are read back to back: `Instant` is the
            // same counter on Windows, so their offset stays sub-microsecond.
            let uptime = std::time::Duration::from_millis(uptime_ms);
            Self::over(NativeClock::anchored(uptime, performance_anchor()))
        }

        const fn over(native: NativeClock) -> Self {
            Self {
                native,
                last_ns: std::cell::Cell::new(0),
            }
        }

        /// The anchors pointer readings are stamped against.
        pub(crate) const fn native(&self) -> NativeClock {
            self.native
        }

        pub(super) fn message_time(&self) -> u64 {
            // SAFETY: argument-free queries of the owner thread's retrieved
            // message and system uptime. No callback can run between them.
            let (tick, now) = unsafe { (GetMessageTime() as u32, GetTickCount64()) };
            self.stamp_at(tick, now)
        }

        fn stamp_at(&self, tick: u32, now_ms: u64) -> u64 {
            let time = ReadingTime::coarse(NativeTime::TickMillis {
                tick,
                observed_ms: now_ms,
            });
            let stamp = self
                .native
                .stamp(time, ClockChoice::Coarse)
                .expect("BUG: a millisecond tick is always a finite time")
                .as_nanos()
                .max(self.last_ns.get());
            self.last_ns.set(stamp);
            stamp
        }

        /// Raise the floor to the latest stamp `inputs` carry: pointer readings
        /// stamped from their performance count, which a later message's coarse
        /// stamp must not precede.
        pub(super) fn observe(&self, inputs: &[PlatformInput]) {
            let latest = inputs
                .iter()
                .filter_map(PlatformInput::as_pointer)
                .filter_map(pointer_time)
                .map(EventTime::as_nanos)
                .max();
            if let Some(latest) = latest {
                self.last_ns.set(self.last_ns.get().max(latest));
            }
        }
    }

    /// When `event` happened; `None` for a variant not named here.
    fn pointer_time(event: &flui_platform::input::pointer::PointerEvent) -> Option<EventTime> {
        use flui_platform::input::pointer::{ButtonChange, PointerEvent};
        Some(match event {
            PointerEvent::Down(press)
            | PointerEvent::ButtonChange(ButtonChange::Pressed(press)) => press.sample.time,
            PointerEvent::Up(release)
            | PointerEvent::ButtonChange(ButtonChange::Released(release)) => release.sample.time,
            PointerEvent::Move(movement) => movement.current().time,
            PointerEvent::Cancel(cancel) => cancel.time,
            PointerEvent::Enter(signal) | PointerEvent::Leave(signal) => signal.time,
            PointerEvent::Scroll(scroll) => scroll.time,
            PointerEvent::TouchpadHold(hold) => hold.time,
            PointerEvent::PanZoom(pan_zoom) => pan_zoom.time,
            PointerEvent::TouchpadSwipe(swipe) => swipe.time,
            PointerEvent::SmartZoom(zoom) => zoom.time,
            PointerEvent::RawMotion(motion) => motion.time,
            PointerEvent::DeviceAdded(change) | PointerEvent::DeviceRemoved(change) => change.time,
            // A variant the vocabulary adds has no known time until it is named here.
            _ => return None,
        })
    }

    use super::MOUSE_CONTACT;
    use crate::input::keys::{self, MOUSE_BUTTONS};
    use crate::owner::windows::control::OwnerPreferences;
    use crate::owner::windows::{get_x_lparam, get_y_lparam};
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_platform::PlatformInput;

    /// Every Win32 registry serves one window.
    pub(crate) const SURFACE: NativeSurface = NativeSurface(0);

    /// A window's pointer registry on `clock`, with the OS double-click
    /// thresholds `clicks`.
    pub(crate) fn pointer_registry(
        clock: NativeClock,
        clicks: Option<ClickSettings>,
    ) -> ContactRegistry {
        let mut registry = ContactRegistry::new(clock).with_reserved_contact(MOUSE_CONTACT);
        registry.set_click_settings(clicks);
        registry
    }

    /// The OS double-click interval and rectangle at `dpi`, the rectangle in
    /// device pixels, both as `preferences` read them together; `None` when the
    /// system's settings cannot be read.
    pub(crate) fn click_settings(
        preferences: &dyn OwnerPreferences,
        dpi: u32,
    ) -> Option<ClickSettings> {
        let gestures = preferences
            .mouse_gestures(dpi)
            .inspect_err(|error| tracing::debug!(%error, "double-click settings unavailable"))
            .ok()?;
        let area = gestures.native_mouse_geometry()?.double_click_area();
        Some(ClickSettings {
            interval: gestures.double_click_interval()?,
            area: (f64::from(area.width), f64::from(area.height)),
        })
    }

    /// Whether the `WM_POINTER` id `raw` is the mouse's. A stale or invented id
    /// is not.
    pub(super) fn is_mouse_pointer(raw: u32) -> bool {
        use windows::Win32::UI::{
            Input::Pointer::GetPointerType,
            WindowsAndMessaging::{POINTER_INPUT_TYPE, PT_MOUSE},
        };
        let mut native_kind = POINTER_INPUT_TYPE::default();
        // SAFETY: an initialized out value owned by this call; Windows refuses a
        // stale or invented id.
        unsafe { GetPointerType(raw, &raw mut native_kind) }.is_ok() && native_kind == PT_MOUSE
    }

    /// The kind of an attached digitizer; `None` for one no longer there.
    pub(super) fn native_device_kind(
        handle: windows::Win32::Foundation::HANDLE,
    ) -> Option<PointerKind> {
        use windows::Win32::UI::{Controls::POINTER_DEVICE_INFO, Input::Pointer::GetPointerDevice};
        let mut info = POINTER_DEVICE_INFO::default();
        // SAFETY: the notification carries the device handle and the initialized
        // output lives through the query. Stale/removed handles are refused by Windows.
        unsafe {
            GetPointerDevice(handle, &raw mut info).ok()?;
        }
        Some(digitizer_kind(&info))
    }

    /// The most digitizers a window reads as it opens: a desktop has one or
    /// two, and one past this is known from its first reading.
    const MAX_DIGITIZERS: u32 = 32;

    /// The digitizers attached now, each with its kind; none where Windows
    /// does not list them. One that arrives between the two calls is not
    /// among them: its `WM_POINTERDEVICECHANGE` announces it.
    pub(super) fn attached_devices() -> Vec<(NativeDevice, PointerKind)> {
        use windows::Win32::UI::{
            Controls::POINTER_DEVICE_INFO, Input::Pointer::GetPointerDevices,
        };
        let mut count = 0_u32;
        // SAFETY: an initialized count owned by this call; without an array
        // Windows writes the count alone.
        if unsafe { GetPointerDevices(&raw mut count, None) }.is_err() || count == 0 {
            return Vec::new();
        }
        count = count.min(MAX_DIGITIZERS);
        let mut infos = vec![POINTER_DEVICE_INFO::default(); count as usize];
        // SAFETY: `infos` holds `count` initialized entries and outlives the
        // call, which writes no more than the count it is given.
        if unsafe { GetPointerDevices(&raw mut count, Some(infos.as_mut_ptr())) }.is_err() {
            return Vec::new();
        }
        infos
            .iter()
            .take(count as usize)
            .map(|info| {
                (
                    NativeDevice(info.device.0 as usize as u64),
                    digitizer_kind(info),
                )
            })
            .collect()
    }

    fn digitizer_kind(info: &windows::Win32::UI::Controls::POINTER_DEVICE_INFO) -> PointerKind {
        use windows::Win32::UI::Controls::{
            POINTER_DEVICE_TYPE_EXTERNAL_PEN, POINTER_DEVICE_TYPE_INTEGRATED_PEN,
            POINTER_DEVICE_TYPE_TOUCH, POINTER_DEVICE_TYPE_TOUCH_PAD,
        };
        match info.pointerDeviceType {
            POINTER_DEVICE_TYPE_INTEGRATED_PEN | POINTER_DEVICE_TYPE_EXTERNAL_PEN => {
                PointerKind::Pen { tool: PenTool::Tip }
            }
            POINTER_DEVICE_TYPE_TOUCH => PointerKind::Touch,
            POINTER_DEVICE_TYPE_TOUCH_PAD => PointerKind::Trackpad,
            _ => PointerKind::Unknown,
        }
    }

    /// The device a `WM_POINTERDEVICECHANGE` names.
    pub(super) fn native_device(lparam: LPARAM) -> NativeDevice {
        NativeDevice(lparam.0 as usize as u64)
    }

    // ============================================================================
    // Message-time modifiers
    // ============================================================================
    //
    // The translation decisions for keys (vk -> Key fallback, scancode -> Code,
    // the WM_CHAR merge) are pure functions in `crate::input::keys`, where their
    // tests execute on every host; this file only unpacks the Win32 message
    // parameters and feeds them through. The WM_CHAR pairing model is documented
    // on that module.

    /// Whether `key` was down when the message being processed was generated.
    fn key_down_in_queue(key: VIRTUAL_KEY) -> bool {
        // SAFETY: `GetKeyState` takes a plain virtual-key code and reads only the
        // calling thread's queue-synchronized key state; no pointers are involved.
        unsafe { GetKeyState(i32::from(key.0)) < 0 }
    }

    /// The keyboard modifiers held when the message being processed was
    /// generated (see the module doc for why this is not `GetAsyncKeyState`).
    pub(super) fn message_modifiers() -> KeyboardModifiers {
        let mut mods = KeyboardModifiers::NONE;
        for (key, modifier) in [
            (VK_SHIFT, KeyboardModifiers::SHIFT),
            (VK_CONTROL, KeyboardModifiers::CONTROL),
            (VK_MENU, KeyboardModifiers::ALT),
            (VK_LWIN, KeyboardModifiers::META),
            (VK_RWIN, KeyboardModifiers::META),
        ] {
            if key_down_in_queue(key) {
                mods |= modifier;
            }
        }
        mods
    }

    // ============================================================================
    // Pointer Event Conversion (W3C ui-events 0.3 API)
    // ============================================================================

    /// The set of mouse buttons Win32 reports as held in a message's `WPARAM`.
    ///
    /// Every mouse message (`WM_MOUSEMOVE`, `WM_*BUTTONDOWN`, `WM_*BUTTONUP`,
    /// `WM_MOUSEWHEEL`) carries the `MK_*` mask in the low word of `WPARAM`, and
    /// Win32 already applies the W3C rule for us: the bit for a button is set on
    /// its DOWN message and clear on its UP message, i.e. the set held *after*
    /// the event. That makes this stateless — unlike winit's Windows backend, which has
    /// to track the transition itself because winit does not surface a mask.
    ///
    /// This matters beyond fidelity: the framework tells a drag-move from a hover
    /// by asking whether any button is held. A move that always reports an empty
    /// set is delivered as a hover, so no gesture recognizer ever sees it and the
    /// drag is silently re-interpreted as a tap on release.
    ///
    /// The bits are [`MOUSE_BUTTONS`]'.
    #[inline]
    fn held_buttons(wparam: WPARAM) -> PointerButtons {
        let mask = wparam.0 & 0xffff;
        MOUSE_BUTTONS
            .iter()
            .filter(|codes| mask & codes.key_state_bit as usize != 0)
            .fold(PointerButtons::NONE, |held, codes| held.with(codes.button))
    }

    /// The button a button message reports and whether it is a press, or `None`
    /// for any other message.
    pub(super) fn button_message(msg: u32, wparam: WPARAM) -> Option<(PointerButton, bool)> {
        match msg {
            WM_LBUTTONDOWN => Some((PointerButton::PRIMARY, true)),
            WM_LBUTTONUP => Some((PointerButton::PRIMARY, false)),
            WM_RBUTTONDOWN => Some((PointerButton::SECONDARY, true)),
            WM_RBUTTONUP => Some((PointerButton::SECONDARY, false)),
            WM_MBUTTONDOWN => Some((PointerButton::AUXILIARY, true)),
            WM_MBUTTONUP => Some((PointerButton::AUXILIARY, false)),
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let button = match (wparam.0 >> 16) & 0xffff {
                    1 => PointerButton::BACK,
                    2 => PointerButton::FORWARD,
                    _ => return None,
                };
                Some((button, msg == WM_XBUTTONDOWN))
            }
            _ => None,
        }
    }

    /// Captures the mouse for `hwnd` on a button press, so the rest of the press
    /// sequence — its moves and its release — reaches this window even when the
    /// cursor leaves the client area. A press while the window already holds the
    /// capture (a second button) keeps it.
    pub(super) fn capture_on_press(hwnd: HWND) {
        // SAFETY: plain handle calls on the window's owner thread, where
        // `window_proc` runs; `SetCapture` captures for this thread's own window.
        unsafe {
            if GetCapture() != hwnd {
                SetCapture(hwnd);
            }
        }
    }

    /// Releases `hwnd`'s mouse capture after a button release that leaves no
    /// button held (`wparam` is the release's `MK_*` mask, which no longer has
    /// the released button). The release itself sends `WM_CAPTURECHANGED`, which
    /// the `WM_CAPTURECHANGED` handler recognizes as the sequence's own end.
    pub(super) fn release_capture_after(hwnd: HWND, wparam: WPARAM) {
        if !held_buttons(wparam).is_empty() {
            return;
        }
        // SAFETY: plain calls on the window's owner thread; the capture is only
        // released while this window holds it, never another window's.
        unsafe {
            if GetCapture() == hwnd
                && let Err(error) = ReleaseCapture()
            {
                tracing::warn!(%error, "ReleaseCapture failed after the last button release");
            }
        }
    }

    /// The pointer cancel for a `WM_CAPTURECHANGED` that took the capture from a
    /// press sequence still in progress; nothing when the sequence ended on its
    /// own.
    ///
    /// `lparam` is the window gaining the capture. The sequence is in progress
    /// while a button is still down in the queue-synchronized key state. After
    /// the last release — the one that makes [`release_capture_after`] let go —
    /// every button there is up. Another window, a modal loop or `WM_CANCELMODE`
    /// taking the capture mid-drag leaves a button down, and without the cancel
    /// this window would never see that sequence's release.
    pub(super) fn capture_changed_input(
        hwnd: HWND,
        lparam: LPARAM,
        time: u64,
        registry: &RefCell<ContactRegistry>,
    ) -> Vec<PlatformInput> {
        let gaining = HWND(lparam.0 as *mut core::ffi::c_void);
        let held = MOUSE_BUTTONS
            .iter()
            .any(|codes| key_down_in_queue(VIRTUAL_KEY(codes.virtual_key)));
        if gaining == hwnd || !held {
            return Vec::new();
        }
        registry.borrow_mut().cancel_contact(
            SURFACE,
            MOUSE_CONTACT,
            EventTime::from_nanos(time),
            NativeCancel::CaptureLost,
        )
    }

    /// A legacy `WM_MOUSE*` message as a reading of the primary mouse.
    fn legacy_mouse_reading(
        action: ReadingAction,
        wparam: WPARAM,
        lparam: LPARAM,
        scale_factor: DevicePixelRatio,
        time: u64,
    ) -> NativeReading {
        NativeReading::new(
            MOUSE_CONTACT,
            PointerKind::Mouse,
            action,
            ReadingTime::epoch(EventTime::from_nanos(time)),
        )
        .on(SURFACE)
        .at_device(
            f64::from(get_x_lparam(lparam)),
            f64::from(get_y_lparam(lparam)),
            scale_factor,
        )
        .with_primary(true)
        .with_buttons(held_buttons(wparam))
        .with_modifiers(message_modifiers())
    }

    /// Assemble a `WM_[LRMX]BUTTON*` (see [`button_message`]).
    pub(super) fn mouse_button_input(
        registry: &RefCell<ContactRegistry>,
        button: PointerButton,
        is_down: bool,
        wparam: WPARAM,
        lparam: LPARAM,
        scale_factor: DevicePixelRatio,
        time: u64,
    ) -> Assembled {
        let action = if is_down {
            ReadingAction::Press(button)
        } else {
            ReadingAction::Release(button)
        };
        let reading = legacy_mouse_reading(action, wparam, lparam, scale_factor, time);
        decode(&mut registry.borrow_mut(), &reading).unwrap_or_else(DecodeError::into_inputs)
    }

    /// Assemble a `WM_MOUSEMOVE`.
    pub(super) fn mouse_move_input(
        registry: &RefCell<ContactRegistry>,
        wparam: WPARAM,
        lparam: LPARAM,
        scale_factor: DevicePixelRatio,
        time: u64,
    ) -> Assembled {
        let reading = legacy_mouse_reading(ReadingAction::Move, wparam, lparam, scale_factor, time);
        decode(&mut registry.borrow_mut(), &reading).unwrap_or_else(DecodeError::into_inputs)
    }

    /// The primary mouse leaving at the point last delivered: the hover a
    /// caption button saw of it ends where the application hears no message.
    pub(super) fn mouse_leave_input(registry: &RefCell<ContactRegistry>, time: u64) -> Assembled {
        let reading = NativeReading::new(
            MOUSE_CONTACT,
            PointerKind::Mouse,
            ReadingAction::Leave,
            ReadingTime::epoch(EventTime::from_nanos(time)),
        )
        .on(SURFACE)
        .with_primary(true)
        .with_modifiers(message_modifiers());
        decode(&mut registry.borrow_mut(), &reading).unwrap_or_else(DecodeError::into_inputs)
    }

    /// The `MK_*` bits of the mouse buttons down in the thread's
    /// queue-synchronized key state: what a client mouse message's `WPARAM`
    /// carries, for a non-client one that carries none.
    pub(super) fn held_mouse_buttons() -> usize {
        MOUSE_BUTTONS
            .iter()
            .filter(|codes| key_down_in_queue(VIRTUAL_KEY(codes.virtual_key)))
            .fold(0, |held, codes| held | codes.key_state_bit as usize)
    }

    /// A non-client mouse message's point, which it carries in screen
    /// coordinates, as the client mouse message it stands for carries it: in
    /// `hwnd`'s client coordinates, packed as `MAKELPARAM` packs them (a point
    /// above or left of the client is negative, and `get_x_lparam` reads it
    /// back so). `None` when the point cannot be converted.
    pub(super) fn client_point_lparam(hwnd: HWND, lparam: LPARAM) -> Option<LPARAM> {
        let mut point = POINT {
            x: get_x_lparam(lparam),
            y: get_y_lparam(lparam),
        };
        // SAFETY: `point` is a live, writable local; `ScreenToClient` writes
        // nothing else. On failure (invalid `hwnd`) it returns FALSE.
        if !unsafe { ScreenToClient(hwnd, &raw mut point) }.as_bool() {
            return None;
        }
        // Each coordinate's low 16 bits, as the message packs a signed word.
        let word = |value: i32| (value as u32 & 0xffff) as isize;
        Some(LPARAM((word(point.y) << 16) | word(point.x)))
    }

    /// The signed scroll distance both wheel messages carry in the high word of
    /// `wParam` (`GET_WHEEL_DELTA_WPARAM`), in multiples of `WHEEL_DELTA` (120).
    fn wheel_distance(wparam: WPARAM) -> i16 {
        ((wparam.0 as i32) >> 16) as i16
    }

    /// A wheel message as a [`WheelReading`], assembled through `registry`.
    ///
    /// Unlike every other client-area mouse message, `WM_MOUSEWHEEL` and
    /// `WM_MOUSEHWHEEL` deliver the cursor position in SCREEN coordinates
    /// (both messages' `lParam` docs:
    /// <https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-mousewheel>),
    /// so the point is converted to client space here before the registry
    /// DPI-scales it — otherwise scroll hit-testing targets the wrong child
    /// whenever the window's client origin is not the desktop origin.
    ///
    /// Win32's vertical sign (positive = wheel rotated away from the user) is the
    /// inverse of the cross-backend convention — positive = content scrolls down
    /// — and its horizontal sign (positive = tilted right) already matches it;
    /// `crate::input::scroll` holds the sign and unit table with citations.
    pub(super) fn mouse_wheel_input(
        registry: &RefCell<ContactRegistry>,
        hwnd: HWND,
        axis: WheelAxis,
        wparam: WPARAM,
        lparam: LPARAM,
        scale_factor: DevicePixelRatio,
        time: u64,
    ) -> Option<PlatformInput> {
        let mut point = POINT {
            x: get_x_lparam(lparam),
            y: get_y_lparam(lparam),
        };
        // SAFETY: `point` is a live, writable local; `ScreenToClient` writes
        // nothing else. On failure (invalid `hwnd`) it returns FALSE and leaves
        // `point` unchanged.
        let converted = unsafe { ScreenToClient(hwnd, &raw mut point) };
        if !converted.as_bool() {
            return None;
        }
        let reading = WheelReading {
            axis,
            distance: wheel_distance(wparam),
            position: (f64::from(point.x), f64::from(point.y)),
            scale: scale_factor,
            time: EventTime::from_nanos(time),
            modifiers: message_modifiers(),
        };
        registry.borrow().wheel(&reading)
    }

    // ============================================================================
    // Keyboard events (simple wrappers)
    // ============================================================================

    /// A key message's `WPARAM` and `LPARAM`, decoded once.
    #[derive(Clone, Copy, Debug)]
    pub struct KeyMessage {
        /// The virtual key.
        pub vk: u16,
        /// The scancode, without its extended prefix.
        pub scan_code: u16,
        /// Whether the scancode has the `E0` prefix.
        pub extended: bool,
        /// Whether the key was already down (a keydown's auto-repeat).
        pub repeat: bool,
    }

    impl KeyMessage {
        /// The key message whose parameters are `wparam` and `lparam`; a key
        /// message's `WPARAM` is a 16-bit virtual key.
        pub fn new(wparam: WPARAM, lparam: LPARAM) -> Self {
            let (scan_code, extended, repeat) = keys::parse_key_lparam(lparam.0);
            Self {
                vk: wparam.0 as u16,
                scan_code,
                extended,
                repeat,
            }
        }
    }

    /// Convert WM_KEYDOWN to W3C KeyboardEvent.
    ///
    /// `translated_text` is the drained `WM_CHAR` burst for this keydown (see
    /// `window_proc`'s `WM_KEYDOWN` arm and `crate::input::keys`'s module doc
    /// for the pairing model); when present and typeable it becomes the event's
    /// `Key::Character`, otherwise the layout-independent virtual-key fallback
    /// applies. `time` is the message's generation time on the shared epoch
    /// ([`MessageClock::message_time`]), so a key and a click queued around it
    /// keep their order.
    pub fn key_down_event(message: KeyMessage, stroke: Keystroke, time: u64) -> PlatformInput {
        let KeyMessage {
            vk,
            scan_code,
            extended,
            repeat: is_repeat,
        } = message;
        let (dead, translated_text) = match stroke {
            Keystroke::Dead(accent) => (Some(accent), None),
            Keystroke::Text(text) => (None, text),
        };

        let modifiers = message_modifiers();
        let fallback = keys::vk_to_key(vk, modifiers.contains(KeyboardModifiers::SHIFT));
        let code = keys::scancode_to_code(scan_code, extended);
        // A dead key with nothing typed yet is reported as one, not as its
        // unshifted fallback character: otherwise a shortcut bound to that
        // character fires while the user composes an accented letter. Its second
        // press (or a space after it) types the accent itself and arrives as text.
        let key = if let Some(accent) = dead {
            Key::Dead(accent)
        } else {
            keys::key_for_keydown(
                fallback,
                translated_text,
                modifiers.contains(KeyboardModifiers::ALT),
                modifiers.contains(KeyboardModifiers::CONTROL),
                code,
            )
        };

        let press = if is_repeat {
            KeyPress::AutoRepeat
        } else {
            KeyPress::First
        };
        PlatformInput::Keyboard(
            KeyEvent::new(
                KeyState::Down(press),
                key,
                code,
                EventTime::from_nanos(time),
            )
            .with_location(keys::location_for_code(code))
            .with_modifiers(modifiers),
        )
    }

    /// Convert WM_KEYUP to W3C KeyboardEvent.
    ///
    /// No `WM_CHAR` pairs with a keyup, so the key is always the virtual-key
    /// fallback — for a letter that is its shift-respecting character, for OEM
    /// punctuation the US-layout position. Consumers that type text act on
    /// `KeyState::Down` only, so this asymmetry never reaches a text field.
    /// The release of a dead key reports its press's `Key::Dead`: the window's
    /// `PressedAs` ledger gives it the key its press named. `time` is the
    /// message's, as for [`key_down_event`].
    pub fn key_up_event(message: KeyMessage, time: u64) -> PlatformInput {
        let KeyMessage {
            vk,
            scan_code,
            extended,
            ..
        } = message;

        let modifiers = message_modifiers();
        let key = keys::vk_to_key(vk, modifiers.contains(KeyboardModifiers::SHIFT));
        let code = keys::scancode_to_code(scan_code, extended);

        PlatformInput::Keyboard(
            KeyEvent::new(KeyState::Up, key, code, EventTime::from_nanos(time))
                .with_location(keys::location_for_code(code))
                .with_modifiers(modifiers),
        )
    }

    /// Build the KeyboardEvent for an out-of-band `WM_CHAR` — one that reached
    /// `window_proc` instead of being drained by a `WM_KEYDOWN` (Alt+numpad
    /// composition, or a directly-sent message). There is no owning physical
    /// key, so it is dispatched as a key-down with `Code::Unidentified` and no
    /// paired key-up; the text lane consumes `Key::Character` on key-down only.
    /// `time` is the message's, as for [`key_down_event`].
    pub fn stray_char_event(text: String, time: u64) -> PlatformInput {
        let modifiers = message_modifiers();

        PlatformInput::Keyboard(
            KeyEvent::new(
                KeyState::Down(KeyPress::Unpaired),
                Key::character(text),
                Code::Unidentified,
                EventTime::from_nanos(time),
            )
            .with_location(keys::CHARACTER_WITHOUT_A_KEY)
            .with_modifiers(modifiers),
        )
    }

    /// What `TranslateMessage` produced for one keydown.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Keystroke {
        /// The drained `WM_CHAR` burst, or `None` for a key with no typeable
        /// translation (navigation keys, Ctrl chords).
        Text(Option<String>),
        /// A dead key: `TranslateMessage` queued `WM_DEADCHAR` (or
        /// `WM_SYSDEADCHAR`) for it on the layer the held modifiers select,
        /// carrying the accent it leaves pending (`None` for a unit that is
        /// no character on its own).
        Dead(Option<char>),
    }

    /// Physical keys currently held down whose press an input method took, by
    /// scancode and extended flag, so each one's release is not delivered
    /// either. Owned per window.
    #[derive(Debug, Default)]
    pub struct HeldKeys(Vec<(u16, bool)>);

    impl HeldKeys {
        pub(super) fn press(&mut self, scan_code: u16, extended: bool) {
            if !self.0.contains(&(scan_code, extended)) {
                self.0.push((scan_code, extended));
            }
        }

        /// Whether the released key was pressed as one of these; forgets it.
        pub(super) fn release(&mut self, scan_code: u16, extended: bool) -> bool {
            let before = self.0.len();
            self.0.retain(|held| *held != (scan_code, extended));
            self.0.len() != before
        }
    }

    #[cfg(test)]
    mod tests;
}

/// The input's reach into a window's input for the tests of this crate's
/// Win32 features, which decode readings into a real window's registry.
#[cfg(all(windows, test))]
pub(crate) mod testing {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};

    use windows::Win32::Foundation::HWND;

    use super::{InputWindow, InputWindows};
    use crate::input::assembly::{Assembled, DecodeError, NativeReading, decode};

    thread_local! {
        /// The input of every class made on this thread.
        static MADE: RefCell<Vec<Weak<InputWindows>>> = const { RefCell::new(Vec::new()) };
    }

    /// Record a class's input, made on this thread.
    pub(super) fn made(input: &Rc<InputWindows>) {
        MADE.with(|made| made.borrow_mut().push(Rc::downgrade(input)));
    }

    /// The input of the window `hwnd` names, from any class made on this
    /// thread.
    pub(super) fn window_input(hwnd: HWND) -> Option<Rc<InputWindow>> {
        MADE.with(|made| {
            made.borrow()
                .iter()
                .filter_map(Weak::upgrade)
                .find_map(|input| input.by_handle(hwnd))
        })
    }

    /// Decode `reading` into the registry of the window `hwnd` names, which
    /// the input holds; the window's surface is the reading's.
    pub(crate) fn decode_into(
        hwnd: HWND,
        reading: NativeReading,
    ) -> Result<Assembled, DecodeError> {
        let input = window_input(hwnd).expect("the window's input");
        decode(
            &mut input.registry.borrow_mut(),
            &reading.on(super::raw::SURFACE),
        )
    }
}

#[cfg(all(windows, test))]
mod tests;

/// The client pointer message a non-client one over a caption button the
/// application draws stands for ([`caption`]), `None` for any other message:
/// the hit-test code is the high word of its `wParam`.
#[cfg(windows)]
fn caption_pointer(msg: u32, wparam: WPARAM) -> Option<u32> {
    caption::client_message(msg, ((wparam.0 >> 16) & 0xffff) as u32)
}
