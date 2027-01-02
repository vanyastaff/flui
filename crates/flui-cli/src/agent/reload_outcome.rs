//! What the running app did with a build `flui run` handed it (ADR-0393 §5): the agent's
//! `app.reloaded` event, read over an observer's subscription.
//!
//! An [`OutcomeWatch`] starts as its app does: a thread of its own connects to the app's agent as
//! an observer, retrying while the app starts, subscribes to `app.reloaded` and hands each event
//! over.
//! A subscription receives only the outcomes reported after it was made, so the run waits for it
//! ([`OutcomeWatch::subscribed`]) before it publishes a build, and then waits, up to
//! [`OUTCOME_DEADLINE`], for the outcome of the build it published or of a later one: a build the
//! next one replaced before the app loaded it is applied with the next. The run decides from it
//! ([`ReloadDisposition::of`]) whether the build is applied or the process is restarted.

use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use flui_driver::{Driver, Error};
use flui_protocol::events::{Event, EventFilter, EventName, ReloadEvent, SubscribeParams};
use flui_protocol::method::EventsSubscribe;
use flui_protocol::reload::{
    ProcessFallback, ProcessOutcome, ReloadReply, ReloadTier, RestartFailureKind,
};

use super::Credentials;

/// How long a build handed to the running app may go without an outcome before the run restarts
/// the process instead (ADR-0393 §5).
pub(crate) const OUTCOME_DEADLINE: Duration = Duration::from_secs(10);

/// How long the watch's thread retries the app's endpoint: an app that binds none by then (a
/// build without the agent) is not watched.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// How often the watch's thread looks whether its watch was dropped while no event comes.
const STOP_POLL: Duration = Duration::from_millis(500);

/// What the watch's thread hands over.
enum Message {
    /// The subscription stands: every outcome reported from now on follows.
    Subscribed,
    /// One `app.reloaded` event.
    Outcome(ReloadEvent),
    /// The watch ended: the app could not be reached or refused the subscription, or the
    /// conversation broke.
    Ended(String),
}

/// One app's `app.reloaded` events, from a thread that subscribed to them; see the module docs.
pub(crate) struct OutcomeWatch {
    messages: mpsc::Receiver<Message>,
    subscribed: bool,
    /// Set when the watch is dropped, so its thread ends.
    stop: Arc<AtomicBool>,
}

impl Drop for OutcomeWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl OutcomeWatch {
    /// Start watching the app `credentials` reach.
    pub(crate) fn start(credentials: Credentials) -> std::io::Result<Self> {
        let (sender, messages) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        thread::Builder::new()
            .name("flui-run-reload-outcomes".into())
            .spawn(move || watch(&credentials, &sender, &stopped))?;
        Ok(Self::over(messages, stop))
    }

    /// A watch of what its thread sends on `messages`, which ends that thread through `stop`.
    fn over(messages: mpsc::Receiver<Message>, stop: Arc<AtomicBool>) -> Self {
        Self {
            messages,
            subscribed: false,
            stop,
        }
    }

    /// A watch whose thread ended for `why` before any outcome came, as one whose app exited.
    #[cfg(test)]
    pub(crate) fn ended(why: &str) -> Self {
        let (sender, messages) = mpsc::channel();
        sender
            .send(Message::Ended(why.to_owned()))
            .expect("the watch receives");
        Self::over(messages, Arc::new(AtomicBool::new(false)))
    }

    /// Whether the subscription stands, waiting until `deadline` for it: `Ok(false)` when the
    /// thread is still connecting then, an error once the watch ended. It answers as the
    /// subscription comes, not at the deadline.
    pub(crate) fn subscribed(&mut self, deadline: Instant) -> Result<bool, String> {
        while !self.subscribed {
            // The thread sends the subscription before any outcome.
            match self.next(deadline)? {
                None => return Ok(false),
                Some(WatchMessage::Subscribed | WatchMessage::Outcome(_)) => {}
            }
        }
        Ok(true)
    }

    /// The outcome of the build at `revision` or a later one, waiting until `deadline`: `None`
    /// when none came by then, an error once the watch ended.
    pub(crate) fn wait_for(
        &mut self,
        revision: NonZeroU64,
        deadline: Instant,
    ) -> Result<Option<ReloadEvent>, String> {
        outcome_of(revision, || self.next_outcome(deadline))
    }

