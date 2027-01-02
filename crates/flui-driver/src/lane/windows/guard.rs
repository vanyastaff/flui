//! The Windows lane's user-activity guard: the low-level mouse and keyboard hooks and raw input
//! from the touch and pen digitizers, on a thread of its own while armed, each event classified
//! by [`LaneKeys::foreign`].
//!
//! A low-level hook procedure receives no context, and a process-global cell to find one would be
//! a trampoline this crate may not hold (ADR-0097). So a hook procedure only posts what it saw to
//! its own thread's queue (the hooks run on the thread that installed them, inside its message
//! loop) and returns; the loop, which owns the state, classifies the posted message. Raw input
//! arrives as `WM_INPUT` on the same queue, at a message-only window of the system's `STATIC`
//! class, and is read before it is dispatched.
//!
//! A guard that cannot watch never reads as one that saw nothing: a watcher gone while armed is
//! reported as foreign input ([`STOPPED_WATCHING`]), and the loop counts the lane's own events
//! coming back through the hooks, so the lane can tell a hook Windows removed (one that answered
//! past `LowLevelHooksTimeout`) from a quiet desktop.
#![expect(
    unsafe_code,
    reason = "Win32 hooks, raw input and a message loop; each call takes plain values or pointers \
              to locals"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RID_DEVICE_INFO, RID_HEADER, RIDEV_INPUTSINK, RIDI_DEVICEINFO, RIDI_DEVICENAME, RIM_TYPEHID,
    RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_INPUT, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT,
};
use windows::core::w;

use crate::error::Result;
use crate::lane::windows::activity::{self, GuardEvent, LaneDevices, LaneKeys, MouseMotion};
use crate::lane::windows::win32::{lane_error, screen_reader_runs};
use crate::lane::{ActivityGuard, ForeignInput};

/// What the mouse hook posts: `WPARAM` the motion and the injected flag, `LPARAM` the extra
/// information.
const SAW_MOUSE: u32 = WM_APP + 1;
/// What the keyboard hook posts: `WPARAM` the virtual key and the injected flag, `LPARAM` as
/// [`SAW_MOUSE`].
const SAW_KEY: u32 = WM_APP + 2;

/// The bit of a posted `WPARAM` that says the event was injected.
const INJECTED: usize = 0x100;

/// How long arming waits for the hooks to be installed.
const ARM_WITHIN: Duration = Duration::from_secs(5);

/// The HID usage page of digitizers, and its touch screen and pen usages.
const DIGITIZER_PAGE: u16 = 0x0D;
const TOUCH_SCREEN: u16 = 0x04;
const PEN: u16 = 0x02;

/// What the guard reports when its watcher is gone while armed: it can no longer tell the
/// person's input from the lane's, which ends the run as the person's input does.
pub const STOPPED_WATCHING: &str = "the user-activity guard stopped watching";

/// The Windows lane's user-activity guard: while armed, a thread of its own watches the
/// low-level mouse and keyboard hooks and the digitizers' raw input, and reports the first input
/// the lane did not send, or that it stopped watching.
#[derive(Debug, Default)]
pub struct WindowsGuard {
    watching: Option<Watch>,
    /// The keys the lane sent under this guard, but for those of the watch that runs: a screen reader
    /// may send one on after the action that sent it ended.
    keys: LaneKeys,
    /// The synthetic devices the lane made, whose raw input is its own.
    devices: LaneDevices,
    reported: bool,
}

#[derive(Debug)]
struct Watch {
    thread_id: u32,
    /// Answers with the keys the lane sent until it ended.
    thread: JoinHandle<LaneKeys>,
    seen: Receiver<String>,
    /// How many of the lane's own `SendInput` events the hooks have seen.
    echoes: Arc<AtomicU64>,
}

/// What the watching thread tells `arm`.
enum Start {
    /// Its id, and with it a queue a quit can be posted to; sent before it installs anything.
    Started(u32),
    /// The hooks and the raw-input window are installed.
    Watching,
    /// Why it could not install them.
    Failed(String),
}

/// Post `WM_QUIT` to the thread `thread_id`; whether it was posted.
fn post_quit(thread_id: u32) -> bool {
    // SAFETY: a thread id and a message with no payload; a thread that already ended makes the
    // post fail.
    unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
}

fn stop(thread_id: u32, thread: JoinHandle<LaneKeys>) -> Option<LaneKeys> {
    let _ = post_quit(thread_id);
    thread.join().ok()
}

