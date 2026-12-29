//! Calls the `flui run` that started an app: `app.reload`, `app.process` and `app.explore` are the run's, not the
//! app's (ADR-0401). They go to the run endpoint the session file names, so they are answered
//! while the app restarts and after it ended. [`super::supervisor`] is the endpoint's other side.

use std::path::Path;
use std::time::Duration;

use flui_driver::{Driver, Error, Interrupt};
use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_protocol::session::ClientRole;
use serde_json::Value;

use super::{Credentials, Endpoint};

/// How long a call waits for the run's endpoint to accept it.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long a run that may be gone is given to answer.
const ANSWER_WAIT: Duration = Duration::from_millis(500);

/// Calls `method` of `run`, which [`connect`] reached, until `interrupt` is raised.
///
/// # Errors
///
/// The run's refusal; [`no_app`] when it went before it answered. A call that may have been taken
/// before the connection broke, or before it was withdrawn, says so in its `effect`.
pub(crate) fn call(
    run: &mut Driver,
    method: &str,
    params: Value,
    interrupt: &Interrupt,
) -> Result<Value, ErrorObject> {
    let called = run.interruptible(interrupt, |run| run.call_value(method, params));
    called.map_err(|error| match error {
        // The run went before it answered a call that changes nothing: asked again of the next one.
        Error::Gone {
            kind: Some(HandleKind::Process),
            effect: None,
            message,
            ..
        } => no_app(message),
        error => error.to_wire(),
    })
}

/// Connects to the run that started the app `session`, or discovery, names, for as long as
/// `interrupt` is not raised.
///
/// # Errors
///
/// `not_supported` when the session names no run endpoint; [`no_app`] when it was not reached, and
/// `timeout` when nobody waited for that any more.
pub(crate) fn connect(
    session: Option<&Path>,
    interrupt: &Interrupt,
) -> Result<Driver, ErrorObject> {
    let mut credentials = Credentials::find(session).map_err(|error| no_app(error.to_string()))?;
    let Some(run) = credentials.run.take() else {
        return Err(ErrorObject::new(
            ErrorCode::NotSupported,
            "the session names no run endpoint: the app was not started by a `flui run --agent` \
             that rebuilds it, or the environment named the session, which carries none, so \
             nothing here serves a reload, reads the app's process or explores the app",
        ));
    };
    credentials.endpoint = Endpoint::Local(run);
    credentials
        .connect_until(ClientRole::Driver, CONNECT_WAIT, interrupt)
        .map_err(|error| {
            if interrupt.is_raised() {
                return error.to_wire();
            }
            no_app(format!(
                "{error}. Is the app running? Start it with `flui run --agent`."
            ))
        })
}

/// Whether the run the app of `session`, or of discovery, was started by is there still, whatever
/// its app does.
pub(crate) fn answers(session: Option<&Path>, interrupt: &Interrupt) -> bool {
    let Ok(mut credentials) = Credentials::find(session) else {
        return false;
    };
    let Some(run) = credentials.run.take() else {
        return false;
    };
    credentials.endpoint = Endpoint::Local(run);
    credentials
        .connect_until(ClientRole::Observer, ANSWER_WAIT, interrupt)
        .is_ok()
}

