//! Waiting for the answer to a call on the wall clock, and withdrawing the call once nobody waits
//! for it (ADR-0421 §4). A transport is a [`Wire`]; [`answer`] is the one wait over each.

use std::time::{Duration, Instant};

use flui_protocol::events::Event;
use flui_protocol::framing::Frame;

use super::{Call, Heard, OnceParked, PendingReply, Reply, broken_off, cancel_line, unanswered};
use crate::error::{Error, Result};

/// How long a call its caller stopped waiting for waits for the app to say whether it had begun:
/// an app that serves says so at once.
pub(crate) const WITHDRAWN: Duration = Duration::from_secs(1);

/// How often a call that waits looks whether its caller still does. The threads beneath the
/// transports look at their streams more often than this, so nothing is woken that slept.
pub(super) const LOOK: Duration = Duration::from_millis(10);

/// How long past its end a call still reads what had come by then: an app whose events never stop
/// does not keep it for longer.
const OVERTIME: Duration = Duration::from_millis(100);

/// How long a call waits for its answer on the wall clock: its budget, or a moment once its
/// caller stopped waiting.
#[derive(Debug)]
struct Patience<'a> {
    call: &'a Call,
    until: Instant,
    is_interrupted: bool,
}

impl<'a> Patience<'a> {
    fn with(call: &'a Call, until: Instant) -> Self {
        Self {
            call,
            until,
            is_interrupted: false,
        }
    }

    /// Whether the caller stopped waiting since the last look: true once.
    fn ends_now(&mut self) -> bool {
        let ends = !self.is_interrupted && self.call.is_interrupted();
        if ends {
            self.is_interrupted = true;
            self.until = self.until.min(Instant::now() + WITHDRAWN);
        }
        ends
    }

    /// Until when to wait for the app's next line, before the next look at the caller.
    fn next_look(&self) -> Instant {
        if self.is_interrupted || self.call.interrupts.is_empty() {
            self.until
        } else {
            self.until.min(Instant::now() + LOOK)
        }
    }

    fn is_over(&self) -> bool {
        Instant::now() >= self.until
    }

    fn is_long_over(&self) -> bool {
        Instant::now() >= self.until + OVERTIME
    }
}

/// What a transport over the wall clock does for a call that waits.
pub(crate) trait Wire {
    /// Sends the line that withdraws a request. What became of the line is not said: the next
    /// one received, or none, says what became of the request.
    fn withdraw(&mut self, line: &[u8]);

    /// The next frame, waiting until `until`: `Ok(None)` when none came by then, `Err` with why
    /// once the conversation broke.
    fn receive(&mut self, until: Instant) -> std::result::Result<Option<Frame>, String>;

    /// Keeps an event for the caller.
    fn keep(&mut self, event: Event);
}

/// Waits for the answer to `call`, sent over `wire` as request `id`, until `until`, or a moment
/// past its caller's own end of waiting. An app that did not answer by then reads the withdrawal
/// behind the request, so one that was stopped does not run, as it goes on, what nobody waits for.
/// `once_parked` is the call's, taken out of it.
pub(crate) fn answer(
    wire: &mut impl Wire,
    id: u64,
    call: &Call,
    mut once_parked: Option<OnceParked>,
    until: Instant,
) -> Result<Reply> {
    let mut patience = Patience::with(call, until);
    let mut awaited = PendingReply::answer_to(id);
    let mut is_withdrawn = false;
    loop {
        if patience.ends_now() && !call.outlasts_interrupts {
            wire.withdraw(&cancel_line(id)?);
            is_withdrawn = true;
        }
        let mut next_look = patience.next_look();
        if let Some(parked) = &mut once_parked {
            parked.look();
            next_look = parked.next_look().map_or(next_look, |at| next_look.min(at));
        }
        match wire.receive(next_look) {
            Ok(Some(frame)) => match awaited.hear(frame)? {
                Heard::Answer(answer) => return answer,
                Heard::Parked => {
                    if let Some(parked) = &mut once_parked {
                        parked.hear();
                    }
                }
                Heard::Event(event) => wire.keep(event),
                Heard::Hello(_) => {
                    return Err(Error::Protocol {
                        message: "the app said hello again".into(),
                    });
                }
                Heard::Other => {}
            },
            Ok(None) if patience.is_over() => break,
            Ok(None) => {}
            Err(why) => return Err(broken_off(call, why)),
        }
        if patience.is_long_over() {
            break;
        }
    }
    if !is_withdrawn {
        wire.withdraw(&cancel_line(id)?);
    }
    Err(unanswered(call))
}

#[cfg(test)]
mod tests {
    use flui_protocol::act::EffectKind;
    use flui_protocol::error::Retry;
    use serde_json::json;

    use super::*;
    use crate::interrupt::Interrupt;

    /// An app that never answers, and sends either nothing or an event at every look.
    struct NeverAnswers {
        sends_events: bool,
        begun: Instant,
        kept: usize,
        /// The request it says that it holds, at the first look.
        parks: Option<u64>,
        /// Each line that withdrew a request, and how long after the call began it came.
        withdrawn: Vec<(Vec<u8>, Duration)>,
    }

    impl NeverAnswers {
        fn new(sends_events: bool) -> Self {
            Self {
                sends_events,
                begun: Instant::now(),
                kept: 0,
                parks: None,
                withdrawn: Vec::new(),
            }
        }

