//! What the owner's loop waits in: its wake event, a message, room in the swap
//! chain of a window whose paint it holds back ([`super::room`]) or its next
//! deadline, whichever comes first.
//!
//! The timeout of `MsgWaitForMultipleObjectsEx` is counted in ticks of the
//! system clock, 15.6 ms apart unless a program asked for a faster clock, so
//! a 3 ms deadline waited for that way ends a whole frame late. A waitable
//! timer created with `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (Windows 10
//! 1803 and later) fires within about a millisecond of its due time, and the
//! kernel speeds its clock up only right before a timer is due
//! ([High-Resolution Timers][docs]), so a distant deadline costs no power.
//! The process-wide `timeBeginPeriod` would keep the clock fast throughout.
//!
//! [docs]: https://learn.microsoft.com/windows-hardware/drivers/kernel/high-resolution-timers

use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::time::Duration;

use smallvec::SmallVec;
use windows::Win32::{
    Foundation::{HANDLE, WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::SystemServices::MAXIMUM_WAIT_OBJECTS,
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CREATE_WAITABLE_TIMER_MANUAL_RESET,
        CreateWaitableTimerExW, INFINITE, SYNCHRONIZATION_SYNCHRONIZE, SetWaitableTimer,
        TIMER_MODIFY_STATE,
    },
    UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE,
        PM_QS_PAINT, PM_QS_POSTMESSAGE, PM_QS_SENDMESSAGE, PM_REMOVE, PeekMessageW,
        PostQuitMessage, QS_ALLINPUT, QS_INPUT, QS_SENDMESSAGE, QUEUE_STATUS_FLAGS,
        TranslateMessage, WM_QUIT,
    },
};
use windows::core::PCWSTR;

/// What ended a [`DeadlineWait::wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeReason {
    /// The owner's wake event was set.
    Owner,
    /// The signal of this place among the ones waited on came, and the wait
    /// took what it gave.
    Signal(usize),
    /// The thread's queue holds a message.
    Message,
    /// The deadline came.
    Deadline,
}

/// The wait of one owner thread, with the timer it arms for a deadline.
pub(crate) struct DeadlineWait {
    /// `None` where the system has no such timer (before Windows 10 1803) or
    /// refused one: a deadline is then waited for as a timeout.
    timer: Option<OwnedHandle>,
}

impl DeadlineWait {
    pub(crate) fn new() -> Self {
        // SAFETY: an unnamed, non-inheritable timer, made without pointers of
        // the caller's.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION | CREATE_WAITABLE_TIMER_MANUAL_RESET,
                (TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE).0,
            )
        };
        let timer = match timer {
            // SAFETY: a successful call hands over this unique handle, which
            // `OwnedHandle` closes once.
            Ok(timer) => Some(unsafe { OwnedHandle::from_raw_handle(timer.0) }),
            Err(error) => {
                tracing::info!(%error, "deadlines are kept to the system clock's ticks");
                None
            }
        };
        Self { timer }
    }

    /// Wait until `wake` is set, one of `signals` comes, a message waits in the
    /// thread's queue or `deadline` comes; without a deadline, only for the
    /// others. Only the first [`MAX_SIGNALS`] are waited on. It never returns
    /// [`WakeReason::Deadline`] before the timer's due time, but the due time is
    /// counted on another clock than `Instant`, so the caller asks again whether
    /// the deadline came.
    pub(crate) fn wait(
        &self,
        wake: HANDLE,
        signals: &[HANDLE],
        deadline: Option<web_time::Instant>,
    ) -> windows::core::Result<WakeReason> {
        let remaining = deadline
            .map(|deadline| deadline.saturating_duration_since(web_time::Instant::now()))
            // Past already: what waits is looked at without a timer.
            .map(|remaining| (remaining, self.arm(remaining)));
        let mut handles = SmallVec::<[HANDLE; 8]>::new();
        handles.push(wake);
        handles.extend(signals.iter().take(MAX_SIGNALS).copied());
        let signals = handles.len() - 1;
        let timeout = match remaining {
            None => INFINITE,
            Some((_, Some(timer))) => {
                handles.push(timer);
                INFINITE
            }
            Some((remaining, None)) => timeout_milliseconds(remaining),
        };
        wake_reason(
            wait_for(&handles, timeout, QS_ALLINPUT),
            handles.len(),
            signals,
        )
    }

    /// Set the timer to fire `remaining` from now, replacing what an earlier
    /// wait set, and hand it out to wait on. `None` when nothing remains or
    /// there is no timer to set. Set again for every wait, although the
    /// deadline may not have moved: the due time leaves out the time the
    /// computer sleeps, which `Instant` counts.
    fn arm(&self, remaining: Duration) -> Option<HANDLE> {
        let timer = HANDLE(self.timer.as_ref()?.as_raw_handle());
        // In units of 100 ns, rounded up so that it never fires early;
        // negative is Win32's mark of a relative time.
        let units = i64::try_from(remaining.as_nanos().div_ceil(100)).unwrap_or(i64::MAX);
        if units == 0 {
            return None;
        }
        let due = -units;
        // SAFETY: `self.timer` owns the handle, live for the call, with the
        // right to be set; `due` is a live local the call only reads; there is
        // no completion routine.
        match unsafe { SetWaitableTimer(timer, &raw const due, 0, None, None, false) } {
            Ok(()) => Some(timer),
            Err(error) => {
                tracing::warn!(%error, "a deadline is kept to the system clock's ticks");
                None
            }
        }
    }
}