    /// The next event, waiting until `deadline`.
    fn next_outcome(&mut self, deadline: Instant) -> Result<Option<ReloadEvent>, String> {
        loop {
            match self.next(deadline)? {
                None => return Ok(None),
                Some(WatchMessage::Outcome(event)) => return Ok(Some(event)),
                Some(WatchMessage::Subscribed) => {}
            }
        }
    }

    /// The next message, waiting until `deadline`, with the subscription noted: `None` when none
    /// came by then, an error once the watch ended.
    fn next(&mut self, deadline: Instant) -> Result<Option<WatchMessage>, String> {
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.messages.recv_timeout(wait) {
            Ok(Message::Subscribed) => {
                self.subscribed = true;
                Ok(Some(WatchMessage::Subscribed))
            }
            Ok(Message::Outcome(event)) => Ok(Some(WatchMessage::Outcome(event))),
            Ok(Message::Ended(why)) => Err(why),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("the watch's thread ended".to_owned()),
        }
    }
}

/// A message of a watch that has not ended.
enum WatchMessage {
    Subscribed,
    Outcome(ReloadEvent),
}

/// The watch's thread: connect, subscribe, then hand over each `app.reloaded` event until the watch is
/// dropped or the conversation breaks.
fn watch(credentials: &Credentials, sender: &mpsc::Sender<Message>, stop: &AtomicBool) {
    let ended = |why: String| {
        // The watch may be gone already, which leaves nobody to tell.
        let _ = sender.send(Message::Ended(why));
    };
    let (heard, outcomes) = mpsc::channel();
    let mut app = match subscribe(credentials, heard) {
        Ok(app) => app,
        Err(error) => return ended(error.to_string()),
    };
    if sender.send(Message::Subscribed).is_err() {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        match outcomes.recv_timeout(STOP_POLL) {
            Ok(event) => {
                if sender.send(Message::Outcome(event)).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // The sink went with the conversation, after the last event of it.
            Err(RecvTimeoutError::Disconnected) => {
                let why = app.ended();
                return ended(why.map_or_default(|error| error.to_string()));
            }
        }
    }
}

/// The app, watched as an observer, so the driver's seat stays free, and subscribed to its
/// `app.reloaded` events, each of which goes to `heard`.
fn subscribe(credentials: &Credentials, heard: mpsc::Sender<ReloadEvent>) -> Result<Driver, Error> {
    let mut app = Driver::observe_events(
        &credentials.endpoint,
        &credentials.token,
        CONNECT_WAIT,
        move |event| {
            if let Event::AppReloaded(event) = event {
                // The watch may be gone already, which leaves nobody to tell.
                let _ = heard.send(event);
            }
        },
    )?;
    app.call::<EventsSubscribe>(SubscribeParams::new(vec![EventFilter::new(
        EventName::AppReloaded,
    )]))?;
    Ok(app)
}

/// The first event `next` yields for `revision` or a later one; `None` once `next` yields none.
/// The outcome of an earlier build is passed over.
fn outcome_of(
    revision: NonZeroU64,
    mut next: impl FnMut() -> Result<Option<ReloadEvent>, String>,
) -> Result<Option<ReloadEvent>, String> {
    loop {
        match next()? {
            None => return Ok(None),
            Some(event) if event.version.revision >= revision => return Ok(Some(event)),
            Some(_) => {}
        }
    }
}

/// What the run does with a build it handed the running app, from the app's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReloadDisposition {
    /// The app applied the build in its process: what the reload came to, at its tier.
    Applied(ReloadReply),
    /// The app did not apply the build in its process; the run restarts the process, and the
    /// report names why.
    RestartProcess(ProcessFallback),
}

impl ReloadDisposition {
    /// The run's decision from `answer`, the outcome that came by the deadline or none.
    pub(crate) fn of(answer: Option<&ReloadEvent>) -> Self {
        let Some(event) = answer else {
            return Self::RestartProcess(ProcessFallback::NoOutcome {
                waited_ms: u64::try_from(OUTCOME_DEADLINE.as_millis())
                    .expect("BUG: the outcome deadline is a few seconds"),
            });
        };
        match &event.outcome {
            ProcessOutcome::Reassembled { behind, .. } => {
                Self::Applied(ReloadReply::reassembled(behind.clone()))
            }
            // A restart that left nothing unapplied runs the build as a new process would.
            ProcessOutcome::Restarted { unapplied } if unapplied.is_empty() => {
                Self::Applied(ReloadReply::applied(ReloadTier::Restart))
            }
            ProcessOutcome::Restarted { unapplied } => {
                Self::RestartProcess(ProcessFallback::Unapplied {
                    settings: unapplied.clone(),
                })
            }
            ProcessOutcome::RestartFailed { reason } => {
                Self::RestartProcess(ProcessFallback::RestartFailed {
                    reason: reason.clone(),
                })
            }
            _ => Self::RestartProcess(ProcessFallback::UnrecognizedOutcome),
        }
    }
}

