//! `flui drive`: one call of the protocol from the command line (ADR-0421 §7).
//!
//! A command connects to the app `flui run --agent` started, as an observer where an observer
//! may make the call and as the driver otherwise, calls once and exits. Every method of the
//! table is a command, `flui drive <group> <member>`, whose flags come from the schema of the
//! method's parameters ([`flag`]), and `flui drive call <method> --params <json>` takes any
//! method whole. A call of the app goes through `flui_driver`, which composes the gestures an
//! app's agent does not answer; one the run serves (`app.reload`, `app.process`, `app.explore`, `app.check`) goes to the
//! run's own endpoint.
//!
//! What the tests of the project would change in its references (`flui drive references`) is
//! answered from the project in the working directory, with no app and no session.
//!
//! What a call leaves in a window (a clock's rate, a recording, a contact down) is held by the
//! connection's lease, which ends with the command. A call that would only change such a hold is
//! refused before anything is sent, unless `flui drive session start` runs: every command then
//! goes through its connection ([`crate::agent::drive_session`]), and what it leaves stays.
//!
//! Ctrl-C withdraws the call: it does not run where the app had not begun it, and the command says
//! whether it had, within a second or so.
//!
//! Exit codes: 0 when the app answered and what it was asked to check holds, 1 when it refused
//! or the check does not hold, 2 when the line is wrong or asks for what one command cannot do, 130
//! when it was interrupted.

mod answer;
mod command;
mod explore;
mod flag;
mod notation;
mod row;
pub(in crate::commands) mod trace;

pub(crate) use command::DriveArgs;

use std::path::Path;
use std::time::Duration;

use flui_driver::pixels::{Image, encode_png};
use flui_driver::{Driver, Error};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{
    AppLaunch, Change, Method as _, PerfExplain, ServedBy, SessionAttach, SessionClose,
    SessionHolds, WindowLayoutShifts,
};
use flui_protocol::session::{ClientRole, QualifiedHandle, RunMark};
use flui_protocol::window::{Pixels, Screenshot};
use serde::Deserialize as _;
use serde_json::{Value, json};

use crate::agent::drive_session::{self, EndReason, Session, SessionTrace};
use crate::agent::{Credentials, find, run};
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::{interrupt, ui};
use command::{Call, Task};
use flui_driver::references;
use flui_driver::rows::{Arguments, Row, qualify_refusal};
use trace::{TraceRequest, printable};

/// How long a command waits for the app to accept it: it may still be starting.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// Makes the call and prints its answer, keeps the session the calls after it go through, or reads the
/// trace of one.
///
/// # Errors
///
/// [`CliError::Usage`] for parameters that are not the method's or name no window of several;
/// [`CliError::Unsupported`] for a call one command cannot make; [`CliError::Missing`] when no
/// app answers; [`CliError::Refused`] when the app refuses the call, or answers a check that
/// does not hold, when another session drives the app, and when it goes before the session is
/// closed; [`CliError::Interrupted`] when Ctrl-C withdrew the call.
pub(crate) fn execute(args: DriveArgs) -> CliResult<()> {
    let session = args.session.as_deref();
    match args.task {
        Task::Call(call) => make(call, session),
        Task::StartSession(trace_request) => keep_session(session, &trace_request),
        Task::Trace(task) => trace::execute(task, session),
        Task::Explore(asked) => explore::execute(*asked, session),
    }
}

