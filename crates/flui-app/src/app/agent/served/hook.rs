//! The driver agent as a development hook: bound at `attach`, handed each
//! window and what the loop did with each version of the code, stopped at `detach`.

use std::fmt;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_protocol::events::ReloadEvent;
use flui_protocol::reload::{
    CodeVersion as WireVersion, ProcessOutcome, RestartFailureKind, UnappliedSetting, ViewsBehind,
};
use flui_protocol::session::Epoch;
use flui_view::dev_agent::{AgentWindow, DevAgentHook};
use flui_view::dev_reload::{ReloadOutcome, RestartFailure};

use super::super::Disconnect;
use super::account::AppAccount;
use super::launch::Launch;
use super::transport::{self, Running};

/// The driver agent: a [`DevAgentHook`] that serves the windows the host
/// hands it over the endpoint its [`Launch`] names. See the
/// [module docs](self).
pub(crate) struct DriverAgent {
    launch: Launch,
    app: AppAccount,
    /// `Some` when the launch asked to exit when the driver goes.
    disconnect: Option<Arc<Disconnect>>,
    /// Whether the loop journals its backend: the hello lists the `native` layer then.
    records_native: bool,
    /// Where each serving draws its epoch: the system's random source, the page's in a browser.
    random: fn() -> Result<u32, getrandom::Error>,
    /// Between a successful bind at `attach` and `detach`.
    running: Option<Running>,
}

impl DriverAgent {
    /// An agent for `launch`, answering for `app`, recording the `native` layer when
    /// `records_native`. `disconnect` is
    /// what a driver's disconnect does when the launch asked to exit on one.
    pub(crate) fn new(
        launch: Launch,
        app: AppAccount,
        disconnect: Arc<Disconnect>,
        records_native: bool,
    ) -> Self {
        let disconnect = launch.exit_on_disconnect().then_some(disconnect);
        Self {
            launch,
            app,
            disconnect,
            records_native,
            random: getrandom::u32,
            running: None,
        }
    }

    /// The same agent with its epochs drawn from `random`.
    #[cfg(test)]
    pub(super) fn drawing_from(mut self, random: fn() -> Result<u32, getrandom::Error>) -> Self {
        self.random = random;
        self
    }

    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            self.app.answer_through(None);
            running.stop();
        }
    }
}

impl DevAgentHook for DriverAgent {
    fn attach(&mut self) -> bool {
        self.stop();
        let epoch = match Epoch::try_new(self.random) {
            Ok(epoch) => epoch,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the driver agent could not tell this run from another; the app runs without \
                     it"
                );
                return false;
            }
        };
        match transport::listen(
            &self.launch,
            epoch,
            self.app.served_application(),
            self.disconnect.clone(),
            self.records_native,
        ) {
            Ok(running) => {
                self.app.answer_through(Some(running.service()));
                tracing::info!("driver agent listening");
                self.running = Some(running);
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the driver agent could not bind its endpoint; the app runs without it"
                );
                false
            }
        }
    }

    fn detach(&mut self) {
        self.stop();
    }

    fn window_opened(&mut self, window: AgentWindow) {
        if let Some(running) = &self.running {
            running.window_opened(window);
        }
    }

    fn code_reloaded(&mut self, outcome: &ReloadOutcome<'_>) {
        let Some(running) = &self.running else {
            return;
        };
        if let Some(event) = reload_event(outcome) {
            running.code_reloaded(event);
        }
    }
}

/// The `app.reloaded` event that reports `outcome`; `None` for an outcome this build cannot name, which
/// the tool then sees as no outcome at all.
fn reload_event(outcome: &ReloadOutcome<'_>) -> Option<ReloadEvent> {
    let (version, outcome) = match outcome {
        ReloadOutcome::Reassembled {
            version, behind, ..
        } => {
            let behind = behind
                .iter()
                .map(|view| (*view).to_owned())
                .collect::<ViewsBehind>();
            (version, ProcessOutcome::reassembled(behind))
        }
        ReloadOutcome::Restarted {
            version,
            unapplied_configuration,
            ..
        } => {
            let unapplied = unapplied_configuration
                .executors
                .then_some(UnappliedSetting::Executors)
                .into_iter()
                .collect::<Vec<UnappliedSetting>>();
            (version, ProcessOutcome::Restarted { unapplied })
        }
        ReloadOutcome::RestartFailed {
            version, reason, ..
        } => {
            let reason = match reason {
                RestartFailure::EntryPanicked => RestartFailureKind::EntryPanicked,
                RestartFailure::NoApplication => RestartFailureKind::NoApplication,
                RestartFailure::Launch(error) => RestartFailureKind::Launch {
                    message: error_text(*error),
                },
                RestartFailure::ComposePanicked => RestartFailureKind::ComposePanicked,
                // A failure this build has no name for is still a failure: the tool restarts the
                // process for it.
                _ => RestartFailureKind::Unknown,
            };
            (version, ProcessOutcome::RestartFailed { reason })
        }
        _ => return None,
    };
    let version = WireVersion::try_new(version.layout.get(), version.revision.get())
        .expect("BUG: a layout epoch and a revision are not zero");
    Some(ReloadEvent::new(version, outcome))
}