impl WindowsGuard {
    /// A guard that is not watching yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the lane notes the synthetic devices it makes.
    pub(crate) fn devices(&self) -> &LaneDevices {
        &self.devices
    }

    /// How many of the lane's own events the hooks have seen since the guard armed.
    pub(crate) fn echoes(&self) -> Option<u64> {
        self.watching
            .as_ref()
            .map(|watch| watch.echoes.load(Ordering::Acquire))
    }

    /// End the watching thread while armed, as a watcher that dies under the guard ends, for the
    /// testing kit; whether there was one to end.
    #[cfg(feature = "testing")]
    pub(crate) fn end_watcher(&self) -> bool {
        self.watching
            .as_ref()
            .is_some_and(|watch| post_quit(watch.thread_id))
    }
}

impl ActivityGuard for WindowsGuard {
    fn arm(&mut self) -> Result<()> {
        self.disarm();
        self.reported = false;
        let (ready, armed) = mpsc::channel::<Start>();
        let (report, seen) = mpsc::channel::<String>();
        let echoes = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&echoes);
        let devices = self.devices.clone();
        let keys = self.keys;
        let thread = thread::Builder::new()
            .name("flui-driver-windows-guard".into())
            .spawn(move || watch(&ready, &report, &counted, &devices, keys))?;
        let deadline = Instant::now() + ARM_WITHIN;
        let mut thread_id = None;
        let failure = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match armed.recv_timeout(left) {
                Ok(Start::Started(id)) => thread_id = Some(id),
                Ok(Start::Watching) => {
                    let thread_id = thread_id.expect("BUG: the watcher sends its id first");
                    self.watching = Some(Watch {
                        thread_id,
                        thread,
                        seen,
                        echoes,
                    });
                    return Ok(());
                }
                Ok(Start::Failed(why)) => {
                    break format!("the user-activity guard could not watch: {why}");
                }
                Err(RecvTimeoutError::Timeout) => {
                    break "the user-activity guard did not start watching in time".to_owned();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    break "the user-activity guard's watcher ended before it watched".to_owned();
                }
            }
        };
        // Nobody waits for the watcher any more: it is told to quit, and one that installs its
        // hooks after this finds its `Watching` undelivered and removes them.
        drop(armed);
        match thread_id {
            Some(id) => {
                let _ = stop(id, thread);
            }
            None => {
                let _ = thread.join();
            }
        }
        Err(lane_error(failure))
    }

    fn foreign_input(&mut self) -> Option<ForeignInput> {
        if self.reported {
            return None;
        }
        let what = match self.watching.as_ref()?.seen.try_recv() {
            Ok(what) => what,
            Err(TryRecvError::Empty) => return None,
            // The watcher is gone while armed: nothing watches the person's input any more.
            Err(TryRecvError::Disconnected) => STOPPED_WATCHING.to_owned(),
        };
        self.reported = true;
        Some(ForeignInput::new(what))
    }

    fn disarm(&mut self) {
        if let Some(watch) = self.watching.take() {
            self.keys = stop(watch.thread_id, watch.thread).unwrap_or(self.keys);
        }
    }
}

impl Drop for WindowsGuard {
    fn drop(&mut self) {
        self.disarm();
    }
}

/// Uninstalls the hooks and destroys the raw-input window when the watching thread ends.
struct InstalledHooks {
    hooks: Vec<HHOOK>,
    window: Option<HWND>,
}

impl Drop for InstalledHooks {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            // SAFETY: a hook this thread installed, removed once.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        if let Some(window) = self.window.take() {
            // SAFETY: the window this thread created, destroyed once on its own thread.
            let _ = unsafe { DestroyWindow(window) };
        }
    }
}