/// Makes `call` of the app `session`, or discovery, names.
fn make(call: Call, session: Option<&Path>) -> CliResult<()> {
    let Call {
        row,
        params,
        output,
    } = call;
    if references::answers(row.name) {
        if session.is_some() {
            return Err(CliError::Usage(format!(
                "`{}` asks no app, so there is no session to name with `--session`: it answers for the \
                 project in the working directory",
                row.name
            )));
        }
        return of_the_references(row, params, output.as_deref());
    }
    let live = if goes_through_a_session(row) {
        drive_session::find(session)
            .map_err(|error| refused(row, &error, error.message.clone()))?
            // One over the app of an earlier run is that run's: only `session.close` is for it.
            .filter(|live| live.drives_the_app() || row.name == SessionClose::NAME)
    } else {
        None
    };
    let arguments = admit(row, params, live.is_some())?;
    // Ctrl-C ends a command that has asked nothing yet, and withdraws what one asked.
    let made = if row.method().served_by == ServedBy::Supervisor {
        let params = params_for(row, &arguments, None)?;
        let interrupt = interrupt::for_calls();
        run::connect(session, interrupt)
            .and_then(|mut run| run::call(&mut run, row.name, params, interrupt))
            .map(|answer| (answer, None, None))
            .map_err(|error| refused_by_the_run(row, error))
    } else {
        let mut driver = match live {
            Some(live) => live
                .connect(role_for(row))
                .map_err(|error| refused(row, &error, error.message.clone()))?,
            None => connect(session, row)?,
        };
        let run = Some(driver.hello().epoch.mark());
        let mut params = params_for(row, &arguments, run)?;
        if row.name_window(&mut params, None) {
            let window = only_window(&mut driver, row)?;
            row.name_window(&mut params, Some(&window));
        }
        driver
            .interruptible(interrupt::for_calls(), |driver| {
                driver.call_with_payload(row.name, params)
            })
            .map(|(answer, image)| (answer, image, run))
            .map_err(|error| refused_in(row, error, &driver))
    };
    interrupt::ends_a_writer();
    let told = made.and_then(|(answer, image, run)| {
        if let Some(file) = &output {
            write_image(file, &answer, image).map_err(|why| {
                let error = ErrorObject::new(ErrorCode::Platform, why.clone());
                refused(row, &error, why)
            })?;
        }
        let unmet = flui_driver::rows::unmet(row.name, &answer);
        answer::print(row, answer, run, output.as_deref())?;
        unmet.map_or(Ok(()), |why| Err(CliError::Refused(why)))
    });
    ended(told)
}

/// Answers `row`, one of what the project's tests would change, from the project in the working
/// directory: no app is asked, nor waited for. The picture of one goes to `output`. Ctrl-C ends it at the
/// change it is at, and what became of those before it is printed.
fn of_the_references(row: &Row, params: Value, output: Option<&Path>) -> CliResult<()> {
    let params = params_for(row, &admit(row, params, false)?, None)?;
    // Heard from here on, so that no signal ends the process between a file and its record.
    let interrupt = interrupt::for_calls();
    let directory = std::env::current_dir().context("failed to find the current directory")?;
    let answered = super::test::pending_of(directory).and_then(|pending| {
        references::answer(&pending, row.name, params, interrupt)
            .map_err(|error| refused(row, &error, printable(&error.message)))
    });
    interrupt::ends_a_writer();
    ended(answered.and_then(|(answer, png)| print_reference(row, answer, png, output)))
}

/// Prints `answer`, and writes the picture `png` that goes with it to `output`.
fn print_reference(
    row: &Row,
    answer: Value,
    png: Option<Vec<u8>>,
    output: Option<&Path>,
) -> CliResult<()> {
    let is_shown = png.is_some();
    let written = png.zip(output);
    if let Some((png, file)) = &written {
        std::fs::write(file, png).with_context(|| format!("failed to write {}", file.display()))?;
    }
    let unmet = flui_driver::rows::unmet(row.name, &answer);
    answer::print(row, answer, None, written.map(|(_, file)| file))?;
    if let Some(why) = unmet {
        return Err(CliError::Refused(printable(&why)));
    }
    match output {
        Some(file) if !is_shown => Err(CliError::Refused(format!(
            "nothing was written to {}: the change is shown by no picture",
            file.display()
        ))),
        None if is_shown => Ok(ui::info("`-o FILE` writes the picture to a PNG file")?),
        _ => Ok(()),
    }
}

