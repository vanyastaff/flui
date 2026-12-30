//! What `flui drive` prints of an answer.

use std::io::{self, Write as _};
use std::path::Path;

use flui_driver::rows::Row;
use flui_driver::untrusted_text::acts_on_text;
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

/// `answer` as text that does nothing to a terminal: elements as their lines, anything else as indented JSON.
fn text(row: &Row, mut answer: Value, run: Option<RunMark>) -> String {
    if let Some(lines) = row.text(&answer, run, usize::MAX) {
        return without_effects(&lines);
    }
    row.qualify(&mut answer, run);
    let mut whole = serde_json::to_string_pretty(&answer).expect("BUG: JSON serializes");
    whole.push('\n');
    without_effects(&whole)
}

/// `text` with each character a terminal acts on, which JSON lets a string hold, as JSON may write it
/// instead: `\u202e`. The line ends are the text's own.
fn without_effects(text: &str) -> String {
    use std::fmt::Write as _;

    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\n' || !acts_on_text(c) {
            plain.push(c);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            let _ = write!(plain, "\\u{unit:04x}");
        }
    }
    plain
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

    /// What a test or an app wrote is still the same JSON, and nothing in it reaches the terminal.
    #[test]
    fn what_a_terminal_acts_on_is_written_out() {
        let row = |name| Row::find(name).expect("a method of the table");
        let summary = "a\u{1b}[2J\u{7f}\u{9b}31m\u{202e}b\n\"é";
        let said = json!({ "summary": summary });
        let shown = text(row("references.show"), said.clone(), None);
        assert_eq!(
            shown,
            "{\n  \"summary\": \"a\\u001b[2J\\u007f\\u009b31m\\u202eb\\n\\\"é\"\n}\n"
        );
        assert_eq!(serde_json::from_str::<Value>(&shown).ok(), Some(said));
    }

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
