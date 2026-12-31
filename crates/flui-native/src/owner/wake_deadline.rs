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
//!   an owner turn through the signal. Work to run behind the input that
//!   waits is planned at one instant after the turn, which stands however
//!   often the application is asked (ADR-0541 §3).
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

/// The turn deadline of a loop that does not wait itself (AppKit, UIKit, the web): one timer of
/// the system's runs for it, and asks the application again as it fires.
///
/// The deadline moves on with every frame the application waits for (ADR-0507 §1), so a later
/// answer schedules no timer: the one that runs finds it as it fires. An earlier one supersedes
/// that timer, which then does nothing.
#[cfg(any(turn_timer, test))]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TurnTimer {
    deadline: TurnDeadline,
    runs: Option<ScheduledTurn>,
    /// The number of the timer scheduled last.
    last: u64,
}

/// A timer the host schedules, to fire at `at`.
#[cfg(any(turn_timer, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScheduledTurn {
    pub(crate) at: web_time::Instant,
    number: u64,
}

/// What a timer that fired and asked the application comes to.
#[cfg(any(turn_timer, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimedTurn {
    /// The owner takes its turn.
    Due,
    /// It does later: the host schedules this timer.
    Later(ScheduledTurn),
    /// The application waits for no turn, or one served it.
    Unasked,
}

#[cfg(any(turn_timer, test))]
impl TurnTimer {
    /// The application answered `answer`: the timer the host schedules for it. `None` where the
    /// one that runs fires no later, or where nothing is waited for.
    pub(crate) fn arm(&mut self, answer: Option<web_time::Instant>) -> Option<ScheduledTurn> {
        let at = self.deadline.arm(answer)?;
        if self.runs.is_some_and(|runs| runs.at <= at) {
            return None;
        }
        self.last = self
            .last
            .checked_add(1)
            .expect("BUG: a timer for each turn of the owner fits in u64");
        let timer = ScheduledTurn {
            at,
            number: self.last,
        };
        self.runs = Some(timer);
        Some(timer)
    }

    /// `timer` fired: whether it is the one that runs, whose host asks the application now and
    /// tells [`asked`](Self::asked) what it answered.
    pub(crate) fn fired(&mut self, timer: ScheduledTurn) -> bool {
        self.runs.take_if(|runs| *runs == timer).is_some()
    }

    /// The application, asked at `now` by the timer that fired, answered `answer`.
    pub(crate) fn asked(
        &mut self,
        answer: Option<web_time::Instant>,
        now: web_time::Instant,
    ) -> TimedTurn {
        let _ = self.deadline.arm(answer);
        if self.deadline.take_due(now) {
            return TimedTurn::Due;
        }
        self.arm(answer)
            .map_or(TimedTurn::Unasked, TimedTurn::Later)
    }

    /// No timer runs: the system refused the one scheduled last, or the loop ended.
    #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
    pub(crate) fn cancel(&mut self) {
        self.runs = None;
    }
}

/// The last wake deadline the loop delivered. The application's handler
/// answers with an instant only, so the same instant is either work no frame
/// has had a chance to service, which must not spin, or work a frame left due
/// at the instant just serviced, which must be delivered again. The count of
/// frames that ran is the delivery generation that tells them apart. A run
/// has one handler, so the instant alone names the answer.
#[cfg(any(native_loop, test))]
struct DeadlineDelivery {
    arm: DeadlineArm,
    /// The count of frames that ran when the delivery was made.
    frames: u64,
}

#[cfg(any(native_loop, test))]
impl DeadlineDelivery {
    /// Whether `deadline` may be armed after this delivery: a different
    /// instant always, the same one whenever a frame callback ran since. An
    /// answer no frame could have serviced stays delivered, so a delivery that
    /// reaches no frame never spins the loop.
    fn admits(&self, deadline: web_time::Instant, frames: u64) -> bool {
        self.arm.deadline != deadline || frames != self.frames
    }
}

