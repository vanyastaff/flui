//! What `flui drive` prints of an answer.

use std::io::{self, Write as _};
use std::path::Path;

use flui_driver::rows::Row;
use flui_protocol::session::RunMark;
use flui_protocol::window::{CaptureSource, Screenshot};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::CliResult;
use crate::ui;

/// Prints `answer`, which `run` of the app gave to `row`, on standard output, the handles in it
/// written as that run's: a `drive.answer` event with `--json`, else text a person reads. `file` is
/// where the image that followed it was written.
pub(super) fn print(
    row: &Row,
    mut answer: Value,
    run: Option<RunMark>,
    file: Option<&Path>,
) -> CliResult<()> {
    if ui::is_json() {
        row.qualify(&mut answer, run);
        let mut event = json!({ "method": row.name, "result": answer });
        if let Some(file) = file {
            event["file"] = ui::path(file).into();
        }
        ui::emit("drive.answer", &event);
        return Ok(());
    }
    let said = match file.zip(read::<Screenshot>(&answer).ok()) {
        Some((file, shot)) => image_text(file, &shot),
        None => text(row, answer, run),
    };
    to_stdout(&said)
}

/// Writes `text` on standard output.
pub(super) fn to_stdout(text: &str) -> CliResult<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        // Whoever read it has what they wanted (`flui drive … | head`).
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// `answer` as text: elements as their lines, anything else as indented JSON.
fn text(row: &Row, mut answer: Value, run: Option<RunMark>) -> String {
    if let Some(lines) = row.text(&answer, run, usize::MAX) {
        return lines;
    }
    row.qualify(&mut answer, run);
    let mut whole = serde_json::to_string_pretty(&answer).expect("BUG: JSON serializes");
    whole.push('\n');
    whole
}

fn read<T: DeserializeOwned>(answer: &Value) -> serde_json::Result<T> {
    T::deserialize(answer)
}

fn image_text(file: &Path, shot: &Screenshot) -> String {
    let of = match shot.source {
        CaptureSource::Presented => "what the window presents",
        _ => "the window drawn again",
    };
    let Screenshot { width, height, .. } = shot;
    format!("{}: {width} x {height} pixels of {of}\n", file.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_protocol::session::Epoch;

    /// The text `flui mcp` answers with, whole, since a shell has no context to spare; what holds
    /// no element is its JSON. Either names the run its handles are of, where a run gave it.
    #[test]
    fn elements_are_printed_as_lines_and_anything_else_as_json() {
        let button = |id: u32| {
            json!({
                "depth": 0, "id": format!("e{id}"), "role": "button", "native_role": "button",
            })
        };
        let row = |name| Row::find(name).expect("a method of the table");
        let tree = json!({
            "truncated": false, "nodes": (1..=5000).map(button).collect::<Vec<_>>(),
        });
        let run = "3k77f2m".parse::<Epoch>().expect("an epoch").mark();
        let said = text(row("window.snapshot"), tree, Some(run));
        assert_eq!(said.lines().count(), 5000);
        assert!(said.ends_with("- button [ref=e5000@7f2m]\n"));
        let ran = json!({ "via": "synthetic", "effect": { "kind": "ran" } });
        assert_eq!(
            text(row("element.tap"), ran, Some(run)),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n"
        );
        assert_eq!(
            text(row("window.list"), json!({ "windows": ["w1"] }), Some(run)),
            "{\n  \"windows\": [\n    \"w1@7f2m\"\n  ]\n}\n"
        );
        assert_eq!(
            text(row("app.process"), json!({ "pid": 7 }), None),
            "{\n  \"pid\": 7\n}\n"
        );
    }
}