/// How a command ends that came to `told`: interrupted where the user asked for that meanwhile.
fn ended(told: CliResult<()>) -> CliResult<()> {
    if !interrupt::is_ending() {
        return told;
    }
    if let Err(why) = told {
        // Whether the call ran is what an interrupted person has to know.
        let _ = ui::warning(&why);
    }
    Err(CliError::Interrupted)
}

/// Whether a drive session makes calls of `row`: not of one the run serves, which answers while the
/// app restarts and after it went, nor of one no command makes.
fn goes_through_a_session(row: &Row) -> bool {
    row.method().served_by != ServedBy::Supervisor
        && row.name != AppLaunch::NAME
        && row.name != SessionAttach::NAME
}

/// Runs a drive session until it is closed or interrupted, or its app goes, and keeps a trace of it
/// as `trace_request` asks.
fn keep_session(session: Option<&Path>, trace_request: &TraceRequest) -> CliResult<()> {
    let stop = interrupt::listen();
    let held = Session::start(session, trace_request.options(), connect_to_drive)?;
    let app = held.app().unwrap_or("the app").to_owned();
    ui::emit("drive.session", &json!({ "state": "started", "app": app }));
    ui::info(format!(
        "Driving {app}. What each `flui drive` command leaves stays until `flui drive session \
         close` or Ctrl-C"
    ))?;
    if trace_request.leaves_text_out() {
        trace::say_text_is_left_out()?;
    }
    let (end_reason, session_trace) = held.run(stop);
    let (why, outcome) = match end_reason {
        EndReason::Closed => ("closed", Ok(())),
        EndReason::Interrupted => ("interrupted", Ok(())),
        EndReason::AppWent(why) => (
            "gone",
            Err(CliError::Refused(format!("the drive session ended: {why}"))),
        ),
        EndReason::Failed => (
            "failed",
            Err(CliError::Refused(
                "the drive session ended: its own endpoint failed".into(),
            )),
        ),
    };
    let mut event = json!({ "state": "ended", "why": why });
    match &session_trace {
        Some(SessionTrace::Whole(summary)) => {
            event["trace"] = json!({
                "dir": summary.dir.as_deref().map(ui::path),
                "commands": summary.commands,
                "complete": true,
                "gaps": summary.gaps,
            });
            if let Some(recording) = &summary.recording {
                event["trace"]["recording"] = json!(recording);
            }
        }
        Some(SessionTrace::CutShort(why)) => {
            event["trace"] = json!({ "complete": false, "why": why });
        }
        None => {}
    }
    ui::emit("drive.session", &event);
    match session_trace {
        Some(SessionTrace::Whole(summary)) => trace::say_kept(&summary)?,
        Some(SessionTrace::CutShort(why)) => {
            // Why the session ended says more, when that is what cut the trace short.
            return outcome.and(Err(CliError::Refused(format!(
                "the trace ends before the session did: {why}"
            ))));
        }
        _ => {}
    }
    outcome
}

/// The driver's seat of `app`.
fn connect_to_drive(app: &Credentials) -> CliResult<Driver> {
    app.connect_until(ClientRole::Driver, CONNECT_WAIT, interrupt::for_calls())
        .map_err(|error| {
            if interrupt::is_ending() {
                return CliError::Interrupted;
            }
            unreachable_app(&error).unwrap_or_else(|| CliError::Refused(error.to_string()))
        })
}

/// Writes the pixels that followed `answer` to `file`, as a PNG.
fn write_image(file: &Path, answer: &Value, rows: Option<Vec<u8>>) -> Result<(), String> {
    let rows = rows.ok_or("the app answered with no image")?;
    let mut shot = Screenshot::deserialize(answer)
        .map_err(|error| format!("the app's answer is no screenshot: {error}"))?;
    shot.pixels = Pixels::rgba8(rows);
    let png = Image::of_screenshot(shot)
        .and_then(|image| encode_png(&image))
        .map_err(|error| error.to_string())?;
    std::fs::write(file, png)
        .map_err(|error| format!("could not write {}: {error}", file.display()))
}

