//! What the running app did with a build `flui run` handed it (ADR-0393 §5): the agent's `reload`
//! event, read over an observer's subscription.
//!
//! An [`OutcomeWatch`] subscribes before the run publishes a build, since a subscription receives
//! only the outcomes reported after it was made, and then waits, up to the run's deadline, for
//! the outcome of the build it published or of a later one: a build the next one replaced before
//! the app loaded it is applied with the next. The run decides from it ([`Settled::of`]) whether
//! the build is applied or the process is restarted.

use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use flui_protocol::events::{Event, EventFilter, EventKind, ReloadEvent};
use flui_protocol::method::{EventsSubscribe, Method as _};
use flui_protocol::reload::{ProcessOutcome, ReloadTier, RestartFailureKind};
use flui_protocol::session::ClientRole;

use super::Credentials;
use super::client::{Connection, Failure};

/// How long a build handed to the running app may go without an outcome before the run restarts
/// the process instead (ADR-0393 §5).
pub(crate) const OUTCOME_DEADLINE: Duration = Duration::from_secs(10);

/// How long the subscription waits for the app's endpoint: an app that just started binds it
/// within this.
const CONNECT_WAIT: Duration = Duration::from_secs(5);

/// One observer's subscription to the app's `reload` events; see the module docs.
pub(crate) struct OutcomeWatch {
    connection: Connection,
}

impl OutcomeWatch {
    /// Connect to the app `credentials` reach as an observer, so the driver's seat stays free,
    /// and subscribe to its `reload` events.
    pub(crate) fn subscribe(credentials: &Credentials) -> Result<Self, String> {
        let mut connection = Connection::connect(credentials, ClientRole::Observer, CONNECT_WAIT)?;
        let params = serde_json::json!({ "events": [EventFilter::new(EventKind::Reload)] });
        connection
            .request(EventsSubscribe::NAME, params, Duration::ZERO)
            .map_err(|failure| match failure {
                Failure::Wire(error) => format!("the app refused the subscription: {error}"),
                Failure::Transport(why) | Failure::Unsent(why) => why,
            })?;
        Ok(Self { connection })
    }

    /// The outcome of the build at `revision` or a later one, waiting until `deadline`: `None`
    /// when none came by then. A broken connection is an error; the watch is unusable then.
    pub(crate) fn wait_for(
        &self,
        revision: NonZeroU64,
        deadline: Instant,
    ) -> Result<Option<ReloadEvent>, String> {
        outcome_of(revision, || {
            self.connection
                .next_event(deadline)
                .map_err(|failure| match failure {
                    Failure::Wire(error) => error.to_string(),
                    Failure::Transport(why) | Failure::Unsent(why) => why,
                })
        })
    }
}

/// The first `reload` event `next` yields for `revision` or a later one; `None` once `next`
/// yields none. Every other event, and the outcome of an earlier build, is passed over.
fn outcome_of(
    revision: NonZeroU64,
    mut next: impl FnMut() -> Result<Option<Event>, String>,
) -> Result<Option<ReloadEvent>, String> {
    loop {
        match next()? {
            None => return Ok(None),
            Some(Event::Reload(event)) if event.version.revision >= revision => {
                return Ok(Some(event));
            }
            Some(_) => {}
        }
    }
}

/// What the run does with a build it handed the running app, from the app's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Settled {
    /// The app applied the build in its process, at this tier.
    Applied(ReloadTier),
    /// The app did not apply the build in its process; the run restarts the process, for the
    /// reason given.
    RestartProcess(String),
}

