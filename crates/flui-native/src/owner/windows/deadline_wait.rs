//! What the owner's loop waits in: its wake event, a message or its next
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

use windows::Win32::{
    Foundation::{HANDLE, WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CREATE_WAITABLE_TIMER_MANUAL_RESET,
        CreateWaitableTimerExW, INFINITE, SYNCHRONIZATION_SYNCHRONIZE, SetWaitableTimer,
        TIMER_MODIFY_STATE,
    },
    UI::WindowsAndMessaging::{MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT},
};
use windows::core::PCWSTR;

/// What ended a [`DeadlineWait::wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Woken {
    /// The owner's wake event was set.
    Owner,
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

    /// Wait until `wake` is set, a message waits in the thread's queue or
    /// `deadline` comes; without a deadline, only for the first two. It never
    /// returns [`Woken::Deadline`] before the timer's due time, but the due
    /// time is counted on another clock than `Instant`, so the caller asks
    /// again whether the deadline came.
    pub(crate) fn wait(
        &self,
        wake: HANDLE,
        deadline: Option<web_time::Instant>,
    ) -> windows::core::Result<Woken> {
        let remaining = deadline
            .map(|deadline| deadline.saturating_duration_since(web_time::Instant::now()))
            // Past already: what waits is looked at without a timer.
            .map(|remaining| (remaining, self.arm(remaining)));
        match remaining {
            None => wait_for(&[wake], INFINITE),
            Some((_, Some(timer))) => wait_for(&[wake, timer], INFINITE),
            Some((remaining, None)) => wait_for(&[wake], timeout_milliseconds(remaining)),
        }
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

/// Wait for one of `handles` (the wake, then the timer if it is waited on), a
/// message or the timeout.
fn wait_for(handles: &[HANDLE], milliseconds: u32) -> windows::core::Result<Woken> {
    // SAFETY: the caller keeps every handle open for the call. The wait takes
    // no message from the queue and calls no window procedure.
    let outcome = unsafe {
        MsgWaitForMultipleObjectsEx(
            Some(handles),
            milliseconds,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        )
    };
    woken(outcome, handles.len())
}

/// What `outcome` says of a wait on `handles` handles: the index of the one
/// that ended it, their number for a message, or the timeout.
fn woken(outcome: WAIT_EVENT, handles: usize) -> windows::core::Result<Woken> {
    if outcome == WAIT_FAILED {
        return Err(windows::core::Error::from_thread());
    }
    if outcome == WAIT_TIMEOUT {
        return Ok(Woken::Deadline);
    }
    match outcome.0.wrapping_sub(WAIT_OBJECT_0.0) as usize {
        0 => Ok(Woken::Owner),
        index if index == handles => Ok(Woken::Message),
        index if index < handles => Ok(Woken::Deadline),
        // An abandoned mutex, which neither handle is.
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
    use std::time::Duration;

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, WM_APP,
    };

    use super::super::control::wake::OwnerWake;
    use super::{DeadlineWait, Woken, timeout_milliseconds};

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
                let woken = wait.wait(wake.handle(), Some(deadline)).expect("a wait");
                assert_eq!(woken, Woken::Deadline);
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
                    wait.wait(wake.handle(), deadline).expect("a wait"),
                    Woken::Owner,
                    "{kind}, deadline {case}: the wake"
                );

                // The peek above made the thread its queue. SAFETY: a posted
                // message without pointers, to this thread.
                unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0)) }
                    .expect("a message is posted");
                assert_eq!(
                    wait.wait(wake.handle(), deadline).expect("a wait"),
                    Woken::Message,
                    "{kind}, deadline {case}: the message"
                );
                // A message seen but not taken still ends the wait.
                let mut msg = MSG::default();
                // SAFETY: `msg` is a live local the call fills.
                let _ = unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE) };
                assert_eq!(
                    wait.wait(wake.handle(), deadline).expect("a wait"),
                    Woken::Message,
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
            wait.wait(wake.handle(), Some(soon)).expect("a wait"),
            Woken::Owner
        );
        // The timer fires with nobody waiting on it.
        std::thread::sleep(Duration::from_millis(20));
        let later = web_time::Instant::now() + Duration::from_millis(60);
        assert_eq!(
            wait.wait(wake.handle(), Some(later)).expect("a wait"),
            Woken::Deadline
        );
        assert!(
            web_time::Instant::now() + Duration::from_millis(5) >= later,
            "the earlier deadline's timer ended the wait"
        );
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