/// Refuses a call before anything is connected: one that begins a session, or ends or reads one
/// that is not there, one whose parameters are not the method's, one whose answer comes as events
/// nobody would read, and, unless a drive session `is_held`, one that would set, make or let go a
/// hold. Answers with the arguments of one it admits.
fn admit(row: &Row, params: Value, is_held: bool) -> CliResult<Arguments> {
    let refuse = |why: String, capability: Option<&str>| {
        let mut error = ErrorObject::new(ErrorCode::NotSupported, why.clone());
        error.capability = capability.map(str::to_owned);
        report(row, &error);
        Err(CliError::Unsupported {
            what: format!("`{}` from one command", row.name),
            reason: why,
        })
    };
    let no_command = |why: &str| refuse(why.to_owned(), None);
    let no_session = |why: String| refuse(why, Some("drive_session"));
    match row.name {
        AppLaunch::NAME => return no_command("start the app with `flui run --agent`"),
        SessionAttach::NAME => {
            return no_command(
                "each command attaches to the app its session file names (`--session`)",
            );
        }
        WindowLayoutShifts::NAME => {
            return no_command(
                "it compares with a layout an earlier call kept, and a command keeps none: `flui mcp` does, \
                 and a test holds one to a file with `expect_layout`",
            );
        }
        SessionHolds::NAME if !is_held => {
            return no_session(
                "a command holds nothing: what it makes ends with it, unless `flui drive session \
                 start` runs"
                    .into(),
            );
        }
        PerfExplain::NAME if !is_held => {
            return no_session(
                "a command holds no perf span to explain: the one it starts ends with it, unless `flui drive session \
                 start` runs"
                    .into(),
            );
        }
        SessionClose::NAME if !is_held => {
            return no_session(
                "no drive session runs: each command ends its own, and `flui run` the app".into(),
            );
        }
        _ => {}
    }
    let arguments = row
        .read(params)
        .map_err(|why| CliError::Usage(format!("`{}` cannot take this: {why}", row.name)))?;
    if let Some(why) = drive_session::unread(row.method()) {
        return no_command(why);
    }
    if is_held || arguments.change() == Change::Passes {
        return Ok(arguments);
    }
    let hold = row
        .method()
        .leaves
        .hold()
        .map_or("hold", flui_protocol::method::Hold::name);
    no_session(format!(
        "it changes the caller's {hold} hold, which the app lets go when this command ends: \
         `flui drive session start` keeps it for the commands after it"
    ))
}

/// The role a command makes a call of `row` in: the driver's seat only for one an observer may not
/// make.
fn role_for(row: &Row) -> ClientRole {
    if ClientRole::Observer.may_call(row.method().effect) {
        ClientRole::Observer
    } else {
        ClientRole::Driver
    }
}

/// Connects to the app for a call of `row`.
fn connect(session: Option<&Path>, row: &Row) -> CliResult<Driver> {
    find(session)?
        .connect(role_for(row), CONNECT_WAIT)
        .map_err(|error| {
            unreachable_app(&error)
                .unwrap_or_else(|| refused(row, &error.to_wire(), error.to_string()))
        })
}

/// What to say when nothing took the connection; `None` when the app refused it.
fn unreachable_app(error: &Error) -> Option<CliError> {
    matches!(error, Error::Io(_) | Error::Protocol { .. }).then(|| {
        CliError::Missing(format!(
            "{error}. Is the app running? Start it with `flui run --agent`."
        ))
    })
}

/// The error for a call the run refused, or that found no run.
fn refused_by_the_run(row: &Row, error: ErrorObject) -> CliError {
    report(row, &error);
    // No run took it; one that may have is an app whose state has to be read.
    if error.code == ErrorCode::Gone && error.effect.is_none() {
        CliError::Missing(error.into_fields().message)
    } else {
        CliError::Refused(error.into_fields().message)
    }
}

