//! The Win32 input: the input messages of FLUI's window class (the mouse and
//! its buttons and wheel, the pointer messages, the keyboard and its
//! characters, the keyboard layout), their decoding (`raw`), what a key
//! message means ([`keys`]) and the precision touchpad
//! (`direct_manipulation`).
//!
//! `InputWindows` is the input's hook on the class, which the Windows host
//! registers beside the window's own: it answers the input messages and the
//! precision touchpad's hit test and pacing timer, and keeps each window's
//! input (`InputWindow`: its message clock, pointer registry, touchpad
//! viewport, hover and the keys a keystroke leaves behind) in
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
pub mod keys;
#[cfg(windows)]
mod native_views;
#[cfg(windows)]
mod popups;
#[cfg(windows)]
mod raw;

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

#[cfg(windows)]
use self::native_views::OfAView;
#[cfg(windows)]
use self::raw::Origin;
use crate::input::assembly::NativeContact;
#[cfg(windows)]
use crate::input::assembly::{Assembled, ContactRegistry, NativeSurface};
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
use flui_foundation::PopupId;
#[cfg(windows)]
use flui_foundation::geometry::{DevicePixelRatio, Point};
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
    /// Its pointer contacts and devices.
    registry: RefCell<ContactRegistry>,
    /// The precision touchpad's DirectManipulation viewport; empty when it
    /// did not initialise (the window then has no precise scrolling or
    /// trackpad gestures), after it failed, or once the window is destroyed.
    touchpad: direct_manipulation::TouchpadSlot,
    /// The high half of a character outside the BMP whose low half comes with
    /// the next message: a `WM_CHAR` with no keydown of its own, or a packet of
    /// a program that types (`keys::join_wm_chars`).
    pending_high_surrogate: Cell<Option<u16>>,
    /// Keys held down that were pressed as a dead key or whose scancode names
    /// no code, with the key each was pressed as, so its repeats and release
    /// carry that key.
    pressed_as: RefCell<crate::input::keys::PressedAs<(u16, bool)>>,
    /// The presses of its keys, which no window system names.
    key_presses: RefCell<crate::input::presses::Presses<()>>,
    /// Whether the Print Screen key is down by a `WM_KEYDOWN`: Windows sends one
    /// only for a key a program sends, and for the key itself its `WM_KEYUP`
    /// alone (`raw::print_screen_press`).
    print_screen_down: Cell<bool>,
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
    /// The popups of the window on the screen, whose input is the window's too.
    popups: RefCell<Vec<popups::PopupInput>>,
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
            touchpad: direct_manipulation::TouchpadSlot::default(),
            pending_high_surrogate: Cell::new(None),
            pressed_as: RefCell::default(),
            key_presses: RefCell::default(),
            print_screen_down: Cell::new(false),
            keys_taken_by_input_method: RefCell::default(),
            popups: RefCell::default(),
            gone: Cell::new(false),
            locked: Cell::new(false),
            raw_absolute: Cell::new(None),
        }
    }

    /// How a legacy mouse message of `time` for the window itself reads.
    fn read_at(&self, time: u64) -> raw::ReadAt {
        raw::ReadAt {
            origin: Origin::WINDOW,
            scale: self.scale_factor(),
            time,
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
            | WindowStep::PopupOpened(_)
            | WindowStep::PopupHidden(_)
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
        if let Some(input) = &input
            && let Some(OfAView(answer)) = input.view_takes(hwnd, msg, wparam, lparam)
        {
            return answer;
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

    fn popup_opened(&self, window: WindowRef, id: PopupId, hwnd: HWND, corner: Point<i32>) {
        if let Some(input) = self.of(window) {
            input.popup_opened(id, hwnd, corner);
        }
    }

    fn popup_closed(&self, window: WindowRef, hwnd: HWND) {
        if let Some(input) = self.of(window) {
            input.popup_closed(hwnd);
        }
    }

    fn popup_message(
        &self,
        window: WindowRef,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        self.of(window)?.popup_message(hwnd, msg, wparam, lparam)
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
                            ctx.read_at(time),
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
                            raw::SURFACE,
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
                    if let Some(ctx) = ctx
                        && let Some(popup) = ctx.popup_under(lparam)
                    {
                        return ctx.popup_message(popup, msg, wparam, lparam);
                    }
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
                            ctx.read_at(time),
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

                        // A key the input method took is its composition,
                        // not a key: nothing is dispatched for it, and no
                        // character is drained, so what a legacy input
                        // method posts for its result arrives as text of
                        // its own (the stray `WM_CHAR` arm).
                        let mut taken = ctx.keys_taken_by_input_method.borrow_mut();
                        if self::keys::taken_by_input_method(key.vk) {
                            taken.press(key.scan_code, key.extended);
                            drop(taken);
                            return Some(DefWindowProcW(hwnd, msg, wparam, lparam));
                        }
                        // A press the application gets is proof the key was
                        // released where its release went unseen.
                        taken.release(key.scan_code, key.extended);
                        drop(taken);
                        if self::keys::is_print_screen(key.vk) {
                            ctx.print_screen_down.set(true);
                        }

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
                        let translated = if owns_burst {
                            let units = drain_translated_chars(hwnd);
                            // Half a character waits for the other half, which
                            // the program that types it sends next.
                            let held = ctx
                                .pending_high_surrogate
                                .take()
                                .filter(|_| self::keys::is_typed_unit(key.vk));
                            let (held, text) = self::keys::join_wm_chars(held, &units);
                            ctx.pending_high_surrogate.set(held);
                            text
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
                            .unwrap_or_else(|| {
                                let units = held.iter().map(|(unit, _)| unit.0 as u16);
                                let letter = || self::keys::letter_under_alt(units);
                                raw::Keystroke::Text(translated.or_else(letter))
                            });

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

                        if self::keys::is_print_screen(key.vk)
                            && !ctx.print_screen_down.replace(false)
                        {
                            let press = ctx.settle_pressed_as(
                                key.scan_code,
                                key.extended,
                                raw::print_screen_press(key, time),
                            );
                            ctx.delivery.dispatch_input(press);
                            if !ctx.is_current() {
                                return Some(LRESULT(0));
                            }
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
                    // A character outside the BMP arrives as two WM_CHARs.
                    if let Some(ctx) = ctx {
                        let (held, text) = self::keys::join_wm_chars(
                            ctx.pending_high_surrogate.take(),
                            &[wparam.0 as u16],
                        );
                        ctx.pending_high_surrogate.set(held);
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
                        let time = ctx.message_clock.message_time();
                        let events = raw::mouse_leave_input(&ctx.registry, raw::SURFACE, time);
                        for event in events {
                            if ctx.registry.borrow().delivers(&event) {
                                ctx.delivery.dispatch_input(event);
                            }
                        }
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
    /// currently being handled: its UTF-16 units, in order.
    ///
    /// Called from `window_proc`'s `WM_KEYDOWN`/`WM_SYSKEYDOWN` arm. The burst
    /// is complete at that point — the message loop runs `TranslateMessage`
    /// before `DispatchMessageW`, so every `WM_CHAR` belonging to this keystroke
    /// (two of them for an astral-plane character) is already posted. Draining
    /// filters exactly `WM_CHAR` for this window: `WM_SYSCHAR` is deliberately
    /// left queued so Alt+mnemonic accelerators still flow to `DefWindowProcW`
    /// (held across the keydown's dispatch: [`take_translated_sys_chars`]),
    /// and `WM_DEADCHAR` is taken separately by [`drain_dead_char`] (the dead-key state
    /// itself stays Windows' business). Empty for a keystroke Windows translates to nothing (a
    /// navigation key).
    pub(super) fn drain_translated_chars(hwnd: HWND) -> Vec<u16> {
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

        units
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
    /// its scancode names no code (`KeyEvent`'s contract), and with the press it is of.
    fn settle_pressed_as(
        &self,
        scan_code: u16,
        extended: bool,
        input: flui_platform::PlatformInput,
    ) -> flui_platform::PlatformInput {
        match input {
            // Scan code 0 names no key: the layout has the virtual key a
            // program sent on none (`VK_PACKET`).
            flui_platform::PlatformInput::Keyboard(event) => {
                let key = (scan_code != 0).then_some((scan_code, extended));
                let event = self.pressed_as.borrow_mut().settle(key, event);
                flui_platform::PlatformInput::Keyboard(match key {
                    Some(key) => self.press_of_key(key, event),
                    None => event,
                })
            }
            other => other,
        }
    }

    /// `event` of `key`, with the press it is of (`Presses::of_key`).
    fn press_of_key(
        &self,
        (scan_code, extended): (u16, bool),
        event: flui_platform::input::keyboard::KeyEvent,
    ) -> flui_platform::input::keyboard::KeyEvent {
        let key = u32::from(scan_code) | u32::from(extended) << 16;
        // None is minted while a message is decoded around this one.
        let minted = || self.registry.try_borrow_mut().ok()?.key_pressed();
        (self.key_presses.borrow_mut()).of_key(key, event, (), |()| true, minted)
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
        track_leave(hwnd, tracking);
        self.set_hovered(true);
        let events = raw::mouse_move_input(&self.registry, wparam, lparam, self.read_at(time));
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
            caption::CaptionPointer::Mouse => raw::mouse_leave_input(
                &self.registry,
                raw::SURFACE,
                self.message_clock.message_time(),
            ),
            caption::CaptionPointer::Pointer(raw) => self.pointer_input(
                hwnd,
                Origin::WINDOW,
                WM_POINTERLEAVE,
                (raw, raw::is_mouse_pointer(raw)),
            ),
        };
        for input in inputs {
            if self.registry.borrow().delivers(&input) {
                self.delivery.dispatch_input(input);
            }
        }
    }

    /// The input `message` of pointer `raw` makes, read before any callback
    /// runs; `mouse` when it is the mouse's.
    fn pointer_input(
        &self,
        hwnd: HWND,
        origin: Origin,
        message: u32,
        pointer: (u32, bool),
    ) -> Assembled {
        let window = raw::pointer::PointerWindow {
            hwnd,
            origin,
            scale: self.scale_factor(),
            clock: &self.message_clock,
            registry: &self.registry,
            takes_whole_frames: !crate::owner::windows::window_chrome()
                .is_some_and(|chrome| chrome.shares_contacts(self.window)),
        };
        let mut reads = self.pointer_reads.take();
        let inputs = reads.input(window, message, pointer);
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
        let inputs = self.pointer_input(hwnd, Origin::WINDOW, message, (raw, mouse));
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
        let mut inputs: Vec<(NativeSurface, PlatformInput)> = Vec::new();
        if wparam.0 == PDC_REMOVAL as usize {
            let (ended, removed) = self.registry.borrow_mut().remove_device(device, time);
            inputs.extend(ended);
            inputs.extend(removed.map(|change| {
                (
                    raw::SURFACE,
                    PlatformInput::Pointer(PointerEvent::DeviceRemoved(change)),
                )
            }));
        } else if wparam.0 == PDC_ARRIVAL as usize
            && let Some(kind) = raw::native_device_kind(HANDLE(lparam.0 as *mut core::ffi::c_void))
        {
            let added = self.registry.borrow_mut().add_device(device, kind, time);
            inputs.extend(added.map(|change| {
                (
                    raw::SURFACE,
                    PlatformInput::Pointer(PointerEvent::DeviceAdded(change)),
                )
            }));
        }
        for (surface, input) in inputs {
            self.deliver_on(surface, input);
        }
    }

    /// End every key press and every open pointer sequence of the window itself (a popup's ends with its popup) and its
    /// touchpad manipulation as
    /// `FocusLost`: the window lost focus or was minimised, so the releases
    /// may never reach it. What still arrives for an ended contact is an
    /// orphan and delivers nothing.
    fn cancel_pointers(&self, hwnd: HWND) {
        use crate::input::assembly::NativeCancel;
        use flui_platform::EventTime;

        // The touchpad first: its manipulation ends through the registry.
        self.cancel_touchpad(hwnd);
        self.key_presses.borrow_mut().keyboard_left(|()| true);
        *self.pressed_as.borrow_mut() = crate::input::keys::PressedAs::default();
        *self.keys_taken_by_input_method.borrow_mut() = raw::HeldKeys::default();
        self.pending_high_surrogate.set(None);
        self.print_screen_down.set(false);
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

/// Ask for the message that says the mouse left the area `tracking` names of `hwnd`, the window of
/// the message being handled. One whose leave cannot be tracked keeps its hover until the next.
#[cfg(windows)]
fn track_leave(hwnd: HWND, tracking: TRACKMOUSEEVENT_FLAGS) {
    let mut leave = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: tracking,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `leave` is a stack local with `cbSize` set, read by the call and not kept.
    let _ = unsafe { TrackMouseEvent(&raw mut leave) };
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