/// How many frames the handlers of a loop's windows have produced. The loop
/// compares it across a deadline delivery to tell an answer repeated after a
/// serviced frame from one nothing has serviced yet. The loop and each
/// window's [`WindowDelivery`](crate::owner::window_delivery::WindowDelivery)
/// hold a clone of the one count, on the owner thread: the delivery raises it
/// when its handler's `frame_requested` produces a frame, so a frame request
/// no handler ran a frame for (a declined one, or a window that let go of its
/// handler) leaves it unchanged.
#[derive(Clone, Default)]
pub(crate) struct FrameCount(std::rc::Rc<std::cell::Cell<u64>>);

impl FrameCount {
    #[cfg(any(native_loop, test))]
    pub(crate) fn get(&self) -> u64 {
        self.0.get()
    }

    /// Count a frame a handler produced.
    pub(crate) fn raise(&self) {
        self.0.update(|frames| frames + 1);
    }
}

/// What a look at the wake deadline found ([`WakeDeadline::turn`]).
#[cfg(any(one_look_deadline, test))]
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

#[cfg(any(one_look_deadline, test))]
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
#[cfg(any(native_loop, test))]
struct DeadlineArm {
    deadline: web_time::Instant,
}

/// The wake deadline of a loop that waits with a timeout of its own: the
/// deadline armed, and the last one delivered, by the rule of
/// [`DeadlineDelivery`].
#[cfg(any(native_loop, test))]
#[derive(Default)]
pub(crate) struct WakeDeadline {
    armed: Option<DeadlineArm>,
    delivered: Option<DeadlineDelivery>,
}

#[cfg(any(native_loop, test))]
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
    #[cfg(any(one_look_deadline, test))]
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

    use super::{TimedTurn, TurnDeadline, TurnTimer, WakeDeadline, WakeTurn};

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
        }
    }

    /// The timer a host that does not wait itself keeps for the turn deadline. Frames that move
    /// the deadline on schedule none, an earlier instant supersedes the one that runs, and the
    /// one that fires gives the turn by what the application answers then: a frame may have
    /// served what it was scheduled for.
    ///
    /// Red-check: schedule a timer for each answer.
    /// ```diff
    /// src/owner/wake_deadline.rs
    /// -        if self.runs.is_some_and(|runs| runs.at <= at) {
    /// -            return None;
    /// -        }
    /// ```
    /// Or give the turn by the deadline armed last, not by what the
    /// application answers as the timer fires.
    /// ```diff
    /// src/owner/wake_deadline.rs
    ///  ) -> TimedTurn {
    /// -        let _ = self.deadline.arm(answer);
    /// ```
    #[test]
    fn a_timer_asks_again_as_it_fires() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut timer = TurnTimer::default();
        let scheduled = timer.arm(Some(at(100))).expect("the first is scheduled");
        assert_eq!(scheduled.at, at(100));
        for later in [116, 133, 150] {
            assert_eq!(timer.arm(Some(at(later))), None, "one that runs asks again");
        }
        assert_eq!(timer.arm(None), None);

        assert!(timer.fired(scheduled));
        assert!(!timer.fired(scheduled), "once");
        let TimedTurn::Later(rest) = timer.asked(Some(at(150)), at(100)) else {
            panic!("the frames went on");
        };
        assert_eq!(rest.at, at(150));

        let sooner = timer.arm(Some(at(120))).expect("an earlier instant");
        assert!(!timer.fired(rest), "superseded");
        assert!(timer.fired(sooner));
        assert_eq!(timer.asked(Some(at(120)), at(120)), TimedTurn::Due);
        assert_eq!(timer.arm(Some(at(120))), None, "that turn served it");

        let last = timer.arm(Some(at(300))).expect("a new instant");
        assert!(timer.fired(last));
        assert_eq!(timer.asked(None, at(300)), TimedTurn::Unasked);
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
    /// `now`, whatever was delivered before.
    /// ```diff
    /// src/owner/wake_deadline.rs
    /// -        self.arm.deadline != deadline || frames != self.frames
    /// +        let _ = (deadline, frames);
    /// +        true
    /// ```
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