/// The app's window, for a call of `row` that names none.
fn only_window(driver: &mut Driver, row: &Row) -> CliResult<String> {
    let windows = driver
        .windows_once_shown()
        .map_err(|error| refused(row, &error.to_wire(), error.to_string()))?;
    match windows.as_slice() {
        [only] => Ok(only.to_string()),
        [] => {
            let none = "the app shows no window";
            let error = ErrorObject::new(ErrorCode::NotFound, none);
            report(row, &error);
            Err(CliError::Refused(none.to_owned()))
        }
        many => {
            let run = driver.hello().epoch.mark();
            let named = many.iter().map(|window| QualifiedHandle::new(window, run));
            let named: Vec<String> = named.map(|window| window.to_string()).collect();
            let element = QualifiedHandle::new(format!("{}/e12", many[0]), run);
            let which = format!(
                "the app has {} windows ({}): name one with --window, or in the element \
                 (`{element}`)",
                many.len(),
                named.join(", "),
            );
            report(row, &ErrorObject::new(ErrorCode::InvalidArgument, &which));
            Err(CliError::Usage(which))
        }
    }
}

/// The parameters of a call of `row` to send to `run`, or the refusal of one meant for another.
fn params_for(row: &Row, arguments: &Arguments, run: Option<RunMark>) -> CliResult<Value> {
    arguments
        .for_run(run)
        .map_err(|error| refused(row, &error, error.message.clone()))
}

/// The error for a call the app of `driver` refused, the handles it names written as its run's.
fn refused_in(row: &Row, error: Error, driver: &Driver) -> CliError {
    let mut wire = error.to_wire();
    qualify_refusal(&mut wire, driver.hello().epoch.mark());
    let shown = Error::from_wire(wire.clone()).to_string();
    refused(row, &wire, shown)
}

/// The error for a call the app refused: its object goes out as a `drive.error` event with
/// `--json`, `shown` to a person, with the command that shows what a subject could have been.
fn refused(row: &Row, error: &ErrorObject, shown: String) -> CliError {
    report(row, error);
    let hint = match (error.code, row.method().group()) {
        (ErrorCode::NotFound, "element") => {
            ". `flui drive window snapshot` prints the elements there are"
        }
        _ => "",
    };
    CliError::Refused(shown + hint)
}

fn report(row: &Row, error: &ErrorObject) {
    ui::emit(
        "drive.error",
        &json!({ "method": row.name, "error": error }),
    );
}

#[cfg(test)]
mod tests {
    use flui_protocol::method::Hold;

    use super::*;