/// The watching thread: make its queue, say its id, install, say it watches, then classify until
/// `WM_QUIT`, and answer with `keys` and those the lane sent meanwhile. A watcher nobody waits for
/// any more removes what it installed and ends.
fn watch(
    ready: &mpsc::Sender<Start>,
    report: &mpsc::Sender<String>,
    echoes: &AtomicU64,
    devices: &LaneDevices,
    mut keys: LaneKeys,
) -> LaneKeys {
    let mut message = MSG::default();
    // SAFETY: `message` is a local; the call makes the thread's queue exist before its id is
    // handed out, so a quit posted right after is not lost.
    let _ = unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_NOREMOVE) };
    // SAFETY: no arguments.
    let thread_id = unsafe { GetCurrentThreadId() };
    if ready.send(Start::Started(thread_id)).is_err() {
        return keys;
    }
    let installed_hooks = match install() {
        Ok(installed_hooks) => installed_hooks,
        Err(why) => {
            let _ = ready.send(Start::Failed(why));
            return keys;
        }
    };
    if ready.send(Start::Watching).is_err() {
        // `arm` gave up waiting: unhook, and end.
        drop(installed_hooks);
        return keys;
    }
    let mut sent = false;
    loop {
        // SAFETY: `message` is a local the call writes; any window of this thread.
        let got = unsafe { GetMessageW(&raw mut message, None, 0, 0) };
        if got.0 == 0 || got.0 == -1 || message.message == WM_QUIT {
            break;
        }
        let mut from = 0;
        let guard_event = match message.message {
            SAW_MOUSE => Some(GuardEvent::Mouse {
                motion: match message.wParam.0 & 0xFF {
                    0 => MouseMotion::Move,
                    1 => MouseMotion::Button,
                    _ => MouseMotion::Wheel,
                },
                injected: message.wParam.0 & INJECTED != 0,
                extra: message.lParam.0.cast_unsigned(),
            }),
            SAW_KEY => Some(GuardEvent::Key {
                key: (message.wParam.0 & 0xFF) as u8,
                injected: message.wParam.0 & INJECTED != 0,
                extra: message.lParam.0.cast_unsigned(),
            }),
            WM_INPUT => digitizer(message.lParam, devices).map(|(guard_event, device)| {
                from = device;
                guard_event
            }),
            _ => None,
        };
        if message.message == WM_INPUT {
            // The raw input's cleanup is the window procedure's (`DefWindowProc`).
            // SAFETY: a message this thread's queue returned.
            unsafe { DispatchMessageW(&raw const message) };
        }
        if let Some(guard_event) = guard_event {
            if activity::is_echo(guard_event) {
                echoes.fetch_add(1, Ordering::AcqRel);
            }
            let foreign = keys.foreign(guard_event, screen_reader_runs());
            if !sent && let Some(what) = foreign {
                let what = device_name(from)
                    .map_or_else(|| what.to_owned(), |device| format!("{what} from {device}"));
                sent = report.send(what).is_ok();
            }
        }
    }
    drop(installed_hooks);
    keys
}

fn install() -> std::result::Result<InstalledHooks, String> {
    let mut installed_hooks = InstalledHooks {
        hooks: Vec::new(),
        window: None,
    };
    // SAFETY: the module of this process, which outlives the hooks.
    let module = unsafe { GetModuleHandleW(None) }
        .map_err(|error| format!("this process's module is unreadable: {error}"))?;
    for (hook, procedure) in [
        (
            WH_MOUSE_LL,
            mouse_hook as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
        ),
        (WH_KEYBOARD_LL, key_hook),
    ] {
        // SAFETY: a low-level hook procedure of this module; low-level hooks run on this thread,
        // inside its message loop, until `InstalledHooks` removes them.
        let handle = unsafe { SetWindowsHookExW(hook, Some(procedure), Some(module.into()), 0) }
            .map_err(|error| format!("a low-level hook could not be installed: {error}"))?;
        installed_hooks.hooks.push(handle);
    }
    // SAFETY: a message-only window of a system class, with no creation data; destroyed by
    // `InstalledHooks` on this thread.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("flui-driver guard"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(module.into()),
            None,
        )
    }
    .map_err(|error| format!("the raw-input window could not be created: {error}"))?;
    installed_hooks.window = Some(window);
    let devices = [TOUCH_SCREEN, PEN].map(|usage| RAWINPUTDEVICE {
        usUsagePage: DIGITIZER_PAGE,
        usUsage: usage,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: window,
    });
    // SAFETY: two fully initialized registrations and the size of one. A desktop without a
    // digitizer still takes the registration.
    unsafe {
        RegisterRawInputDevices(
            &devices,
            u32::try_from(size_of::<RAWINPUTDEVICE>()).expect("BUG: a registration is 16 bytes"),
        )
    }
    .map_err(|error| format!("raw input from digitizers could not be registered: {error}"))?;
    Ok(installed_hooks)
}

