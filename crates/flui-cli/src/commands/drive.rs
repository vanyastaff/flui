//! `flui drive`: one call of the protocol from the command line (ADR-0421 §7).
//!
//! A command connects to the app `flui run --agent` started, as an observer where an observer
//! may make the call and as the driver otherwise, calls once and exits. Every method of the
//! table is a command, `flui drive <group> <member>`, whose flags come from the schema of the
//! method's parameters ([`flag`]), and `flui drive call <method> --params <json>` takes any
//! method whole. A call of the app goes through `flui_driver`, which composes the gestures an
//! app's agent does not answer; one the run serves (`app.reload`, `app.process`) goes to the
//! run's own endpoint.
//!
//! What a call leaves in a window (a clock's rate, a recording, a contact down) is held by the
//! connection's lease, which ends with the command. A call that would only change such a hold is
//! refused before anything is sent.
//!
//! Exit codes: 0 when the app answered and what it was asked to check holds, 1 when it refused
//! or the check does not hold, 2 when the line is wrong or asks for what one command cannot do.

mod answer;
mod command;
mod flag;
mod notation;
mod row;

pub(crate) use command::DriveArgs;

use std::path::Path;
use std::time::Duration;

use flui_driver::pixels::{Image, encode_png};
use flui_driver::{Driver, Error};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{
    AppLaunch, Change, Method as _, ServedBy, SessionAttach, SessionClose, SessionHolds, WindowList,
};
use flui_protocol::session::{ClientRole, Empty};
use flui_protocol::window::{Pixels, Screenshot};
use serde::Deserialize as _;
use serde_json::{Value, json};

use crate::agent::{Credentials, run};
use crate::error::{CliError, CliResult};
use crate::ui;
use command::Call;
use flui_driver::rows::Row;

/// How long a command waits for the app to accept it: it may still be starting.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// The window a call that names none is checked with before the app is asked which it has.
const ANY_WINDOW: &str = "w1";

