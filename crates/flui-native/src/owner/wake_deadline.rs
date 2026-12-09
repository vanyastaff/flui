//! The owner's two deadlines as a loop arms and delivers them.
//!
//! - The turn deadline (`AppHandler::turn_deadline`, ADR-0343 §1) is
//!   delivered as one owner turn with no frame, through [`TurnDeadline`],
//!   which every host uses, headless included. Its one rule: a turn delivered
//!   for the deadline serves every deadline not later than that turn's own
//!   time, and an answer not later than the last time served is not armed
//!   again. A handler that keeps answering an instant already past gets one
//!   turn for it, never a loop that spins: work that is ready now is no
//!   deadline, and the application does it in the turn it is in or asks for
//!   an owner turn through the signal.
//! - The wake deadline (`AppHandler::wake_deadline`) is delivered as frame
//!   requests, through [`WakeDeadline`], on every host with a window loop: the
//!   Win32, X11, Wayland and Android loops wait with a timeout of their own,
//!   UIKit with a main-queue timer, AppKit with its wake pump and the web with
//!   a page timer, and each asks its windows for frames at it.

/// The turn deadline of one loop: the instant armed, and the time of the
/// last turn delivered for it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(
    not(any(feature = "scripted", native_loop)),
    expect(
        dead_code,
        reason = "only a native loop and the headless host's test controls turn at a deadline"
    )
)]
pub(crate) struct TurnDeadline {
    armed: Option<web_time::Instant>,
    /// The time of the last turn delivered for the deadline: that turn served
    /// every answer not later than it.
    served: Option<web_time::Instant>,
}

#[cfg_attr(
    not(any(feature = "scripted", native_loop)),
    expect(
        dead_code,
        reason = "only a native loop and the headless host's test controls turn at a deadline"
    )
)]
impl TurnDeadline {
    /// The application's handler answered `answer`: arm it unless a turn
    /// delivered for the deadline already served it, that is unless it is not
    /// later than that turn's time. The instant to wait until, if any.
    pub(crate) fn arm(&mut self, answer: Option<web_time::Instant>) -> Option<web_time::Instant> {
        self.armed = answer.filter(|at| self.served.is_none_or(|served| *at > served));
        self.armed
    }

    /// The instant armed, if any. A host that schedules a timer for it reads
    /// it before [`arm`](Self::arm) and keeps the timer it has when the
    /// instant did not change: AppKit and the web, which time the deadline
    /// with a timer per answer.
    #[cfg(any(target_os = "macos", target_arch = "wasm32", test))]
    pub(crate) fn armed(&self) -> Option<web_time::Instant> {
        self.armed
    }

    /// Whether the armed instant is due at `now`. When it is, the caller
    /// gives the owner one turn, which serves every deadline not later than
    /// `now`.
    pub(crate) fn take_due(&mut self, now: web_time::Instant) -> bool {
        if self.armed.take_if(|at| *at <= now).is_none() {
            return false;
        }
        self.served = Some(self.served.map_or(now, |served| served.max(now)));
        true
    }
}

/// The last wake deadline the loop delivered. The application's handler
/// answers with an instant only, so the same instant is either work no frame
/// has had a chance to service, which must not spin, or work a frame left due
/// at the instant just serviced, which must be delivered again. The count of
/// frames that ran is the delivery generation that tells them apart. A run
/// has one handler, so the instant alone names the answer.
#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
struct DeadlineDelivery {
    arm: DeadlineArm,
    /// The count of frames that ran when the delivery was made.
    frames: u64,
}

#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
impl DeadlineDelivery {
    /// Whether `deadline` may be armed after this delivery: a different
    /// instant always, the same one whenever a frame callback ran since. An
    /// answer no frame could have serviced stays delivered, so a delivery that
    /// reaches no frame never spins the loop.
    fn admits(&self, deadline: web_time::Instant, frames: u64) -> bool {
        self.arm.deadline != deadline || frames != self.frames
    }
}

/// How many frames this platform's windows' handlers have produced. The
/// loop compares it across a deadline delivery to tell an answer repeated
/// after a serviced frame from one nothing has serviced yet. Each window's
/// [`WindowDelivery`](crate::owner::window_delivery::WindowDelivery) counts
/// into it when its handler's `frame_requested` produces a frame, so a frame
/// request no handler ran a frame for (a declined one, or a window that let go
/// of its handler) leaves it unchanged.
#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32"
))]
#[derive(Default)]
pub(crate) struct FrameCount(std::sync::Arc<std::sync::atomic::AtomicU64>);

#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32"
))]
impl FrameCount {
    pub(crate) fn get(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The counter a window's callbacks increment.
    pub(crate) fn counter(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        std::sync::Arc::clone(&self.0)
    }
}

/// What a look at the wake deadline found ([`WakeDeadline::turn`]).
#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WakeTurn {
    /// The armed deadline, at the instant it carries, is due and is
    /// delivered now: the caller asks for frames.
    Due(web_time::Instant),
    /// The armed deadline is still ahead: the caller waits no later than it.
    Wait(web_time::Instant),
    /// Nothing is armed: no deadline, or the one delivered with no frame run
    /// since.
    Idle,
}