/// `fallback` as the run prints it.
pub(crate) fn describe_fallback(fallback: &ProcessFallback) -> String {
    match fallback {
        ProcessFallback::NoOutcome { waited_ms } => {
            format!(
                "the app reported no outcome within {} s",
                waited_ms.div_ceil(1000)
            )
        }
        ProcessFallback::Unapplied { .. } => {
            "the app restarted, but left settings only a new process applies".to_owned()
        }
        ProcessFallback::RestartFailed { reason } => {
            format!("the app could not restart: {}", describe(reason))
        }
        ProcessFallback::AgentGone { message } => {
            format!("its agent's connection ended ({message})")
        }
        ProcessFallback::UnrecognizedOutcome => {
            "the app reported an outcome this tool does not know".to_owned()
        }
        _ => "for a cause this tool does not know".to_owned(),
    }
}

/// `reason` as the run prints it.
fn describe(reason: &RestartFailureKind) -> String {
    match reason {
        RestartFailureKind::EntryPanicked => "its entry panicked".to_owned(),
        RestartFailureKind::NoApplication => "it cannot restart in its process".to_owned(),
        RestartFailureKind::Launch { message } => format!("its launch failed: {message}"),
        RestartFailureKind::ComposePanicked => "composing it panicked".to_owned(),
        _ => "for a reason this tool does not know".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::num::NonZeroU64;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use flui_protocol::events::ReloadEvent;
    use flui_protocol::reload::{
        CodeVersion, ProcessFallback, ProcessOutcome, ReloadReply, ReloadTier, RestartFailureKind,
        UnappliedSetting, ViewsBehind,
    };

    use super::{Message, OutcomeWatch, ReloadDisposition, describe_fallback, outcome_of};

    fn reload(revision: u64, outcome: ProcessOutcome) -> ReloadEvent {
        ReloadEvent::new(
            CodeVersion::try_new(1, revision).expect("a test revision is not zero"),
            outcome,
        )
    }

    fn waited(revision: u64, events: Vec<ReloadEvent>) -> Option<ReloadEvent> {
        let mut events = VecDeque::from(events);
        outcome_of(
            NonZeroU64::new(revision).expect("a test revision is not zero"),
            || Ok(events.pop_front()),
        )
        .expect("a test source does not break")
    }

    /// The view types the app says a reassemble left behind are what the run reports it came to.
    #[test]
    fn a_reassemble_is_reported_with_the_views_it_left_behind() {
        let behind = ["Column<(Text,)>".to_owned()]
            .into_iter()
            .collect::<ViewsBehind>();
        assert_eq!(
            ReloadDisposition::of(Some(&reload(
                1,
                ProcessOutcome::reassembled(behind.clone())
            ))),
            ReloadDisposition::Applied(ReloadReply::reassembled(behind))
        );
    }

    /// The outcome of the build the run published, or of a later one that replaced it before
    /// the app loaded it, settles the build; an earlier build's outcome does not.
    #[test]
    fn a_replaced_build_is_reported_with_the_next() {
        let answer = waited(
            3,
            vec![
                reload(2, ProcessOutcome::reassembled(ViewsBehind::new())),
                reload(4, ProcessOutcome::reassembled(ViewsBehind::new())),
            ],
        );
        assert_eq!(
            answer,
            Some(reload(4, ProcessOutcome::reassembled(ViewsBehind::new())))
        );
        assert_eq!(
            ReloadDisposition::of(answer.as_ref()),
            ReloadDisposition::Applied(ReloadReply::reassembled(ViewsBehind::new()))
        );
        assert_eq!(
            waited(
                3,
                vec![reload(3, ProcessOutcome::reassembled(ViewsBehind::new()))]
            ),
            Some(reload(3, ProcessOutcome::reassembled(ViewsBehind::new()))),
            "the build's own outcome settles it"
        );
    }

    /// No outcome by the deadline, or only an earlier build's, restarts the process, and the
    /// report names how long the run waited.
    #[test]
    fn a_build_without_an_outcome_restarts_the_process() {
        let answer = waited(
            3,
            vec![reload(2, ProcessOutcome::reassembled(ViewsBehind::new()))],
        );
        assert_eq!(answer, None);
        let reload_disposition = ReloadDisposition::of(answer.as_ref());
        assert_eq!(
            reload_disposition,
            ReloadDisposition::RestartProcess(ProcessFallback::NoOutcome { waited_ms: 10_000 })
        );
        let ReloadDisposition::RestartProcess(why) = reload_disposition else {
            unreachable!("asserted above");
        };
        assert_eq!(
            describe_fallback(&why),
            "the app reported no outcome within 10 s"
        );
    }

    /// A restart that failed, one that left a setting unapplied, and an outcome this tool does
    /// not know each restart the process, with that cause for the report; a restart that applied
    /// everything does not.
    #[test]
    fn a_failed_restart_restarts_the_process() {
        let settled = |outcome| ReloadDisposition::of(Some(&reload(1, outcome)));
        for (outcome, fallback, printed) in [
            (
                ProcessOutcome::RestartFailed {
                    reason: RestartFailureKind::NoApplication,
                },
                ProcessFallback::RestartFailed {
                    reason: RestartFailureKind::NoApplication,
                },
                "the app could not restart: it cannot restart in its process",
            ),
            (
                ProcessOutcome::RestartFailed {
                    reason: RestartFailureKind::Launch {
                        message: "no window".to_owned(),
                    },
                },
                ProcessFallback::RestartFailed {
                    reason: RestartFailureKind::Launch {
                        message: "no window".to_owned(),
                    },
                },
                "the app could not restart: its launch failed: no window",
            ),
            (
                ProcessOutcome::Restarted {
                    unapplied: vec![UnappliedSetting::Executors],
                },
                ProcessFallback::Unapplied {
                    settings: vec![UnappliedSetting::Executors],
                },
                "the app restarted, but left settings only a new process applies",
            ),
            (
                ProcessOutcome::Unknown,
                ProcessFallback::UnrecognizedOutcome,
                "the app reported an outcome this tool does not know",
            ),
        ] {
            assert_eq!(
                settled(outcome),
                ReloadDisposition::RestartProcess(fallback.clone())
            );
            assert_eq!(describe_fallback(&fallback), printed);
        }
        assert_eq!(
            settled(ProcessOutcome::Restarted {
                unapplied: Vec::new()
            }),
            ReloadDisposition::Applied(ReloadReply::applied(ReloadTier::Restart))
        );
        assert_eq!(
            describe_fallback(&ProcessFallback::AgentGone {
                message: "the app exited".to_owned()
            }),
            "its agent's connection ended (the app exited)"
        );
    }

    /// The subscription is answered as it comes, not at the deadline: a run that asks before
    /// publishing its first build hears that the app is watched, and the outcome reported after
    /// the subscription reaches the wait that follows.
    #[test]
    fn a_subscription_is_answered_as_it_comes() {
        let (sender, messages) = mpsc::channel();
        let mut watch = OutcomeWatch::over(messages, Arc::new(AtomicBool::new(false)));
        sender
            .send(Message::Subscribed)
            .expect("the watch receives");
        sender
            .send(Message::Outcome(reload(
                2,
                ProcessOutcome::reassembled(ViewsBehind::new()),
            )))
            .expect("the watch receives");
        let asked = Instant::now();
        assert_eq!(
            watch.subscribed(asked + Duration::from_secs(30)),
            Ok(true),
            "the subscription that came is answered"
        );
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "the answer did not wait for the deadline"
        );
        assert_eq!(
            watch.wait_for(
                NonZeroU64::new(2).expect("2 is not zero"),
                Instant::now() + Duration::from_secs(30)
            ),
            Ok(Some(reload(
                2,
                ProcessOutcome::reassembled(ViewsBehind::new())
            ))),
            "the outcome after the subscription is kept for the wait"
        );
    }

    /// A watch whose thread has not subscribed by the deadline answers that it is not watched
    /// yet, and one whose thread ended says why.
    #[test]
    fn a_subscription_not_made_by_the_deadline_is_not_watched() {
        let (sender, messages) = mpsc::channel();
        let mut watch = OutcomeWatch::over(messages, Arc::new(AtomicBool::new(false)));
        assert_eq!(
            watch.subscribed(Instant::now() + Duration::from_millis(20)),
            Ok(false)
        );
        sender
            .send(Message::Ended("no endpoint".to_owned()))
            .expect("the watch receives");
        assert_eq!(
            watch.subscribed(Instant::now() + Duration::from_secs(30)),
            Err("no endpoint".to_owned())
        );
    }
}