    fn row(name: &str) -> &'static Row {
        Row::find(name).expect("a method of the table")
    }

    /// Over the whole table: a call that only reads or plays is sent, and one that would set,
    /// make or let go a hold is refused before anything is connected, with the capability that
    /// would keep it. In a session it is sent, unless what it leaves is events nobody would read.
    /// `flui drive call` admits by the same function.
    #[test]
    fn a_command_that_would_change_a_hold_is_refused_outside_a_drive_session() {
        let held = [
            ("clock.set", json!({ "request": { "rate": 0.0 } })),
            ("dialog.set_answerer", json!({ "answerer": "client" })),
            (
                "emulation.set_preferences",
                json!({ "preferences": { "text_scale": 2.0 } }),
            ),
            (
                "events.subscribe",
                json!({ "events": [{ "event": "window.closed" }] }),
            ),
            ("events.unsubscribe", json!({ "subscription": 1 })),
            (
                "input.inject",
                json!({ "actions": { "sources": [
                    { "type": "keys", "id": "keys", "actions": [{ "type": "down", "key": "a" }] },
                ] } }),
            ),
            (
                "input.perform_actions",
                json!({ "actions": { "sources": [
                    { "type": "keys", "id": "keys", "actions": [{ "type": "down", "key": "a" }] },
                ] } }),
            ),
            ("input.release_actions", json!({})),
            ("overlay.show_build_status", json!({ "state": "building" })),
            ("perf.explain", json!({})),
            ("perf.read", json!({ "journal": "work" })),
            ("perf.start", json!({})),
            ("perf.stop", json!({})),
            ("recording.start", json!({ "layers": ["input"] })),
            ("recording.stop", json!({ "recording": 1 })),
        ];
        let holding: Vec<&str> = flui_driver::rows::ROWS
            .iter()
            .filter(|row| {
                use flui_protocol::method::Leaves;
                matches!(row.method().leaves, Leaves::Makes(_) | Leaves::Touches(_))
            })
            .map(|row| row.name)
            .collect();
        assert_eq!(held.each_ref().map(|(name, _)| *name).as_slice(), holding);
        for (method, params) in held {
            if method == "perf.read" {
                // A read of a span's time line changes no hold: it is sent, and answered that
                // the connection has no span.
                let sent = admit(row(method), params, false).expect("a read changes no hold");
                assert!(sent.repeats(), "{method}");
                continue;
            }
            let refused =
                admit(row(method), params.clone(), false).expect_err("it would change a hold");
            assert_eq!(refused.exit_code(), 2, "{method}: {refused}");
            // What comes as events reaches nobody, whoever keeps the connection.
            let is_unread = matches!(
                row(method).method().leaves.hold(),
                Some(Hold::Recording | Hold::Subscription)
            );
            let says = if is_unread {
                "nobody would read"
            } else {
                "hold"
            };
            assert!(refused.to_string().contains(says), "{method}: {refused}");
            let in_a_session = admit(row(method), params, true);
            assert_eq!(in_a_session.is_err(), is_unread, "{method}");
        }
        let sent = [
            ("clock.set", json!({ "request": { "step_ms": 16 } })),
            ("element.tap", json!({ "target": { "element": "e5@7f2m" } })),
            ("audit.text_scale", json!({})),
            ("window.list", json!({})),
            ("app.reload", json!({})),
        ];
        for (method, params) in sent {
            admit(row(method), params, false).unwrap_or_else(|error| panic!("{method}: {error}"));
        }
    }

    /// Outside a drive session, a command that begins, ends or reads one says what does it instead.
    #[test]
    fn a_command_that_needs_a_session_says_what_begins_one() {
        for (method, params, says) in [
            ("app.launch", json!({ "target": "x" }), "flui run --agent"),
            ("session.attach", json!({}), "--session"),
            ("session.close", json!({}), "flui run"),
            ("session.holds", json!({}), "holds nothing"),
            ("perf.explain", json!({}), "no perf span"),
        ] {
            let refused =
                admit(row(method), params, false).expect_err("a session is not a command's");
            assert_eq!(refused.exit_code(), 2);
            assert!(refused.to_string().contains(says), "{method}: {refused}");
        }
    }

    #[test]
    fn parameters_that_are_not_the_methods_are_refused_unsent() {
        let refused = admit(row("wait.frames"), json!({ "frames": "two" }), false)
            .expect_err("`frames` is a number");
        assert_eq!(refused.exit_code(), 2);
        assert!(refused.to_string().contains("wait.frames"), "{refused}");
    }

    #[test]
    fn an_element_that_is_not_there_is_refused_with_how_to_see_what_is() {
        let shown = |method: &str, code| {
            let error = ErrorObject::new(code, "no");
            refused(row(method), &error, "no".into()).to_string()
        };
        let snapshot = "flui drive window snapshot";
        assert!(shown("element.tap", ErrorCode::NotFound).contains(snapshot));
        assert!(!shown("element.tap", ErrorCode::Busy).contains(snapshot));
        assert!(!shown("window.log", ErrorCode::NotFound).contains(snapshot));
    }
}