#[cfg(any(
    windows,
    target_os = "macos",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
impl WakeTurn {
    /// Whether the look delivered the deadline. The AppKit pump matches the
    /// variants instead.
    #[cfg(any(windows, target_os = "android", test))]
    pub(crate) fn is_due(self) -> bool {
        matches!(self, Self::Due(_))
    }

    /// The instant of the deadline the look found armed, delivered or still
    /// ahead. A loop whose delivery left frame requests behind waits for
    /// those, not for a delivered instant (`wait`); the Win32
    /// modal pace, which no frame's run follows up, looks again at it, and
    /// finds it armed only once a frame ran.
    #[cfg(any(windows, test))]
    pub(crate) fn instant(self) -> Option<web_time::Instant> {
        match self {
            Self::Due(at) | Self::Wait(at) => Some(at),
            Self::Idle => None,
        }
    }

    /// The instant still ahead to wait until for the deadline, if any: a
    /// delivered deadline bounds no wait of a loop whose delivery left frame
    /// requests behind.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn wait(self) -> Option<web_time::Instant> {
        match self {
            Self::Wait(at) => Some(at),
            Self::Due(_) | Self::Idle => None,
        }
    }
}

/// A deadline the loop waits for.
#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
struct DeadlineArm {
    deadline: web_time::Instant,
}

/// The wake deadline of a loop that waits with a timeout of its own: the
/// deadline armed, and the last one delivered, by the rule of
/// [`DeadlineDelivery`].
#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
#[derive(Default)]
pub(crate) struct WakeDeadline {
    armed: Option<DeadlineArm>,
    delivered: Option<DeadlineDelivery>,
}

#[cfg(any(
    windows,
    x11_host,
    wayland_host,
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_arch = "wasm32",
    test
))]
impl WakeDeadline {
    /// Whether the armed deadline is due at `now`. A due deadline is delivery
    /// debt: the caller asks every window for a frame, and the delivery is
    /// recorded at `frames`, the count before those frames.
    pub(crate) fn take_due(&mut self, now: web_time::Instant, frames: u64) -> bool {
        let Some(arm) = self.armed.take_if(|arm| arm.deadline <= now) else {
            return false;
        };
        self.delivered = Some(DeadlineDelivery { arm, frames });
        true
    }

    /// The application's handler answered `answer` at the frame count
    /// `frames`: arm it unless it is the deadline last delivered and no frame
    /// ran since. The instant to wait until, if any.
    pub(crate) fn arm(
        &mut self,
        answer: Option<web_time::Instant>,
        frames: u64,
    ) -> Option<web_time::Instant> {
        self.armed = match answer {
            Some(deadline)
                if self
                    .delivered
                    .as_ref()
                    .is_none_or(|last| last.admits(deadline, frames)) =>
            {
                Some(DeadlineArm { deadline })
            }
            Some(_) => None,
            None => {
                self.delivered = None;
                None
            }
        };
        self.armed.as_ref().map(|arm| arm.deadline)
    }