/// The most signals one wait takes: Win32's limit, less the wake, the timer and
/// the thread's queue.
const MAX_SIGNALS: usize = MAXIMUM_WAIT_OBJECTS as usize - 3;

/// Wait for one of `handles`, input of the kinds `input` names or the timeout.
fn wait_for(handles: &[HANDLE], milliseconds: u32, input: QUEUE_STATUS_FLAGS) -> WAIT_EVENT {
    // SAFETY: the caller keeps every handle open for the call. The wait takes
    // no message from the queue and calls no window procedure.
    unsafe { MsgWaitForMultipleObjectsEx(Some(handles), milliseconds, input, MWMO_INPUTAVAILABLE) }
}

/// One step of a wait for `signal` inside a call the thread cannot return from
/// yet: sleep until it is set, a message comes or `timeout` ends, and run the
/// message as the thread's loop would, a call to one of its COM objects
/// included. What the user does with the pointer, the pen and the keyboard stays in
/// the queue, for the loop the thread returns to: a press taken here could start a
/// drag, a move or a menu, whose own loop keeps the call for as long as the user
/// likes. A global shortcut is a posted message and runs. A message may run any code
/// for after each step. `false` when there is nothing left to wait for: the time
/// is up, the wait failed, or the thread was asked to quit, which is left for its
/// loop to see.
///
/// COM's own wait, `CoWaitForMultipleHandles`, leaves the choice of messages to COM.
pub(crate) fn wait_running_messages(signal: HANDLE, timeout: Duration) -> bool {
    if timeout.is_zero() {
        return false;
    }
    let outcome = wait_for(
        &[signal],
        timeout_milliseconds(timeout),
        QUEUE_STATUS_FLAGS(QS_ALLINPUT.0 & !QS_INPUT.0),
    );
    match wake_reason(outcome, 1, 0) {
        Ok(WakeReason::Owner | WakeReason::Signal(_)) => return true,
        Ok(WakeReason::Message) => {}
        Ok(WakeReason::Deadline) => return false,
        Err(error) => {
            tracing::warn!(%error, "a wait inside a call of the owner thread ended early");
            return false;
        }
    }
    let mut message = MSG::default();
    // SAFETY: `message` is a live local the peek fills before it is dispatched,
    // on the thread that took it; no pointer into it outlives a call.
    unsafe {
        // Calls to the thread's COM objects are posted messages; timers and global
        // shortcuts are taken with them.
        let kinds = PM_REMOVE | PM_QS_PAINT | PM_QS_POSTMESSAGE | PM_QS_SENDMESSAGE;
        if PeekMessageW(&raw mut message, None, 0, 0, kinds).as_bool() {
            if message.message == WM_QUIT {
                PostQuitMessage(message.wParam.0 as i32);
                return false;
            }
            // A key another program posted, whose character the window looks for.
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
    true
}

/// Wait at most `timeout` for `signal`, or until another thread sends a message
/// to this thread's windows, which [`serve_sent_messages`] then handles: this
/// handles none, so the caller can keep what the wait brought first. Answers
/// whether `signal` ended it.
///
/// A DXGI call on another thread can send a message to the thread its window was
/// made on and block until it is handled, so a plain wait for what that call
/// leads to would wait for itself (Microsoft's "DXGI: multithread
/// considerations").
pub(crate) fn wait_until_sent_message(signal: HANDLE, timeout: Duration) -> bool {
    // Messages already waiting end it too, by `MWMO_INPUTAVAILABLE`.
    wait_for(&[signal], timeout_milliseconds(timeout), QS_SENDMESSAGE) == WAIT_OBJECT_0
}

/// Handle the messages other threads sent to this thread's windows: their
/// procedures run, with whatever handler of the application they reach, while a
/// posted message, input or a timer stays queued for the loop.
pub(crate) fn serve_sent_messages() {
    let mut message = MSG::default();
    // SAFETY: `message` is a live local. The peek calls the procedures of every
    // sent message waiting and removes nothing else from the queue.
    let _ = unsafe {
        PeekMessageW(
            &raw mut message,
            None,
            0,
            0,
            PM_NOREMOVE | PM_QS_SENDMESSAGE,
        )
    };
}

/// What `outcome` says of a wait on `handles` handles, of which `signals` follow
/// the wake and any other is the timer: the index of the one that ended it,
/// their number for a message, or the timeout.
fn wake_reason(
    outcome: WAIT_EVENT,
    handles: usize,
    signals: usize,
) -> windows::core::Result<WakeReason> {
    if outcome == WAIT_FAILED {
        return Err(windows::core::Error::from_thread());
    }
    if outcome == WAIT_TIMEOUT {
        return Ok(WakeReason::Deadline);
    }
    match outcome.0.wrapping_sub(WAIT_OBJECT_0.0) as usize {
        0 => Ok(WakeReason::Owner),
        index if index <= signals => Ok(WakeReason::Signal(index - 1)),
        index if index == handles => Ok(WakeReason::Message),
        index if index < handles => Ok(WakeReason::Deadline),
        // An abandoned mutex, which no handle is.
        _ => Err(windows::core::Error::new(
            windows::Win32::Foundation::E_UNEXPECTED,
            format!("the message wait ended with {:#x}", outcome.0),
        )),
    }
}

/// `duration` as a Win32 timeout: rounded up to a whole millisecond, so a
/// shorter one does not spin, and never [`INFINITE`].
pub(crate) fn timeout_milliseconds(duration: Duration) -> u32 {
    let milliseconds = duration.as_nanos().div_ceil(1_000_000);
    u32::try_from(milliseconds.min(u128::from(INFINITE - 1)))
        .expect("BUG: a bounded timeout fits u32")
}

#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, IsWindow, MSG, PM_NOREMOVE, PM_REMOVE,
        PeekMessageW, PostMessageW, PostQuitMessage, PostThreadMessageW, SMTO_NORMAL,
        SendMessageTimeoutW, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_QUIT,
    };

    use windows::core::w;

    use super::super::com_apartment::ComApartment;
    use super::super::control::wake::OwnerWake;
    use super::super::modal_loop::dispatch_posted_messages;
    use super::{DeadlineWait, WakeReason, timeout_milliseconds, wait_running_messages};

    /// The waits a host may have: with its timer, and with the timeout alone.
    fn waits() -> [(&'static str, DeadlineWait); 2] {
        [
            ("with the timer", DeadlineWait::new()),
            ("with the timeout", DeadlineWait { timer: None }),
        ]
    }

    fn peek() -> bool {
        let mut msg = MSG::default();
        // SAFETY: `msg` is a live local the call fills; the thread has no
        // window, so no procedure runs.
        unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool()
    }

    /// The system clock's tick is 15.6 ms: a wait counted in ticks ends a
    /// 3.2 ms deadline 12 ms late, past a whole frame at 120 Hz. The timer is
    /// documented to fire within about a millisecond of its due time, and the
    /// bar leaves another for the thread to be scheduled. The median of the
    /// run is held, not its maximum: a loaded machine preempts any one wait.
    #[test]
    fn a_short_deadline_is_met_without_waiting_for_a_clock_tick() {
        const BAR: Duration = Duration::from_millis(2);
        let wake = OwnerWake::try_new().expect("a wake event");
        let wait = DeadlineWait::new();
        assert!(wait.timer.is_some(), "Windows 10 1803 has the timer");
        let mut late: Vec<Duration> = (0..101)
            .map(|_| {
                let deadline = web_time::Instant::now() + Duration::from_micros(3_200);
                let wake_reason = wait
                    .wait(wake.handle(), &[], Some(deadline))
                    .expect("a wait");
                assert_eq!(wake_reason, WakeReason::Deadline);
                web_time::Instant::now().saturating_duration_since(deadline)
            })
            .collect();
        late.sort_unstable();
        let median = late[late.len() / 2];
        assert!(
            median <= BAR,
            "half the deadlines came {median:?} late or later"
        );
    }

    /// The wake and a message end a wait whose deadline is far, with the
    /// timer among the handles and without it, and a deadline that passed
    /// does not hide either.
    #[test]
    fn a_wake_and_a_message_end_the_wait_before_the_deadline() {
        let far = Duration::from_mins(1);
        for (kind, wait) in waits() {
            for (case, ahead) in [
                ("none", None),
                ("far", Some(far)),
                ("now", Some(Duration::ZERO)),
            ] {
                let deadline = ahead.map(|ahead| web_time::Instant::now() + ahead);
                let wake = OwnerWake::try_new().expect("a wake event");
                while peek() {}

                // SAFETY: the event is `wake`'s, live for the call.
                unsafe { SetEvent(wake.handle()) }.expect("the event is set");
                assert_eq!(
                    wait.wait(wake.handle(), &[], deadline).expect("a wait"),
                    WakeReason::Owner,
                    "{kind}, deadline {case}: the wake"
                );

                // The peek above made the thread its queue. SAFETY: a posted
                // message without pointers, to this thread.
                unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0)) }
                    .expect("a message is posted");
                assert_eq!(
                    wait.wait(wake.handle(), &[], deadline).expect("a wait"),
                    WakeReason::Message,
                    "{kind}, deadline {case}: the message"
                );
                // A message seen but not taken still ends the wait.
                let mut msg = MSG::default();
                // SAFETY: `msg` is a live local the call fills.
                let _ = unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE) };
                assert_eq!(
                    wait.wait(wake.handle(), &[], deadline).expect("a wait"),
                    WakeReason::Message,
                    "{kind}, deadline {case}: the message seen before"
                );
                assert!(peek(), "the wait took no message");
            }
        }
    }

    /// The timer an earlier wait left fired or armed says nothing of the next
    /// wait's deadline.
    #[test]
    fn a_wait_forgets_the_deadline_of_the_one_before() {
        let wait = DeadlineWait::new();
        let wake = OwnerWake::try_new().expect("a wake event");
        while peek() {}
        // SAFETY: the event is `wake`'s, live for the call.
        unsafe { SetEvent(wake.handle()) }.expect("the event is set");
        let soon = web_time::Instant::now() + Duration::from_millis(2);
        assert_eq!(
            wait.wait(wake.handle(), &[], Some(soon)).expect("a wait"),
            WakeReason::Owner
        );
        // The timer fires with nobody waiting on it.
        hold_for(Duration::from_millis(20));
        let later = web_time::Instant::now() + Duration::from_millis(60);
        assert_eq!(
            wait.wait(wake.handle(), &[], Some(later)).expect("a wait"),
            WakeReason::Deadline
        );
        assert!(
            web_time::Instant::now() + Duration::from_millis(5) >= later,
            "the earlier deadline's timer ended the wait"
        );
    }

    /// A wait inside a call runs what the thread's loop would: a message another
    /// thread sends and waits on, a posted one and a timer's. A request to quit
    /// ends it and stays for the loop, as the time does.
    ///
    /// Red-check: wait for the signal alone, and none of them is served.
    /// ```diff windows
    /// src/owner/windows/deadline_wait.rs
    /// -        QUEUE_STATUS_FLAGS(QS_ALLINPUT.0 & !QS_INPUT.0),
    /// +        QUEUE_STATUS_FLAGS(0),
    /// ```
    #[test]
    fn a_wait_inside_a_call_runs_the_threads_messages() {
        let _apartment = ComApartment::enter().expect("an apartment");
        let wake = OwnerWake::try_new().expect("a wake event");
        let ends = |window: HWND| {
            let until = Instant::now() + Duration::from_secs(5);
            // SAFETY: asks about a window by its handle, which may be gone.
            while unsafe { IsWindow(Some(window)) }.as_bool() {
                let left = until.saturating_duration_since(Instant::now());
                assert!(wait_running_messages(wake.handle(), left), "never served");
            }
        };

        let window = message_window();
        let sent = window.0 as usize;
        let sender = std::thread::spawn(move || {
            // SAFETY: the message carries no pointer, and the wait for its
            // answer is bounded.
            unsafe {
                SendMessageTimeoutW(
                    HWND(sent as *mut _),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_NORMAL,
                    5_000,
                    None,
                )
            }
            .0
        });
        ends(window);
        assert_ne!(sender.join().expect("the sender"), 0, "answered in time");

        let window = message_window();
        // SAFETY: a message without pointers, to a window of this thread.
        unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.expect("posted");
        ends(window);

        let window = message_window();
        // SAFETY: the procedure is a function of this module, called on this
        // thread with the window's handle.
        assert_ne!(unsafe { SetTimer(Some(window), 1, 10, Some(close)) }, 0);
        ends(window);

        // SAFETY: the event is `wake`'s, live for the call.
        unsafe { SetEvent(wake.handle()) }.expect("the event is set");
        assert!(wait_running_messages(wake.handle(), Duration::from_secs(5)));
        assert!(!wait_running_messages(
            wake.handle(),
            Duration::from_millis(5)
        ));
        assert!(!wait_running_messages(wake.handle(), Duration::ZERO));

        // SAFETY: asks this thread's own loop to end.
        unsafe { PostQuitMessage(7) };
        // The pacing of a modal loop, which takes posted messages in its place,
        // leaves it there too.
        assert!(!dispatch_posted_messages());
        assert!(!wait_running_messages(
            wake.handle(),
            Duration::from_secs(5)
        ));
        let mut msg = MSG::default();
        // SAFETY: `msg` is a live local the call fills.
        assert!(unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool());
        assert_eq!((msg.message, msg.wParam.0), (WM_QUIT, 7));
    }

    /// A message-only window of a class the system registers, which `WM_CLOSE`
    /// destroys.
    fn message_window() -> HWND {
        // SAFETY: literals for the strings and no parameter.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .expect("a window")
    }

    /// A timer that destroys its window.
    extern "system" fn close(window: HWND, _: u32, _: usize, _: u32) {
        // SAFETY: the window is this thread's own.
        let _ = unsafe { DestroyWindow(window) };
    }

    #[test]
    fn a_timeout_rounds_up_and_is_never_infinite() {
        for (duration, milliseconds) in [
            (Duration::ZERO, 0),
            (Duration::from_nanos(1), 1),
            (Duration::from_millis(3), 3),
            (Duration::from_micros(3_001), 4),
            (Duration::MAX, INFINITE - 1),
        ] {
            assert_eq!(timeout_milliseconds(duration), milliseconds, "{duration:?}");
        }
    }
}
