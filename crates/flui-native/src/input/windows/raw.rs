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
//!   Win32 advances as each input message is retrieved: the state that held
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
            GetCapture, GetKeyState, GetKeyboardLayout, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
            ReleaseCapture, SetCapture, ToUnicodeEx, VK_SHIFT,
        },
        WindowsAndMessaging::{
            GetMessageTime, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
            WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
        },
    },
};

use crate::input::assembly::{
    Assembled, ClickSettings, ClockChoice, ContactRegistry, CounterAnchor, DecodeError,
    NativeCancel, NativeClock, NativeDevice, NativeReading, NativeSurface, NativeTime, QpcTicks,
    ReadingAction, ReadingTime, WheelAxis, WheelReading, decode,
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
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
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
        PointerEvent::Down(press) | PointerEvent::ButtonChange(ButtonChange::Pressed(press)) => {
            press.sample.time
        }
        PointerEvent::Up(release) | PointerEvent::ButtonChange(ButtonChange::Released(release)) => {
            release.sample.time
        }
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
use super::keys::{self, MOUSE_BUTTONS};
use crate::input::keys::location_for_code;
use crate::input::physical_keys::code_of_scan_code;
use crate::owner::windows::control::OwnerPreferences;
use crate::owner::windows::{get_x_lparam, get_y_lparam};
use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::PlatformInput;

/// The surface of the window itself: a Win32 registry serves one window, and the popups of it.
pub(crate) const SURFACE: NativeSurface = NativeSurface(0);

/// What of a window a message is for, the window itself or a popup of it, and where its content
/// starts in the client area of the `HWND` the message is sent to.
#[derive(Clone, Copy)]
pub(super) struct Origin {
    pub(super) surface: NativeSurface,
    /// In device pixels: the room a popup keeps around its page for its shadow.
    pub(super) corner: POINT,
}

impl Origin {
    /// The window, whose content is its client area.
    pub(super) const WINDOW: Self = Self {
        surface: SURFACE,
        corner: POINT { x: 0, y: 0 },
    };

    /// The point of a client message's `lparam` in the content.
    fn point(self, lparam: LPARAM) -> (f64, f64) {
        self.of_client(POINT {
            x: get_x_lparam(lparam),
            y: get_y_lparam(lparam),
        })
    }

    fn of_client(self, client: POINT) -> (f64, f64) {
        (
            f64::from(client.x) - f64::from(self.corner.x),
            f64::from(client.y) - f64::from(self.corner.y),
        )
    }
}

/// What a legacy mouse message is read at.
#[derive(Clone, Copy)]
pub(super) struct ReadAt {
    pub(super) origin: Origin,
    pub(super) scale: DevicePixelRatio,
    /// The time of the message, on the event clock.
    pub(super) time: u64,
}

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

/// Where the `WM_POINTER` id `raw` is on the screen, in device pixels; `None` for a stale or
/// invented id.
pub(super) fn pointer_position(raw: u32) -> Option<windows::Win32::Foundation::POINT> {
    use windows::Win32::UI::Input::Pointer::{GetPointerInfo, POINTER_INFO};
    let mut info = POINTER_INFO::default();
    // SAFETY: as above.
    unsafe { GetPointerInfo(raw, &raw mut info) }.ok()?;
    Some(info.ptPixelLocation)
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
    use windows::Win32::UI::{Controls::POINTER_DEVICE_INFO, Input::Pointer::GetPointerDevices};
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
// The translation decisions for keys (vk -> Key fallback, scan code -> Code,
// the WM_CHAR merge) are pure functions in `keys` and `input::physical_keys`, where their
// tests execute on every host; this file only unpacks the Win32 message
// parameters and feeds them through. The WM_CHAR pairing model is documented
// on that module.

/// What `GetKeyState` says of the virtual key `key` as of the message being
/// processed.
fn state_in_queue(key: u16) -> i16 {
    // SAFETY: `GetKeyState` takes a plain virtual-key code and reads only the
    // calling thread's queue-synchronized key state; no pointers are involved.
    unsafe { GetKeyState(i32::from(key)) }
}

/// Whether `key` was down when the message being processed was generated.
fn key_down_in_queue(key: u16) -> bool {
    state_in_queue(key) < 0
}

/// The modifiers held, and the locks on, when the message being processed was
/// generated (see the module doc for why this is not `GetAsyncKeyState`).
pub(super) fn message_modifiers() -> KeyboardModifiers {
    keys::modifiers_of_key_states(state_in_queue)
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
/// the event. That makes this stateless, unlike winit's Windows backend, which has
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
/// sequence, its moves and its release, reaches this window even when the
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
/// the last release, the one that makes [`release_capture_after`] let go,
/// every button there is up. Another window, a modal loop or `WM_CANCELMODE`
/// taking the capture mid-drag leaves a button down, and without the cancel
/// this window would never see that sequence's release.
pub(super) fn capture_changed_input(
    hwnd: HWND,
    lparam: LPARAM,
    time: u64,
    registry: &RefCell<ContactRegistry>,
    surface: NativeSurface,
) -> Vec<PlatformInput> {
    let gaining = HWND(lparam.0 as *mut core::ffi::c_void);
    let held = MOUSE_BUTTONS
        .iter()
        .any(|codes| key_down_in_queue(codes.virtual_key));
    if gaining == hwnd || !held {
        return Vec::new();
    }
    registry.borrow_mut().cancel_contact(
        surface,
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
    at: ReadAt,
) -> NativeReading {
    let (x, y) = at.origin.point(lparam);
    NativeReading::new(
        MOUSE_CONTACT,
        PointerKind::Mouse,
        action,
        ReadingTime::epoch(EventTime::from_nanos(at.time)),
    )
    .on(at.origin.surface)
    .at_device(x, y, at.scale)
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
    at: ReadAt,
) -> Assembled {
    let action = if is_down {
        ReadingAction::Press(button)
    } else {
        ReadingAction::Release(button)
    };
    let reading = legacy_mouse_reading(action, wparam, lparam, at);
    decode(&mut registry.borrow_mut(), &reading).unwrap_or_else(DecodeError::into_inputs)
}

/// Assemble a `WM_MOUSEMOVE`.
pub(super) fn mouse_move_input(
    registry: &RefCell<ContactRegistry>,
    wparam: WPARAM,
    lparam: LPARAM,
    at: ReadAt,
) -> Assembled {
    let reading = legacy_mouse_reading(ReadingAction::Move, wparam, lparam, at);
    decode(&mut registry.borrow_mut(), &reading).unwrap_or_else(DecodeError::into_inputs)
}

/// The primary mouse leaving at the point last delivered: the hover a
/// caption button saw of it ends where the application hears no message.
pub(super) fn mouse_leave_input(
    registry: &RefCell<ContactRegistry>,
    surface: NativeSurface,
    time: u64,
) -> Assembled {
    let reading = NativeReading::new(
        MOUSE_CONTACT,
        PointerKind::Mouse,
        ReadingAction::Leave,
        ReadingTime::epoch(EventTime::from_nanos(time)),
    )
    .on(surface)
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
        .filter(|codes| key_down_in_queue(codes.virtual_key))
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
/// DPI-scales it: otherwise scroll hit-testing targets the wrong child
/// whenever the window's client origin is not the desktop origin.
///
/// Win32's vertical sign (positive = wheel rotated away from the user) is the
/// inverse of the cross-backend convention (positive = content scrolls
/// down) and its horizontal sign (positive = tilted right) already matches it;
/// `crate::input::scroll` holds the sign and unit table with citations.
pub(super) fn mouse_wheel_input(
    registry: &RefCell<ContactRegistry>,
    hwnd: HWND,
    axis: WheelAxis,
    wparam: WPARAM,
    lparam: LPARAM,
    at: ReadAt,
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
        position: at.origin.of_client(point),
        scale: at.scale,
        time: EventTime::from_nanos(at.time),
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
    ///
    /// A key a program sends by its virtual key alone (`SendInput`) carries no
    /// scancode: the key is then the one the thread's layout has that virtual
    /// key on.
    pub fn new(wparam: WPARAM, lparam: LPARAM) -> Self {
        let vk = wparam.0 as u16;
        let (mut scan_code, mut extended, repeat) = keys::parse_key_lparam(lparam.0);
        if scan_code == 0 {
            // SAFETY: plain numbers in and out; it reads the calling thread's
            // keyboard layout.
            let mapped = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) };
            let (mapped, mapped_extended) = keys::mapped_scan_code(mapped);
            (scan_code, extended) = (mapped, extended || mapped_extended);
        }
        Self {
            vk,
            scan_code,
            extended,
            repeat,
        }
    }
}

/// What the thread's layout puts on `message` on the Shift level when `shift`
/// is held, preserving any pending dead key (`KEEP_DEAD_KEY`). Used for
/// layout-dependent chords (`is_named_by_layout`) and `WM_KEYUP` on letters
/// and punctuation so non-Latin layouts report matching `Key` values on press
/// and release.
fn layout_character(message: KeyMessage, shift: bool) -> Option<Key> {
    /// Leaves the thread's pending dead key alone (Windows 10 1607 and later; a
    /// chord ends one by itself on an earlier release).
    const KEEP_DEAD_KEY: u32 = 1 << 2;
    let mut state = [0_u8; 256];
    if shift {
        state[usize::from(VK_SHIFT.0)] = 0x80;
    }
    let mut typed = [0_u16; 8];
    // SAFETY: live locals of the sizes the call takes, whose lengths the
    // binding passes; the layout is the calling thread's own.
    let units = unsafe {
        ToUnicodeEx(
            u32::from(message.vk),
            u32::from(message.scan_code),
            &state,
            &mut typed,
            KEEP_DEAD_KEY,
            Some(GetKeyboardLayout(0)),
        )
    };
    let count = usize::try_from(units.unsigned_abs()).ok()?;
    let text = keys::wm_char_text(typed.get(..count)?)?;
    // An accent that waits and does not join the key comes first.
    text.chars()
        .next_back()
        .map(|own| Key::character(own.to_string()))
}

fn typed_without_control(message: KeyMessage, shift: bool) -> Option<Key> {
    if !keys::is_named_by_layout(message.vk) {
        return None;
    }
    layout_character(message, shift)
}

/// Convert WM_KEYDOWN to W3C KeyboardEvent.
///
/// `translated_text` is the drained `WM_CHAR` burst for this keydown (see
/// `window_proc`'s `WM_KEYDOWN` arm and `crate::input::keys`'s module doc
/// for the pairing model); when present and typeable it becomes the event's
/// `Key::Character`, otherwise the virtual-key fallback, a punctuation key by the layout,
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
    let shift = modifiers.contains(KeyboardModifiers::SHIFT);
    let code = code_of_scan_code(scan_code, extended);
    // A dead key with nothing typed yet is reported as one, not as its
    // unshifted fallback character: otherwise a shortcut bound to that
    // character fires while the user composes an accented letter. Its second
    // press (or a space after it) types the accent itself and arrives as text.
    let key = if let Some(accent) = dead {
        Key::Dead(accent)
    } else if let Some(text) = translated_text {
        Key::character(text)
    } else {
        let fallback =
            typed_without_control(message, shift).unwrap_or_else(|| keys::vk_to_key(vk, shift));
        keys::key_for_keydown(
            fallback,
            None,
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
        .with_location(location_for_code(code))
        .with_modifiers(modifiers),
    )
}

/// The press of the Print Screen key whose release is `message`: Windows keeps
/// the press for its screenshot and sends the release alone, as GLFW 3.4
/// (`win32_window.c`, "Key down is not reported for the Print Screen key") and
/// SDL 3 (`SDL_windowsevents.c`) answer with a press of their own.
pub(super) fn print_screen_press(message: KeyMessage, time: u64) -> PlatformInput {
    let press = KeyMessage {
        repeat: false,
        ..message
    };
    key_down_event(press, Keystroke::Text(None), time)
}

/// Convert WM_KEYUP to W3C KeyboardEvent.
///
/// No `WM_CHAR` pairs with a keyup, so the key is always the virtual-key
/// fallback: for a letter that is its shift-respecting character, for OEM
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
    let shift = modifiers.contains(KeyboardModifiers::SHIFT);
    let key = (keys::is_named_by_layout(vk) || (0x41..=0x5A).contains(&vk))
        .then(|| layout_character(message, shift))
        .flatten()
        .unwrap_or_else(|| keys::vk_to_key(vk, shift));
    let code = code_of_scan_code(scan_code, extended);

    PlatformInput::Keyboard(
        KeyEvent::new(KeyState::Up, key, code, EventTime::from_nanos(time))
            .with_location(location_for_code(code))
            .with_modifiers(modifiers),
    )
}

/// Build the KeyboardEvent for an out-of-band `WM_CHAR`, one that reached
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
