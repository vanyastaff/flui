//! The driver agent as a development hook: bound at `attach`, handed each
//! window and what the loop did with each version of the code, stopped at `detach`.

use std::fmt;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_protocol::events::ReloadEvent;
use flui_protocol::reload::{
    CodeVersion as WireVersion, ProcessOutcome, RestartFailureKind, UnappliedSetting,
};
use flui_protocol::session::AppDescription;
use flui_view::dev_agent::{AgentWindow, DevAgentHook};
use flui_view::dev_reload::{ReloadOutcome, RestartFailure};

use super::super::Disconnect;
use super::launch::Launch;
use super::transport::{self, Running};

/// The driver agent: a [`DevAgentHook`] that serves the windows the host
/// hands it over the endpoint its [`Launch`] names. See the
/// [module docs](self).
pub(crate) struct DriverAgent {
    launch: Launch,
    app: AppDescription,
    /// `Some` when the launch asked to exit when the driver goes.
    disconnect: Option<Arc<Disconnect>>,
    /// Whether the loop journals its backend: the hello lists the `native` layer then.
    records_native: bool,
    /// Between a successful bind at `attach` and `detach`.
    running: Option<Running>,
}

impl DriverAgent {
    /// An agent for `launch`, introducing itself as `app`, recording the `native` layer when
    /// `records_native`. `disconnect` is
    /// what a driver's disconnect does when the launch asked to exit on one.
    pub(crate) fn new(
        launch: Launch,
        app: AppDescription,
        disconnect: Arc<Disconnect>,
        records_native: bool,
    ) -> Self {
        let disconnect = launch.exit_on_disconnect().then_some(disconnect);
        Self {
            launch,
            app,
            disconnect,
            records_native,
            running: None,
        }
    }

    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.stop();
        }
    }
}

impl DevAgentHook for DriverAgent {
    fn attach(&mut self) -> bool {
        self.stop();
        match transport::listen(
            &self.launch,
            self.app.clone(),
            self.disconnect.clone(),
            self.records_native,
        ) {
            Ok(running) => {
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

/// The `reload` event that reports `outcome`; `None` for an outcome this build cannot name, which
/// the tool then sees as no outcome at all.
fn reload_event(outcome: &ReloadOutcome<'_>) -> Option<ReloadEvent> {
    let (version, outcome) = match outcome {
        ReloadOutcome::Reassembled { version, .. } => (version, ProcessOutcome::Reassembled),
        ReloadOutcome::Restarted {
            version, unapplied, ..
        } => {
            let unapplied = unapplied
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
                _ => return None,
            };
            (version, ProcessOutcome::RestartFailed { reason })
        }
        _ => return None,
    };
    let version = WireVersion::new(version.layout.get(), version.revision.get());
    Some(ReloadEvent::new(version, outcome))
}

/// `error` as it displays. Its `Display` is the application's code: one that panics is contained
/// here, and the event says so instead, so the agent keeps serving.
fn error_text(error: &(dyn std::error::Error + 'static)) -> String {
    FirstPanic::new()
        .contain(|| error.to_string())
        .unwrap_or_else(|| "the error panicked while it displayed".to_owned())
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