/// The low-level mouse hook: post what moved, whether it was injected and its extra information
/// to this thread's own queue, and pass the event on.
unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for a non-negative code, `lparam` points at the event's `MSLLHOOKSTRUCT`,
        // valid for the call.
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let motion: usize = match u32::try_from(wparam.0).unwrap_or(0) {
            WM_MOUSEMOVE => 0,
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => 2,
            _ => 1,
        };
        let injected = if event.flags & LLMHF_INJECTED != 0 {
            INJECTED
        } else {
            0
        };
        // SAFETY: plain values to this thread's own queue.
        let _ = unsafe {
            PostThreadMessageW(
                GetCurrentThreadId(),
                SAW_MOUSE,
                WPARAM(motion | injected),
                LPARAM(event.dwExtraInfo.cast_signed()),
            )
        };
    }
    // SAFETY: the arguments this hook was called with.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// The low-level keyboard hook, as [`mouse_hook`].
unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for a non-negative code, `lparam` points at the event's `KBDLLHOOKSTRUCT`,
        // valid for the call.
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let injected = if event.flags.0 & LLKHF_INJECTED.0 != 0 {
            INJECTED
        } else {
            0
        };
        // SAFETY: plain values to this thread's own queue.
        let _ = unsafe {
            PostThreadMessageW(
                GetCurrentThreadId(),
                SAW_KEY,
                WPARAM(event.vkCode as usize & 0xFF | injected),
                LPARAM(event.dwExtraInfo.cast_signed()),
            )
        };
    }
    // SAFETY: the arguments this hook was called with.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// The digitizer event a `WM_INPUT` carries, and the device it names (0 for none).
fn digitizer(lparam: LPARAM, devices: &LaneDevices) -> Option<(GuardEvent, isize)> {
    let mut header = RAWINPUTHEADER::default();
    let mut size = u32::try_from(size_of::<RAWINPUTHEADER>()).expect("BUG: a header is small");
    // SAFETY: the handle `WM_INPUT` carries, read once before dispatch; `header` is a local of
    // the size passed.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam.0 as *mut core::ffi::c_void),
            RID_HEADER,
            Some((&raw mut header).cast()),
            &raw mut size,
            size,
        )
    };
    if read == u32::MAX || header.dwType != RIM_TYPEHID.0 {
        return None;
    }
    let device = header.hDevice.0 as isize;
    let sender = devices.sender(device);
    let pen = device != 0 && usage(header.hDevice) == Some(PEN);
    Some((GuardEvent::Digitizer { pen, sender }, device))
}

/// The name Windows gives the device `device`, for the person to know what was touched; none for no
/// device, or for one that is gone.
fn device_name(device: isize) -> Option<String> {
    /// The buffer of a name, on the boundary of a pointer.
    #[repr(align(8))]
    struct Name([u16; 256]);

    if device == 0 {
        return None;
    }
    let mut name = Name([0; 256]);
    let mut length = u32::try_from(name.0.len()).expect("BUG: a name's buffer is small");
    // SAFETY: a device handle raw input named; `name` is a local, aligned as the call asks, of the length
    // passed, which counts characters for a name.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            Some(HANDLE(device as *mut core::ffi::c_void)),
            RIDI_DEVICENAME,
            Some(name.0.as_mut_ptr().cast()),
            &raw mut length,
        )
    };
    if read == u32::MAX {
        return None;
    }
    let written = name.0.split(|unit| *unit == 0).next()?;
    (!written.is_empty()).then(|| String::from_utf16_lossy(written))
}

/// The HID usage of the device `device`.
fn usage(device: HANDLE) -> Option<u16> {
    let mut info = RID_DEVICE_INFO {
        cbSize: u32::try_from(size_of::<RID_DEVICE_INFO>()).expect("BUG: the info is small"),
        ..RID_DEVICE_INFO::default()
    };
    let mut size = info.cbSize;
    // SAFETY: a device handle raw input named; `info` is a local of the size passed, its
    // `cbSize` set as the call requires.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            Some(device),
            RIDI_DEVICEINFO,
            Some((&raw mut info).cast()),
            &raw mut size,
        )
    };
    if read == u32::MAX || info.dwType != RIM_TYPEHID {
        return None;
    }
    // SAFETY: a HID device's info, as `dwType` says, fills the union's `hid` member.
    Some(unsafe { info.Anonymous.hid }.usUsage)
}
