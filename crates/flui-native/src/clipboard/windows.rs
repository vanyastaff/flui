//! The Win32 clipboard, served by a thread of its own (ADR-0337).
//!
//! Every read and write is a request to the process's clipboard thread,
//! which opens the clipboard with its own message-only window, serves the
//! requests one at a time in the order they were made, and answers each
//! through its resolver. The owner thread only queues: it never waits for
//! another process. The queue, its bounds and what a request nobody serves
//! answers are [`clipboard::lane`](crate::clipboard::lane)'s; what a request
//! does with the open clipboard is `session`'s.
//!
//! Two waits are another process's to end, and both happen on the clipboard
//! thread. `OpenClipboard` fails while another window holds the clipboard
//! open, as clipboard managers and remote-desktop clients do right after
//! every change; the request tries again on the schedule of
//! `clipboard::patience`, pumping the thread's messages between
//! attempts, and is refused with [`ClipboardError::Unavailable`] when its
//! patience runs out. `GetClipboardData` of a format its owner renders only
//! when asked sends that owner `WM_RENDERFORMAT` and waits for the answer:
//! for as long as the owner takes, and thirty seconds for an owner that never
//! answers, after which the read fails with `ERROR_TIMEOUT` and answers
//! [`ClipboardError::Timeout`].

#![expect(
    unsafe_code,
    reason = "calls the operating system directly, which has no safe wrapper"
)]

mod session;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use flui_foundation::panic::FirstPanic;
use flui_platform::capability::Resolver;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardPayloadRead, ClipboardRead, ClipboardWrite,
    ClipboardWritten, Concealment, ExpiryClearing,
};

use windows::{
    Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateEventW, INFINITE, SetEvent},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, HWND_MESSAGE, MSG,
            MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
            RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_QUIT, WNDCLASSW,
        },
    },
    core::w,
};

use self::session::{ClipboardTurn, Stamp};
use crate::clipboard::lane::{
    QueuedRequest, Requests, Task, Turn, clear_before_exit, refuse, report,
};
use crate::clipboard::patience::OpenAttempts;
use crate::host::{ExpiredClear, ExpiredEntry, ExpiringRecord, NativeClipboard};
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::windows::deadline_wait::timeout_milliseconds;

/// The Win32 clipboard: a handle to the process's clipboard thread.
///
/// Stateless: the clipboard is a process-wide resource, so every instance,
/// on any thread, queues to the one thread that opens it.
#[derive(Debug)]
#[non_exhaustive]
pub struct WindowsClipboard;

impl WindowsClipboard {
    /// A handle to the process's clipboard; the clipboard thread starts with
    /// the first request.
    pub fn new() -> Self {
        Self
    }
}

impl Default for WindowsClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::host::Clipboard<crate::owner::windows::WindowsLoop> for WindowsClipboard {
    fn clipboard(_: &crate::owner::windows::WindowsLoop) -> std::rc::Rc<dyn NativeClipboard> {
        std::rc::Rc::new(WindowsClipboard::new())
    }
}

impl NativeClipboard for WindowsClipboard {
    /// Queued to the clipboard thread; answered from there. A read whose
    /// readers all went away is still performed: the handle's shared read
    /// keeps waiting for it, so the thread cannot tell it apart.
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        submit(Task::read_text(answer));
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        submit(Task::read(ask, answer));
    }

    /// Queued to the clipboard thread behind every request made before it,
    /// so a read made after it answers what it wrote. A write is performed
    /// even when nobody waits for its answer.
    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        submit(Task::write(write, answer));
    }

    fn concealment(&self) -> Concealment {
        Concealment::Honored
    }

    /// The window station's clipboard is cleared by sequence number and
    /// ownership, and the Win32 loop hears `WM_WTSSESSION_CHANGE`.
    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::AtTimeAndLock
    }

    /// Queued to the clipboard thread behind every request made before it,
    /// so a clear asked after a write is checked against what that write
    /// left.
    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        submit(Task::clear_expired(entry, answer));
    }

    /// Queued like any clear and waited for: the clipboard thread ends with
    /// the process, and an entry left on the window station's clipboard
    /// outlives it.
    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        clear_before_exit(within, submit)
    }
}

/// Queue a request to the clipboard thread, or refuse it at once: a full queue
/// is worth a retry, a thread that never started or ended is gone for the rest
/// of the run. A refusal settles at the caller's next turn, never inside this
/// call.
fn submit(task: Task) {
    let Some(thread) = ClipboardThread::get() else {
        return refuse(task, ClipboardError::Gone);
    };
    if thread.requests.submit((), task) {
        thread.wake();
    }
}

/// The process's clipboard thread: where requests are sent, and the event
/// that wakes it.
struct ClipboardThread {
    requests: Requests,
    wake: Arc<OwnedHandle>,
}