/// Makes the call and prints its answer.
///
/// # Errors
///
/// [`CliError::Usage`] for parameters that are not the method's or name no window of several;
/// [`CliError::Unsupported`] for a call one command cannot make; [`CliError::Missing`] when no
/// app answers; [`CliError::Refused`] when the app refuses the call, or answers a check that
/// does not hold.
pub(crate) fn execute(args: DriveArgs) -> CliResult<()> {
    let Call {
        row,
        mut params,
        output,
    } = args.call;
    admit(row, &params)?;
    let session = args.session.as_deref();
    let answer = if row.method().served_by == ServedBy::Supervisor {
        ask_the_run(session, row, params)?
    } else {
        let mut driver = connect(session, row)?;
        if row.name_window(&mut params, None) {
            let window = only_window(&mut driver, row)?;
            row.name_window(&mut params, Some(&window));
        }
        let (answer, image) = driver
            .call_with_payload(row.name, params)
            .map_err(|error| refused(row, &error.to_wire(), error.to_string()))?;
        if let Some(file) = &output {
            write_image(file, &answer, image).map_err(|why| {
                let error = ErrorObject::new(ErrorCode::Platform, why.clone());
                refused(row, &error, why)
            })?;
        }
        answer
    };
    answer::print(row, &answer, output.as_deref())?;
    match answer::unmet(row.name, &answer) {
        Some(why) => Err(CliError::Refused(why)),
        None => Ok(()),
    }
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

/// Refuses a call before anything is connected: one that begins or ends a session, one whose
/// parameters are not the method's, and one that would set, make or let go a hold.
fn admit(row: &Row, params: &Value) -> CliResult<()> {
    let one_command = |message: String| {
        let mut error = ErrorObject::new(ErrorCode::NotSupported, message.clone());
        error.capability = Some("drive_session".to_owned());
        report(row, &error);
        CliError::Unsupported {
            what: format!("`{}` from one command", row.name),
            reason: message,
        }
    };
    match row.name {
        AppLaunch::NAME => {
            return Err(one_command("start the app with `flui run --agent`".into()));
        }
        SessionAttach::NAME => {
            return Err(one_command(
                "each command attaches to the app its session file names (`--session`)".into(),
            ));
        }
        SessionHolds::NAME => {
            return Err(one_command(
                "a command holds nothing: what it makes ends with it".into(),
            ));
        }
        SessionClose::NAME => {
            return Err(one_command(
                "each command ends its own session, and `flui run` the app".into(),
            ));
        }
        _ => {}
    }
    let mut named = params.clone();
    row.name_window(&mut named, Some(ANY_WINDOW));
    let change = row
        .change(&named)
        .map_err(|why| CliError::Usage(format!("`{}` cannot take this: {why}", row.name)))?;
    if change == Change::Passes {
        return Ok(());
    }
    let hold = row
        .method()
        .leaves
        .hold()
        .map_or("hold", flui_protocol::method::Hold::name);
    Err(one_command(format!(
        "it changes the caller's {hold} hold, which the app lets go when this command ends"
    )))
}

/// Connects to the app, in the driver's seat only for a call an observer may not make.
fn connect(session: Option<&Path>, row: &Row) -> CliResult<Driver> {
    let credentials = Credentials::find(session).map_err(CliError::Missing)?;
    let endpoint = credentials.endpoint.into();
    let connected = if ClientRole::Observer.may_call(row.method().effect) {
        Driver::observe(&endpoint, &credentials.token, CONNECT_WAIT)
    } else {
        Driver::attach(&endpoint, &credentials.token, CONNECT_WAIT)
    };
    connected.map_err(|error| match error {
        Error::Io(_) | Error::Protocol { .. } => CliError::Missing(format!(
            "{error}. Is the app running? Start it with `flui run --agent`."
        )),
        error => refused(row, &error.to_wire(), error.to_string()),
    })
}

/// Makes a call the run serves, at the run endpoint its session file names.
fn ask_the_run(session: Option<&Path>, row: &Row, params: Value) -> CliResult<Value> {
    run::call(session, row.name, params).map_err(|error| {
        report(row, &error);
        // No run took it; one that may have is an app whose state has to be read.
        if error.code == ErrorCode::Gone && error.effect.is_none() {
            CliError::Missing(error.message)
        } else {
            CliError::Refused(error.message)
        }
    })
}

/// The app's window, for a call of `row` that names none.
fn only_window(driver: &mut Driver, row: &Row) -> CliResult<String> {
    let windows = driver
        .call::<WindowList>(Empty {})
        .map_err(|error| refused(row, &error.to_wire(), error.to_string()))?
        .windows;
    match windows.as_slice() {
        [only] => Ok(only.to_string()),
        [] => {
            let none = "the app has no window with content yet";
            let error = ErrorObject::new(ErrorCode::NotFound, none);
            report(row, &error);
            Err(CliError::Refused(none.to_owned()))
        }
        many => {
            let named: Vec<String> = many.iter().map(ToString::to_string).collect();
            let which = format!(
                "the app has {} windows ({}): name one with --window, or in the element \
                 (`{}/e12`)",
                many.len(),
                named.join(", "),
                named[0]
            );
            report(row, &ErrorObject::new(ErrorCode::InvalidArgument, &which));
            Err(CliError::Usage(which))
        }
    }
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
    use super::*;

    fn row(name: &str) -> &'static Row {
        Row::find(name).expect("a method of the table")
    }

    /// Over the whole table: a call that only reads or plays is sent, and one that would set,
    /// make or let go a hold is refused before anything is connected, with the capability that
    /// would keep it. `flui drive call` admits by the same function.
    #[test]
    fn a_command_that_would_change_a_hold_is_refused_outside_a_drive_session() {
        let held = [
            ("clock.set", json!({ "request": { "rate": 0.0 } })),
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
            let refused = admit(row(method), &params).expect_err("it would change a hold");
            assert_eq!(refused.exit_code(), 2, "{method}: {refused}");
            assert!(refused.to_string().contains("hold"), "{method}: {refused}");
        }
        let sent = [
            ("clock.set", json!({ "request": { "step_ms": 16 } })),
            ("element.tap", json!({ "target": { "element": "e5" } })),
            ("window.list", json!({})),
            ("app.reload", json!({})),
        ];
        for (method, params) in sent {
            admit(row(method), &params).unwrap_or_else(|error| panic!("{method}: {error}"));
        }
    }

    /// The commands that begin or end a session say what does it instead.
    #[test]
    fn a_session_is_begun_and_ended_by_flui_run() {
        for (method, params, says) in [
            ("app.launch", json!({ "target": "x" }), "flui run --agent"),
            ("session.attach", json!({}), "--session"),
            ("session.close", json!({}), "flui run"),
            ("session.holds", json!({}), "holds nothing"),
        ] {
            let refused = admit(row(method), &params).expect_err("a session is not a command's");
            assert_eq!(refused.exit_code(), 2);
            assert!(refused.to_string().contains(says), "{method}: {refused}");
        }
    }

    #[test]
    fn parameters_that_are_not_the_methods_are_refused_unsent() {
        let refused = admit(row("wait.frames"), &json!({ "frames": "two" }))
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