/// The most bytes of an error's text an event carries: the log holds every event it keeps for
/// each subscriber, and a line must stay within what a client reads.
const ERROR_TEXT_BYTES: usize = 4096;

/// `error` as it displays, cut to [`ERROR_TEXT_BYTES`] at a character boundary. Its `Display` is
/// the application's code: one that panics is contained here, and the event says so instead, so
/// the agent keeps serving.
fn error_text(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = FirstPanic::new()
        .contain(|| error.to_string())
        .unwrap_or_else(|| "the error panicked while it displayed".to_owned());
    text.truncate(text.floor_char_boundary(ERROR_TEXT_BYTES));
    text
}

impl Drop for DriverAgent {
    fn drop(&mut self) {
        self.stop();
    }
}

impl fmt::Debug for DriverAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverAgent")
            .field("launch", &self.launch)
            .field("listening", &self.running.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::reload::{
        ProcessOutcome, RestartFailureKind, UnappliedSetting, ViewsBehind,
    };
    use flui_view::dev_reload::{
        CodeVersion, LayoutEpoch, ReloadOutcome, RestartFailure, Revision, UnappliedConfiguration,
    };

    use super::{ERROR_TEXT_BYTES, reload_event};

    fn version() -> CodeVersion {
        CodeVersion::new(
            LayoutEpoch::try_new(2).expect("2 is not zero"),
            Revision::try_new(5).expect("5 is not zero"),
        )
    }

    /// The outcome on the wire for each the loop reports: the version as minted, the settings a
    /// restart left, each reason a restart failed for, and a launch error's text cut to its
    /// bound at a character boundary.
    #[test]
    fn each_outcome_is_named_on_the_wire_with_its_version() {
        let outcome = |reported: &ReloadOutcome<'_>| {
            let event = reload_event(reported).expect("every outcome this build has is named");
            assert_eq!(
                (event.version.layout.get(), event.version.revision.get()),
                (2, 5)
            );
            event.outcome
        };
        assert_eq!(
            outcome(&ReloadOutcome::reassembled(
                version(),
                &["Column<(Text,)>", "Row<(Text,)>"]
            )),
            ProcessOutcome::reassembled(
                ["Column<(Text,)>", "Row<(Text,)>"]
                    .map(str::to_owned)
                    .into_iter()
                    .collect::<ViewsBehind>()
            )
        );
        assert_eq!(
            outcome(&ReloadOutcome::reassembled(version(), &[])),
            ProcessOutcome::reassembled(ViewsBehind::new())
        );
        assert_eq!(
            outcome(&ReloadOutcome::restarted(
                version(),
                UnappliedConfiguration::default().executors(true),
                None,
            )),
            ProcessOutcome::Restarted {
                unapplied: vec![UnappliedSetting::Executors]
            }
        );
        assert_eq!(
            outcome(&ReloadOutcome::restarted(
                version(),
                UnappliedConfiguration::default(),
                None
            )),
            ProcessOutcome::Restarted {
                unapplied: Vec::new()
            }
        );
        for (reason, named) in [
            (
                RestartFailure::EntryPanicked,
                RestartFailureKind::EntryPanicked,
            ),
            (
                RestartFailure::NoApplication,
                RestartFailureKind::NoApplication,
            ),
            (
                RestartFailure::ComposePanicked,
                RestartFailureKind::ComposePanicked,
            ),
        ] {
            assert_eq!(
                outcome(&ReloadOutcome::restart_failed(version(), reason)),
                ProcessOutcome::RestartFailed { reason: named }
            );
        }
        // Two bytes a character, so the bound falls inside one.
        let long = std::io::Error::other("é".repeat(ERROR_TEXT_BYTES));
        let ProcessOutcome::RestartFailed {
            reason: RestartFailureKind::Launch { message },
        } = outcome(&ReloadOutcome::restart_failed(
            version(),
            RestartFailure::Launch(&long),
        ))
        else {
            panic!("a launch failure is named as one");
        };
        assert_eq!(message.len(), ERROR_TEXT_BYTES);
        assert!(message.chars().all(|c| c == 'é'), "cut at a boundary");
    }
}