impl ClipboardThread {
    /// The thread, started on first use and never stopped; `None` if it
    /// could not be started, in which case every request answers
    /// [`ClipboardError::Gone`].
    fn get() -> Option<&'static Self> {
        static THREAD: OnceLock<Option<ClipboardThread>> = OnceLock::new();
        THREAD.get_or_init(Self::spawn).as_ref()
    }

    /// Wake the thread to take the requests sent to it.
    fn wake(&self) {
        // SAFETY: `self.wake` owns the event, live for the call.
        if let Err(error) = unsafe { SetEvent(HANDLE(self.wake.as_raw_handle())) } {
            tracing::error!(%error, "the clipboard thread could not be woken");
        }
    }

    /// Start the thread and wait until its window exists or failed to.
    fn spawn() -> Option<Self> {
        // SAFETY: an unnamed, non-inheritable auto-reset event; no pointers.
        let wake = match unsafe { CreateEventW(None, false, false, None) } {
            // SAFETY: a successful `CreateEventW` hands over this unique
            // handle, which `OwnedHandle` closes once, after both the thread
            // record and the thread have let go of it.
            Ok(event) => Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) }),
            Err(error) => {
                tracing::error!(%error, "failed to create the clipboard thread's event");
                return None;
            }
        };
        let thread_wake = Arc::clone(&wake);
        let (requests, received) = Requests::new();
        let (created, window) = mpsc::sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("flui-clipboard".into())
            .spawn(move || {
                // SAFETY: the window is created on this thread, which pumps
                // its messages from here until the process exits.
                let hwnd = match unsafe { create_owner_window() } {
                    Ok(hwnd) => hwnd,
                    Err(error) => {
                        let _ = created.send(Err(error));
                        return;
                    }
                };
                let _ = created.send(Ok(()));
                serve(hwnd, &thread_wake, &received);
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "failed to spawn the clipboard thread");
            return None;
        }
        // A closed channel means the thread died before reporting; it cannot
        // have created a window that outlives it.
        match window.recv() {
            Ok(Ok(())) => Some(Self { requests, wake }),
            Ok(Err(error)) => {
                tracing::error!(%error, "failed to create the clipboard owner window");
                None
            }
            Err(_) => {
                tracing::error!("the clipboard thread exited before creating its window");
                None
            }
        }
    }
}

/// The clipboard thread's body. Serve the requests in order, each tried
/// until its clipboard opens or its patience runs out, and between attempts
/// wait for the next attempt, a new request or a message, pumping the
/// messages. The owner window must be pumped while it owns the clipboard:
/// another process's `EmptyClipboard` sends it `WM_DESTROYCLIPBOARD` and
/// waits, and so would keep the clipboard it holds open meanwhile. Returns at
/// `WM_QUIT`, which nothing posts while the process lives.
///
/// Everything the thread runs that it does not own is contained: the
/// conversions and `tracing` events of a request (a subscriber is user code)
/// and the delivery of its answer; the window's messages go through
/// `os_entry`. So the loop has no failure to restart from.
fn serve(window: HWND, wake: &OwnedHandle, requests: &Receiver<QueuedRequest>) {
    let mut trying: Option<(Turn, OpenAttempts)> = None;
    let mut expiring = ExpiringRecord::<Stamp>::default();
    loop {
        if !pump_messages() {
            return;
        }
        let mut retry_at = None;
        while let Some((turn, mut attempts)) = trying.take().or_else(|| next_turn(requests)) {
            let Some(mut clipboard) = ClipboardTurn::try_new(window, &mut expiring) else {
                if let Some(at) = attempts.failed(Instant::now()) {
                    trying = Some((turn, attempts));
                    retry_at = Some(at);
                    break;
                }
                turn.refuse(
                    ClipboardError::Unavailable,
                    "another process held the clipboard past this request's patience",
                );
                continue;
            };
            let mut failure = FirstPanic::new();
            let finished_task = turn.run(&mut clipboard, &mut failure);
            // The clipboard closes before the answer is delivered.
            clipboard.close();
            finished_task.hand_over(&mut failure);
            report(failure);
        }
        let timeout = retry_at.map_or(INFINITE, |at| {
            timeout_milliseconds(at.saturating_duration_since(Instant::now()))
        });
        // SAFETY: `wake` is the live event the thread holds a share of; the
        // wait returns for it, a message, or the timeout, each of which the
        // loop handles by trying again.
        let _ = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&[HANDLE(wake.as_raw_handle())]),
                timeout,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
    }
}

/// The next request whose turn is in time, with its attempts to open the
/// clipboard, whose patience counts from now; `None` once the queue is empty.
fn next_turn(requests: &Receiver<QueuedRequest>) -> Option<(Turn, OpenAttempts)> {
    loop {
        let request = requests.try_recv().ok()?;
        let now = Instant::now();
        if let Some(((), turn)) = request.take_turn(now) {
            return Some((turn, OpenAttempts::new(now)));
        }
    }
}

/// Dispatch every message waiting on this thread: `false` once `WM_QUIT`
/// arrives.
fn pump_messages() -> bool {
    let mut message = MSG::default();
    // SAFETY: `message` is a valid, correctly sized `MSG` for both calls.
    unsafe {
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            DispatchMessageW(&raw const message);
        }
    }
    true
}

/// Registers the owner window's class and creates the window on this thread.
///
/// # Safety
///
/// The calling thread must pump messages for as long as the window lives.
unsafe fn create_owner_window() -> windows::core::Result<HWND> {
    let class_name = w!("FLUIClipboardOwner");
    // SAFETY: `class` and the class name it points to outlive the call, and
    // `owner_procedure` implements the window-procedure ABI. This function
    // runs once per process; `ERROR_CLASS_ALREADY_EXISTS` means another copy
    // of this crate in the process registered an equivalent class, which
    // serves just as well.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(owner_procedure),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            let error = windows::core::Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(error);
            }
        }
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("FLUI clipboard owner"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// The owner window's procedure: every message, `WM_DESTROYCLIPBOARD`
/// included, gets the default handling — FLUI keeps no clipboard state to
/// release and never renders formats on demand.
unsafe extern "system" fn owner_procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    os_entry(
        "the clipboard owner's procedure",
        (),
        AfterPanic::Answer(|()| LRESULT(0)),
        // SAFETY: forwards Win32's own arguments unchanged, on the thread
        // Win32 delivers them on.
        || unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    )
}

#[cfg(test)]
mod tests;