/// The answer to a call there is no app, or no run, to make it to.
pub(crate) fn no_app(why: String) -> ErrorObject {
    let mut error = ErrorObject::new(ErrorCode::Gone, why);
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

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    /// What `method` of the run `session` names comes to.
    fn called(session: Option<&Path>, method: &str, params: Value) -> Result<Value, ErrorObject> {
        let interrupt = Interrupt::new();
        call(
            &mut connect(session, &interrupt)?,
            method,
            params,
            &interrupt,
        )
    }

    /// The call reaches the run the session file names, not the app, whose endpoint nothing
    /// listens at here, and its report comes back whole, the cause of a fallback restart
    /// included. A session that names no run answers `not_supported` without connecting anywhere.
    #[test]
    fn a_reload_goes_to_the_run_the_session_file_names() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let token = TOKEN.to_owned();
        let endpoint = RunEndpoint::start(token.clone(), None, None).expect("the run endpoint");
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
        let outcome = called(Some(&session), "app.reload", json!({}));
        drop(run.join().expect("the run"));
        assert_eq!(
            outcome.expect("the run answered"),
            serde_json::to_value(&report).expect("json")
        );

        credentials.run = None;
        write(&credentials);
        let outcome = called(Some(&session), "app.reload", json!({}));
        assert!(
            matches!(&outcome, Err(error) if error.code == ErrorCode::NotSupported),
            "{outcome:?}"
        );
    }

    /// The session of an app started by the run at `run`.
    fn session_of(run: &str) -> tempfile::NamedTempFile {
        let session = tempfile::NamedTempFile::new().expect("a session file");
        let credentials = Credentials {
            endpoint: Endpoint::Local("gone.sock".to_owned()),
            token: TOKEN.to_owned(),
            pid: 0,
            run: Some(run.to_owned()),
        };
        serde_json::to_writer(&session, &credentials).expect("the session file");
        session
    }

    /// A run that is not there is waited for as long as somebody waits for the call to it, whose client
    /// hears that it was not made.
    #[test]
    fn a_run_nobody_waits_for_is_not_waited_for() {
        let session = session_of("no-run.sock");
        let interrupt = Interrupt::new();
        let raised = interrupt.clone();
        let raises = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            raised.raise();
        });
        let since = std::time::Instant::now();
        let given_up = connect(Some(session.path()), &interrupt).expect_err("no run is there");
        assert_eq!(
            (given_up.code, given_up.effect.is_some()),
            (ErrorCode::Timeout, false),
            "{given_up:?}"
        );
        assert!(since.elapsed() < CONNECT_WAIT / 2, "{:?}", since.elapsed());
        raises.join().expect("it was raised");
    }

    /// A run whose app is on a device keeps no process of it, and says so itself: the refusal is
    /// the run's, not the driver's guess of whom it speaks to.
    #[test]
    fn a_run_that_watches_no_process_says_why_it_reads_none() {
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None, None).expect("the run endpoint");
        let session = session_of(endpoint.address());
        let refused = called(Some(session.path()), "app.process", json!({}))
            .expect_err("no process is watched");
        assert_eq!(refused.code, ErrorCode::NotSupported);
        assert!(
            refused.message.contains("starts no process of its own"),
            "{refused:?}"
        );
    }

    /// A run that goes before it answers a read is one there is none of: the read is asked again
    /// once a run appears.
    #[cfg(unix)]
    #[test]
    fn a_run_that_goes_before_it_answers_a_read_is_waited_for() {
        use std::io::{BufRead as _, BufReader, Write as _};

        let dir = tempfile::tempdir().expect("a temporary directory");
        let address = dir.path().join("run.sock");
        let listener = std::os::unix::net::UnixListener::bind(&address).expect("the endpoint");
        let run = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("a client");
            let mut lines = BufReader::new(stream.try_clone().expect("clone")).lines();
            lines.next().expect("a hello").expect("a line");
            let hello = json!({ "hello": {
                "protocol": flui_protocol::version::PROTOCOL_VERSION,
                "epoch": "0000001",
            } });
            writeln!(stream, "{hello}").expect("the hello's answer");
            lines.next().expect("a request").expect("a line")
        });
        let session = session_of(address.to_str().expect("UTF-8"));
        let gone =
            called(Some(session.path()), "app.process", json!({})).expect_err("the run went");
        assert!(run.join().expect("the run").contains("app.process"));
        assert_eq!(
            (gone.code, gone.retry, gone.effect.is_some()),
            (ErrorCode::Gone, Retry::WhenAppears, false),
            "{gone:?}"
        );
    }
}