        /// What request 7, `call`, comes to; how long that took.
        fn fail(&mut self, call: &Call) -> (Error, Duration) {
            let until = self.begun + call.longest();
            let failed = answer(self, 7, call, None, until).expect_err("no answer came");
            (failed, self.begun.elapsed())
        }

        /// Asserts that `failed` says the act may have run, and that request 7 was withdrawn once:
        /// how long after the call began.
        fn withdrawn_once(&self, failed: &Error) -> Duration {
            let [(line, after)] = self.withdrawn.as_slice() else {
                panic!("{:?}: {failed}", self.withdrawn);
            };
            assert_eq!(line, b"{\"cancel\":7}\n", "{failed}");
            let effect = failed.effect().map(|effect| effect.kind);
            assert_eq!(
                (effect, failed.retry()),
                (Some(EffectKind::MayHaveRun), Retry::Never),
                "{failed}"
            );
            *after
        }
    }

    impl Wire for NeverAnswers {
        fn withdraw(&mut self, line: &[u8]) {
            self.withdrawn.push((line.to_vec(), self.begun.elapsed()));
        }

        fn receive(&mut self, until: Instant) -> std::result::Result<Option<Frame>, String> {
            if let Some(id) = self.parks.take() {
                let line = json!({ "parked": id }).to_string().into_bytes();
                return Ok(Some(Frame::Line(line)));
            }
            if self.sends_events {
                std::thread::sleep(Duration::from_micros(100));
                let event = json!({
                    "event": "window.closed",
                    "params": { "window": "w1" },
                });
                return Ok(Some(Frame::Line(event.to_string().into_bytes())));
            }
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
            Ok(None)
        }

        fn keep(&mut self, _event: Event) {
            self.kept += 1;
        }
    }

    fn act(budget: Duration, interrupts: Vec<Interrupt>) -> Call {
        Call {
            method: "element.tap",
            repeats: false,
            params: json!({}),
            budget,
            interrupts,
            outlasts_interrupts: false,
            once_parked: None,
        }
    }

    fn raised() -> Interrupt {
        let interrupt = Interrupt::new();
        interrupt.raise();
        interrupt
    }

    /// An app that never stops sending events is asked to let the call go as soon as its caller
    /// stops waiting, and the call ends a moment after though no answer came.
    ///
    /// Fails if the caller, or the end of its moment, is looked at only while nothing comes.
    #[test]
    fn a_stream_of_events_does_not_hide_an_interrupt() {
        let call = act(MAX_WAIT, vec![Interrupt::new(), raised()]);
        let mut wire = NeverAnswers::new(true);
        let (failed, took) = wire.fail(&call);
        assert!(took < MAX_WAIT / 2, "{took:?}");
        assert!(wire.kept > 0, "the events are the caller's");
        assert!(wire.withdrawn_once(&failed) < WITHDRAWN, "it was let go");
    }

    /// A call whose budget ends is withdrawn too, so an app that was stopped does not run it when
    /// it goes on. It waits no longer for the answer, whatever else the app sends.
    #[test]
    fn a_budget_that_ends_withdraws_the_call() {
        for sends_events in [false, true] {
            let call = act(Duration::from_millis(50), Vec::new());
            let mut wire = NeverAnswers::new(sends_events);
            let (failed, took) = wire.fail(&call);
            assert!(took < WITHDRAWN, "{took:?}");
            assert!(wire.withdrawn_once(&failed) >= call.budget);
        }
    }

    /// A call that puts the app back as it was is not withdrawn as its caller stops waiting: the app
    /// has a moment to answer it in, and no longer.
    #[test]
    fn a_call_that_outlasts_an_interrupt_has_a_moment_to_be_answered_in() {
        let mut call = act(MAX_WAIT, vec![raised()]);
        call.outlasts_interrupts = true;
        let mut wire = NeverAnswers::new(false);
        let (failed, took) = wire.fail(&call);
        assert!(took < MAX_WAIT / 2, "{took:?}");
        assert!(wire.withdrawn_once(&failed) >= WITHDRAWN);
    }

    /// Who asked to hear that the app holds a call hears it once: as the app says so, and otherwise once
    /// the app had its reply bound to take it, though it sends events all the while. The call goes on.
    ///
    /// Fails if an app that hangs holds up the calls after a wait until the wait ends.
    #[test]
    fn a_held_call_is_told_of_once_and_by_the_reply_bound_at_the_latest() {
        let bound = Duration::from_millis(100);
        let budget = Duration::from_secs(1);
        for (says_so, sends_events) in [(true, false), (false, false), (false, true)] {
            let call = act(budget, Vec::new());
            let mut wire = NeverAnswers::new(sends_events);
            wire.parks = says_so.then_some(7);
            let (tells, told) = std::sync::mpsc::channel();
            let within = if says_so { MAX_WAIT } else { bound };
            let parked = OnceParked::new(
                within,
                Box::new(move || {
                    let _ = tells.send(Instant::now());
                }),
            );
            let until = wire.begun + budget;
            answer(&mut wire, 7, &call, Some(parked), until).expect_err("no answer came");
            let after: Vec<Duration> = told.iter().map(|at| at - wire.begun).collect();
            let [after] = after.as_slice() else {
                panic!("told once: {after:?}");
            };
            assert!(*after < budget, "told as the call ended: {after:?}");
            assert!(says_so || *after >= bound, "told early: {after:?}");
        }
    }

    /// Longer than any of these waits takes.
    const MAX_WAIT: Duration = Duration::from_mins(1);
}
