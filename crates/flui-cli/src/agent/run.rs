//! Calls the `flui run` that started an app: `app.reload` and `app.process` are the run's, not the
//! app's (ADR-0401). They go to the run endpoint the session file names, so they are answered
//! while the app restarts and after it ended. [`super::supervisor`] is the endpoint's other side.

use std::path::Path;
use std::time::Duration;

use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_protocol::session::ClientRole;
use serde_json::Value;

use super::client::{Connection, Failure};
use super::{Credentials, Endpoint};

/// How long a call waits for the run's endpoint to accept it.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long a call may take before it times out: a build of a workspace whose dependencies
/// changed can take minutes. A reload that times out may have run, and is not sent again.
const ANSWER_WAIT: Duration = Duration::from_secs(600);

/// Calls `method` of the run that started the app `session`, or discovery, names. The
/// connection lasts for the call.
///
/// # Errors
///
/// The run's refusal; `not_supported` when the session names no run endpoint; [`no_app`] when it
/// could not be asked. A call that may have been taken before the connection broke says so in its
/// `effect`.
pub(crate) fn call(
    session: Option<&Path>,
    method: &str,
    params: Value,
) -> Result<Value, Box<ErrorObject>> {
    let mut credentials = Credentials::find(session).map_err(no_app)?;
    let Some(run) = credentials.run.take() else {
        return Err(Box::new(ErrorObject::new(
            ErrorCode::NotSupported,
            "the session names no run endpoint: the app was not started by a `flui run --agent` \
             that rebuilds it, or the environment named the session, which carries none, so \
             nothing here serves a reload or reads the app's process",
        )));
    };
    credentials.endpoint = Endpoint::Local(run);
    let mut connection = Connection::connect(&credentials, ClientRole::Driver, CONNECT_WAIT)
        .map_err(|why| {
            no_app(format!(
                "{why}. Is the app running? Start it with `flui run --agent`."
            ))
        })?;
    let repeats = flui_driver::call_repeats(method, &params);
    let answer = connection.request(method, params, ANSWER_WAIT);
    answer.map_err(|failure| match failure {
        Failure::Wire(error) => serde_json::from_value(error.clone())
            .unwrap_or_else(|_| Box::new(ErrorObject::new(ErrorCode::Platform, error.to_string()))),
        Failure::Unsent(why) => no_app(why),
        Failure::Transport(why) if repeats => no_app(why),
        Failure::Transport(why) => {
            let mut error = no_app(format!("{why}; the run may have taken `{method}`"));
            error.effect = Some(Effect::new(EffectKind::MayHaveRun));
            error
        }
    })
}

/// The answer to a call there is no app, or no run, to make it to.
pub(crate) fn no_app(why: String) -> Box<ErrorObject> {
    let mut error = Box::new(ErrorObject::new(ErrorCode::Gone, why));
    error.kind = Some(HandleKind::Process);
    error.retry = Retry::WhenAppears;
    error
}

#[cfg(test)]
mod tests {
    use flui_protocol::reload::{ProcessFallback, ReloadReport, ReloadTier, Reloaded};
    use serde_json::json;

    use super::*;
    use crate::agent::supervisor::RunEndpoint;

    /// The call reaches the run the session file names, not the app, whose endpoint nothing
    /// listens at here, and its report comes back whole, the cause of a fallback restart
    /// included. A session that names no run answers `not_supported` without connecting anywhere.
    #[test]
    fn a_reload_goes_to_the_run_the_session_file_names() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let token = "0123456789abcdef0123456789abcdef".to_owned();
        let endpoint = RunEndpoint::start(token.clone(), None).expect("the run endpoint");
        let session = dir.path().join("flui-agent.json");
        let mut credentials = Credentials {
            endpoint: Endpoint::Local(
                dir.path()
                    .join("gone.sock")
                    .to_str()
                    .expect("UTF-8")
                    .to_owned(),
            ),
            token,
            pid: 0,
            run: Some(endpoint.address().to_owned()),
        };
        let write = |credentials: &Credentials| {
            std::fs::write(&session, serde_json::to_vec(credentials).expect("json"))
                .expect("the session file");
        };
        write(&credentials);
        let report = ReloadReport::new(Reloaded::applied(ReloadTier::ProcessRestart), 7)
            .fallback(ProcessFallback::NoOutcome { waited_ms: 10_000 });
        let answered = report.clone();
        let run = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(request) = endpoint.next_request() {
                    request.answer(&answered);
                    return endpoint;
                }
                assert!(std::time::Instant::now() < deadline, "no reload arrived");
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let outcome = call(Some(&session), "app.reload", json!({}));
        drop(run.join().expect("the run"));
        assert_eq!(
            outcome.expect("the run answered"),
            serde_json::to_value(&report).expect("json")
        );

        credentials.run = None;
        write(&credentials);
        let outcome = call(Some(&session), "app.reload", json!({}));
        assert!(
            matches!(&outcome, Err(error) if error.code == ErrorCode::NotSupported),
            "{outcome:?}"
        );
    }
}