    /// The instant currently armed, if any, so a timer-driven loop (`wasm32`)
    /// keeps a standing timer when the instant did not change.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn armed(&self) -> Option<web_time::Instant> {
        self.armed.as_ref().map(|arm| arm.deadline)
    }

    /// A look at `now`: [`arm`](Self::arm) the handler's `answer` at the
    /// frame count `frames`, then [`take_due`](Self::take_due) it. A loop
    /// that asks for the answer and takes a due deadline in one instant looks
    /// with this; a loop that arms right before it waits calls the two apart,
    /// taking at the start of its next turn what it armed before the wait.
    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "android",
        target_arch = "wasm32",
        test
    ))]
    pub(crate) fn turn(
        &mut self,
        answer: Option<web_time::Instant>,
        now: web_time::Instant,
        frames: u64,
    ) -> WakeTurn {
        match self.arm(answer, frames) {
            Some(at) if self.take_due(now, frames) => WakeTurn::Due(at),
            Some(at) => WakeTurn::Wait(at),
            None => WakeTurn::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use web_time::Instant;

    use super::{TurnDeadline, WakeDeadline, WakeTurn};

    /// A turn delivered for the deadline serves every answer not later than
    /// its time: a past instant answered again is not armed again, a later
    /// one is.
    #[test]
    fn a_served_turn_deadline_is_not_armed_again() {
        let start = Instant::now();
        let at = start + Duration::from_millis(5);
        let served_at = start + Duration::from_millis(7);
        let later = start + Duration::from_millis(9);
        let mut deadline = TurnDeadline::default();

        assert_eq!(deadline.arm(Some(at)), Some(at), "a new deadline is armed");
        assert!(!deadline.take_due(start), "not due before its instant");
        assert!(deadline.take_due(served_at), "due at its instant");
        assert!(!deadline.take_due(served_at), "delivered once");

        // (case, answer, instant armed)
        let table: &[(&str, Option<Instant>, Option<Instant>)] = &[
            ("the instant served", Some(at), None),
            ("an instant before the turn's time", Some(start), None),
            ("the turn's own time", Some(served_at), None),
            ("no deadline", None, None),
            ("still served after a quiet answer", Some(at), None),
            ("an instant after the turn's time", Some(later), Some(later)),
        ];
        for (case, answer, armed) in table {
            assert_eq!(deadline.arm(*answer), *armed, "{case}");
            assert_eq!(deadline.armed(), *armed, "{case}: what a timer reads");
        }
    }

    /// A deadline is armed when asked for, delivered once when due, and armed
    /// again for the same instant only after a frame ran: a deadline no frame
    /// could service does not spin the loop, and one a frame left due again
    /// gets its frame.
    #[test]
    fn a_delivered_deadline_is_armed_again_only_after_a_frame() {
        let start = Instant::now();
        let at = start + Duration::from_millis(5);
        let later = start + Duration::from_millis(9);
        let mut deadline = WakeDeadline::default();

        assert_eq!(
            deadline.arm(Some(at), 0),
            Some(at),
            "a new deadline is armed"
        );
        assert!(!deadline.take_due(start, 0), "not due before its instant");
        assert!(deadline.take_due(at, 0), "due at its instant");
        assert!(!deadline.take_due(at, 0), "delivered once");

        // (case, answer, frame count, instant armed)
        let table: &[(&str, Option<Instant>, u64, Option<Instant>)] = &[
            ("the same instant, no frame since", Some(at), 0, None),
            ("still no frame", Some(at), 0, None),
            ("a frame ran since", Some(at), 1, Some(at)),
        ];
        for (case, answer, frames, armed) in table {
            assert_eq!(deadline.arm(*answer, *frames), *armed, "{case}");
        }
        assert!(deadline.take_due(at, 1), "the re-armed deadline is due");

        assert_eq!(
            deadline.arm(Some(later), 1),
            Some(later),
            "another instant is armed whatever the frames"
        );
        assert_eq!(deadline.arm(None, 1), None, "no deadline asked for");
        assert!(!deadline.take_due(later, 1), "nothing armed");
        assert_eq!(
            deadline.arm(Some(at), 1),
            Some(at),
            "after a quiet answer, the old instant is new again"
        );
    }

    /// A loop's looks over its deadline: a due instant is delivered once per
    /// frame generation, a look before the frame it asked for has run (or
    /// after the handler declined it) finds nothing armed, the frame that
    /// runs late still lets the same instant be delivered again at the look
    /// that follows it, and a look that comes long after the instant still
    /// delivers it. Red-check: deliver whenever the answer is not later than
    /// `now`, the rule the AppKit pump and the Android loop had before.
    #[test]
    fn a_look_delivers_a_due_deadline_once_per_frame_generation() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let at = start + ms(5);
        let later = start + ms(100);
        let mut deadline = WakeDeadline::default();
        // (case, answer, now, frames run, what the look finds)
        for (case, answer, now, frames, found) in [
            ("nothing asked for", None, start, 0, WakeTurn::Idle),
            ("a deadline ahead", Some(at), start, 0, WakeTurn::Wait(at)),
            ("due at its instant", Some(at), at, 0, WakeTurn::Due(at)),
            (
                "a look before its frame ran, or after it was declined",
                Some(at),
                at + ms(8),
                0,
                WakeTurn::Idle,
            ),
            (
                "the frame ran late and left it due: delivered again",
                Some(at),
                at + ms(40),
                1,
                WakeTurn::Due(at),
            ),
            (
                "and once for that generation",
                Some(at),
                at + ms(48),
                1,
                WakeTurn::Idle,
            ),
            (
                "another instant is a new deadline",
                Some(later),
                at + ms(48),
                1,
                WakeTurn::Wait(later),
            ),
            (
                "a look long after its instant still delivers it",
                Some(later),
                later + ms(900),
                1,
                WakeTurn::Due(later),
            ),
        ] {
            assert_eq!(deadline.turn(answer, now, frames), found, "{case}");
        }
    }

    /// A delivered deadline is told apart from one to wait for: it bounds no
    /// wait of a loop whose delivery left frame requests, and the Win32 modal
    /// pace reads the instant of either to look again.
    #[test]
    fn a_delivered_deadline_is_told_apart_from_a_wait() {
        let at = Instant::now();
        // (look, delivered, the instant found, to wait for)
        for (turn, due, instant, wait) in [
            (WakeTurn::Due(at), true, Some(at), None),
            (WakeTurn::Wait(at), false, Some(at), Some(at)),
            (WakeTurn::Idle, false, None, None),
        ] {
            assert_eq!(turn.is_due(), due, "{turn:?}");
            assert_eq!(turn.instant(), instant, "{turn:?}");
            assert_eq!(turn.wait(), wait, "{turn:?}");
        }
    }
}