impl Settled {
    /// The run's decision from `answer`, the outcome that came by the deadline or none.
    pub(crate) fn of(answer: Option<&ReloadEvent>) -> Self {
        let Some(event) = answer else {
            return Self::RestartProcess(format!(
                "the app reported no outcome within {} s",
                OUTCOME_DEADLINE.as_secs()
            ));
        };
        match &event.outcome {
            ProcessOutcome::Reassembled => Self::Applied(ReloadTier::Reassemble),
            // A restart that left nothing unapplied runs the build as a new process would.
            ProcessOutcome::Restarted { unapplied } if unapplied.is_empty() => {
                Self::Applied(ReloadTier::Restart)
            }
            ProcessOutcome::Restarted { .. } => Self::RestartProcess(
                "the app restarted, but left settings only a new process applies".to_owned(),
            ),
            ProcessOutcome::RestartFailed { reason } => {
                Self::RestartProcess(format!("the app could not restart: {}", describe(reason)))
            }
            _ => Self::RestartProcess("the app reported an outcome this tool does not know".into()),
        }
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

    use flui_protocol::events::{Event, GapEvent, ReloadEvent};
    use flui_protocol::reload::{
        CodeVersion, ProcessOutcome, ReloadTier, RestartFailureKind, UnappliedSetting,
    };

    use super::{Settled, outcome_of};

    fn reload(revision: u64, outcome: ProcessOutcome) -> ReloadEvent {
        ReloadEvent::new(
            CodeVersion::try_new(1, revision).expect("a test revision is not zero"),
            outcome,
        )
    }

    fn waited(revision: u64, events: Vec<Event>) -> Option<ReloadEvent> {
        let mut events = VecDeque::from(events);
        outcome_of(
            NonZeroU64::new(revision).expect("a test revision is not zero"),
            || Ok(events.pop_front()),
        )
        .expect("a test source does not break")
    }

    /// The outcome of the build the run published, or of a later one that replaced it before
    /// the app loaded it, settles the build; an earlier build's outcome and other events do not.
    #[test]
    fn a_replaced_build_is_reported_with_the_next() {
        let answer = waited(
            3,
            vec![
                Event::Reload(reload(2, ProcessOutcome::Reassembled)),
                Event::Gap(GapEvent::new(1)),
                Event::Reload(reload(4, ProcessOutcome::Reassembled)),
            ],
        );
        assert_eq!(answer, Some(reload(4, ProcessOutcome::Reassembled)));
        assert_eq!(
            Settled::of(answer.as_ref()),
            Settled::Applied(ReloadTier::Reassemble)
        );
    }

    /// No outcome by the deadline, or only an earlier build's, restarts the process.
    #[test]
    fn a_build_without_an_outcome_restarts_the_process() {
        let answer = waited(
            3,
            vec![Event::Reload(reload(2, ProcessOutcome::Reassembled))],
        );
        assert_eq!(answer, None);
        assert!(matches!(
            Settled::of(answer.as_ref()),
            Settled::RestartProcess(why) if why.contains("no outcome within 10 s")
        ));
    }

    /// A restart that failed, one that left a setting unapplied, and an outcome this tool does
    /// not know each restart the process; a restart that applied everything does not.
    #[test]
    fn a_failed_restart_restarts_the_process() {
        let settled = |outcome| Settled::of(Some(&reload(1, outcome)));
        assert!(matches!(
            settled(ProcessOutcome::RestartFailed {
                reason: RestartFailureKind::NoApplication
            }),
            Settled::RestartProcess(why) if why.contains("cannot restart in its process")
        ));
        assert!(matches!(
            settled(ProcessOutcome::RestartFailed {
                reason: RestartFailureKind::Launch {
                    message: "no window".to_owned()
                }
            }),
            Settled::RestartProcess(why) if why.contains("no window")
        ));
        assert!(matches!(
            settled(ProcessOutcome::Restarted {
                unapplied: vec![UnappliedSetting::Executors]
            }),
            Settled::RestartProcess(_)
        ));
        assert!(matches!(
            settled(ProcessOutcome::Unknown),
            Settled::RestartProcess(_)
        ));
        assert_eq!(
            settled(ProcessOutcome::Restarted {
                unapplied: Vec::new()
            }),
            Settled::Applied(ReloadTier::Restart)
        );
    }
}
