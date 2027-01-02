//! Waiting for the answer to a call on the wall clock, and withdrawing the call once nobody waits
//! for it (ADR-0421 §4). A transport is a [`Wire`]; [`answer`] is the one wait over each.

use std::time::{Duration, Instant};

use flui_protocol::events::Event;
use flui_protocol::framing::Frame;

use super::{AppFrame, Call, PendingReply, Reply, broken_off, cancel_line, unanswered};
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
pub(crate) fn answer(
    wire: &mut impl Wire,
    id: u64,
    call: &mut Call,
    until: Instant,
) -> Result<Reply> {
    let mut queued = call.queued.take();
    let call = &*call;
    let mut patience = Patience::with(call, until);
    let mut pending_reply = PendingReply::answer_to(id);
    let mut is_withdrawn = false;
    loop {
        if patience.ends_now() && !call.outlasts_interrupts {
            wire.withdraw(&cancel_line(id)?);
            is_withdrawn = true;
        }
        match wire.receive(patience.next_look()) {
            Ok(Some(frame)) => match pending_reply.hear(frame)? {
                AppFrame::Answer(answer) => return answer,
                AppFrame::Queued => {
                    if let Some(queued) = queued.take() {
                        queued.tell();
                    }
                }
                AppFrame::Event(event) => wire.keep(event),
                AppFrame::Hello(_) => {
                    return Err(Error::Protocol {
                        message: "the app said hello again".into(),
                    });
                }
                AppFrame::Other => {}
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
        /// Each line that withdrew a request, and how long after the call began it came.
        withdrawn: Vec<(Vec<u8>, Duration)>,
    }

    impl NeverAnswers {
        fn new(sends_events: bool) -> Self {
            Self {
                sends_events,
                begun: Instant::now(),
                kept: 0,
                withdrawn: Vec::new(),
            }
        }

        /// What request 7, `call`, comes to; how long that took.
        fn fail(&mut self, call: &mut Call) -> (Error, Duration) {
            let until = self.begun + call.longest();
            let failed = answer(self, 7, call, until).expect_err("no answer came");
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
            if self.sends_events {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: the pace of the app that this wire stands in for"
                )]
                std::thread::sleep(Duration::from_micros(100));
                let event = json!({
                    "event": "window.closed",
                    "params": { "window": "w1" },
                });
                return Ok(Some(Frame::Line(event.to_string().into_bytes())));
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: a wire that nothing comes on takes the whole wait"
            )]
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
            queued: None,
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
        let mut call = act(MAX_WAIT, vec![Interrupt::new(), raised()]);
        let mut wire = NeverAnswers::new(true);
        let (failed, took) = wire.fail(&mut call);
        assert!(took < MAX_WAIT / 2, "{took:?}");
        assert!(wire.kept > 0, "the events are the caller's");
        assert!(wire.withdrawn_once(&failed) < WITHDRAWN, "it was let go");
    }

    /// A call whose budget ends is withdrawn too, so an app that was stopped does not run it when
    /// it goes on. It waits no longer for the answer, whatever else the app sends.
    #[test]
    fn a_budget_that_ends_withdraws_the_call() {
        for sends_events in [false, true] {
            let mut call = act(Duration::from_millis(50), Vec::new());
            let mut wire = NeverAnswers::new(sends_events);
            let (failed, took) = wire.fail(&mut call);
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
        let (failed, took) = wire.fail(&mut call);
        assert!(took < MAX_WAIT / 2, "{took:?}");
        assert!(wire.withdrawn_once(&failed) >= WITHDRAWN);
    }

    /// Longer than any of these waits takes.
    const MAX_WAIT: Duration = Duration::from_mins(1);
}
