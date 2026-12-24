//! `flui drive trace show`: a trace's steps in words, and what one of them did to its window.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flui_driver::trace::{GapRow, Privacy, Row, Shown, Step, Trace, TraceError};
use flui_protocol::method::{self, MethodEffect};
use flui_protocol::snapshot::{ChangedField, SnapshotDelta, TreeSnapshot};
use flui_protocol::tree::{ElementId, Node, TextLimit, Tree, element_line, outline};
use serde_json::{Value, json};

use super::{open, printable};
use crate::commands::drive::answer;
use crate::error::{CliError, CliResult};
use crate::ui;

/// The most characters of a command, a failure or an answer written on one line: what an application
/// shows is as long as it likes. `--json` holds all of it.
const LONGEST: usize = 2_000;

#[derive(Debug, clap::Args)]
pub(in crate::commands::drive) struct Show {
    /// The trace, a directory `flui drive session start --trace` or `flui mcp --traces` wrote
    #[arg(value_name = "DIR")]
    trace: PathBuf,
    /// Show one step: its answer, the window's elements before it and what it changed of them
    #[arg(long, value_name = "N")]
    step: Option<u64>,
    /// List the commands that only read the app too
    #[arg(long, conflicts_with = "step")]
    all: bool,
}

impl Show {
    pub(super) fn execute(&self) -> CliResult<()> {
        let trace = open(&self.trace)?;
        let steps = trace.steps();
        let Some(number) = self.step else {
            return self.list(&trace, &steps);
        };
        let step = steps.iter().find(|step| step.command.seq == number);
        let step = step.ok_or_else(|| {
            let last = steps.last().map_or(0, |step| step.command.seq);
            CliError::Usage(format!(
                "the trace has no step {number}: its last is {last}"
            ))
        })?;
        one(&trace, step)
    }

    fn list(&self, trace: &Trace, steps: &[Step<'_>]) -> CliResult<()> {
        let missing: u64 = trace
            .rows()
            .iter()
            .map(|row| match row {
                Row::Gap(GapRow { rows, .. }) => *rows,
                _ => 0,
            })
            .sum();
        if ui::is_json() {
            let steps: Vec<Value> = steps.iter().map(|step| summary(trace, step)).collect();
            ui::emit(
                "drive.trace",
                &json!({
                    "dir": trace.dir(), "target": trace.header().target,
                    "complete": trace.is_complete(), "missing": missing, "steps": steps,
                }),
            );
            return Ok(());
        }
        let mut text = String::from(" step        at      took\n");
        let mut failed = None;
        let listed = steps.iter().filter(|step| self.all || !only_read(step));
        let listed: Vec<_> = listed.collect();
        for step in &listed {
            let seq = step.command.seq;
            let took = took(step).map_or_else(|| "-".to_owned(), seconds);
            let words = line(&trace.in_words(step.command));
            let at = seconds(Duration::from_millis(step.command.t_ms));
            let _ = writeln!(text, "{seq:>5} {at:>9} {took:>9}  {words}");
            if let Some(why) = why_not(step) {
                failed.get_or_insert(seq);
                let first = why.lines().next().unwrap_or_default();
                let _ = writeln!(text, "{:27}! {}", "", line(first));
            }
        }
        answer::to_stdout(&text)?;
        if !trace.is_complete() {
            ui::warning("The trace ends before its session did: what came after is not in it")?;
        }
        if missing > 0 {
            ui::warning(format!("{missing} events and captures are missing from it"))?;
        }
        let reads = steps.len() - listed.len();
        if reads > 0 {
            ui::info(format!(
                "{reads} commands that only read the app are not listed; `--all` lists them"
            ))?;
        }
        if let Some(step) = failed.or(listed.last().map(|step| step.command.seq)) {
            ui::info(format!(
                "`flui drive trace show {} --step {step}` shows the window before that step and what \
                 the step changed",
                self.trace.display()
            ))?;
        }
        Ok(())
    }
}

/// Whether `step` read the app and did no more: it neither acted nor checked, and did not fail.
fn only_read(step: &Step<'_>) -> bool {
    let method = &step.command.method;
    let acts = method::find(method).is_none_or(|row| row.effect == MethodEffect::Acts);
    !acts && !answer::is_check(method) && why_not(step).is_none()
}

/// `step` as an entry of the list.
fn summary(trace: &Trace, step: &Step<'_>) -> Value {
    json!({
        "seq": step.command.seq,
        "t_ms": step.command.t_ms,
        "took_ms": step.result.map(|result| result.t_ms.saturating_sub(step.command.t_ms)),
        "method": step.command.method,
        "words": trace.in_words(step.command),
        "only_read": only_read(step),
        "failure": why_not(step),
    })
}

/// How long `step` took to answer; none where the trace ends before it did.
fn took(step: &Step<'_>) -> Option<Duration> {
    let answered = step.result?.t_ms;
    Some(Duration::from_millis(
        answered.saturating_sub(step.command.t_ms),
    ))
}

fn seconds(time: Duration) -> String {
    format!("{:.3}s", time.as_secs_f64())
}

/// Why `step` did not do what it was sent for: it failed, was a check that did not pass, or has no
/// answer in the trace.
fn why_not(step: &Step<'_>) -> Option<String> {
    let Some(result) = step.result else {
        return Some("the trace ends before it was answered".into());
    };
    match (&result.error, &result.ok) {
        (Some(error), _) => Some(failure(error)),
        (None, Some(ok)) => answer::unmet(&step.command.method, ok),
        (None, None) => None,
    }
}

/// `error` by its cause, and in its own words where the trace keeps them.
fn failure(error: &TraceError) -> String {
    let cause = match (&error.code, &error.failure) {
        (Some(code), _) => code.to_string(),
        (None, Some(failure)) => failure.clone(),
        (None, None) => "failed".into(),
    };
    if error.is_redacted() {
        return format!("{cause} (the trace leaves out its message, as it does the app's text)");
    }
    // It names the cause itself.
    error.message.clone()
}

/// `text` on one line of a terminal, cut where it is too long for one.
fn line(text: &str) -> String {
    let cut = text.char_indices().nth(LONGEST).map(|(at, _)| at);
    let Some(cut) = cut else {
        return printable(&text);
    };
    let (kept, rest) = text.split_at(cut);
    let more = rest.chars().count();
    format!("{}… {more} more characters", printable(&kept))
}

/// What a window held at one moment, read from the trace.
struct Moment<'a> {
    shown: &'a Shown,
    tree: Option<Tree>,
    picture: Option<PathBuf>,
}

impl<'a> Moment<'a> {
    fn read(trace: &Trace, shown: &'a Shown) -> CliResult<Self> {
        let picture = shown.picture.as_deref();
        let read = || {
            Ok(Self {
                shown,
                tree: trace.tree(shown)?,
                picture: picture.map(|name| trace.evidence(name)).transpose()?,
            })
        };
        read().map_err(|error: flui_driver::Error| {
            CliError::Refused(format!(
                "what the window showed does not read: {}",
                printable(&error)
            ))
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "window": self.shown.window,
            "outline": self.tree.as_ref().map(|tree| outline(&tree.nodes)),
            "picture": self.picture,
        })
    }
}

fn one(trace: &Trace, step: &Step<'_>) -> CliResult<()> {
    let read = |shown| Moment::read(trace, shown);
    let before = step.before.map(read).transpose()?;
    let after = step.after().map(read).transpose()?;
    let both = before.as_ref().zip(after.as_ref());
    let difference = both.and_then(|(before, after)| Difference::between(before, after));
    let result = step.result;
    if ui::is_json() {
        let mut event = summary(trace, step);
        event["params"] = step.command.params.clone();
        event["answer"] = json!(result.and_then(|result| result.ok.as_ref()));
        event["before"] = json!(before.as_ref().map(Moment::to_json));
        event["after"] = json!(after.as_ref().map(Moment::to_json));
        event["changes"] = json!(difference.map(|difference| difference.elements));
        ui::emit("drive.trace_step", &event);
        return Ok(());
    }
    let mut text = String::new();
    let _ = writeln!(
        text,
        "step {} at {}, {}: {}",
        step.command.seq,
        seconds(Duration::from_millis(step.command.t_ms)),
        took(step).map_or_else(
            || "never answered".to_owned(),
            |took| format!("took {}", seconds(took))
        ),
        line(&trace.in_words(step.command)),
    );
    if let Some(why) = why_not(step) {
        for (nth, why) in why.lines().enumerate() {
            let mark = if nth == 0 { "! " } else { "  " };
            let _ = writeln!(text, "{mark}{}", line(why));
        }
    }
    if let Some(ok) = result.and_then(|result| result.ok.as_ref()) {
        let _ = writeln!(text, "answer: {}", line(&ok.to_string()));
    }
    match &before {
        Some(before) => {
            let _ = writeln!(text, "\n{} before the step:", before.shown.window);
            text.push_str(&held(before));
        }
        None => text.push_str("\nThe trace does not say what the window showed before the step\n"),
    }
    if let Some(difference) = &difference {
        text.push_str("\nwhat the step changed (- before, + after, ~ its actions alone):\n");
        text.push_str(&difference.lines(trace.header().privacy));
        text.push_str(&picture(difference.after));
    } else if let Some(after) = &after {
        let _ = writeln!(text, "\n{} after the step:", after.shown.window);
        text.push_str(&held(after));
    }
    answer::to_stdout(&text)
}

/// The elements of `moment`, and where its picture is.
fn held(moment: &Moment<'_>) -> String {
    let elements = moment.tree.as_ref().map(|tree| outline(&tree.nodes));
    let elements = elements.map_or_else(
        || "(the trace holds none of its elements)\n".to_owned(),
        |elements| elements.lines().fold(String::new(), escaped_line),
    );
    elements + &picture(moment)
}

/// Adds a line of an outline, whose texts are escaped but for what turns a line's direction.
fn escaped_line(mut text: String, line: &str) -> String {
    text.push_str(&printable(&line));
    text.push('\n');
    text
}

fn picture(moment: &Moment<'_>) -> String {
    let file = moment.picture.as_deref().map(Path::display);
    file.map_or_else(String::new, |file| format!("picture: {file}\n"))
}

/// What differs between two moments of one window.
struct Difference<'a> {
    before: &'a Moment<'a>,
    after: &'a Moment<'a>,
    elements: SnapshotDelta,
}

impl<'a> Difference<'a> {
    /// None where the moments are of two windows, or the trace lacks the elements of either.
    fn between(before: &'a Moment<'a>, after: &'a Moment<'a>) -> Option<Self> {
        if before.shown.window != after.shown.window {
            return None;
        }
        let read = |moment: &Moment<'_>| {
            let tree = moment.tree.clone()?;
            Some(TreeSnapshot::new(moment.shown.window, tree))
        };
        Some(Self {
            before,
            after,
            elements: read(before)?.delta_to(&read(after)?, false, usize::MAX),
        })
    }

    /// The lines of the elements that went, that are otherwise and that came, and of those that only
    /// offer other actions. `privacy` says whether a text that is otherwise is seen to be.
    fn lines(&self, privacy: Privacy) -> String {
        let Self {
            before,
            after,
            elements,
        } = self;
        let of = |node: &Node| {
            let line = element_line(node, None, TextLimit::WHOLE);
            printable(&line.trim_start_matches("- ").trim_end())
        };
        let nodes = before.tree.iter().flat_map(|tree| tree.nodes.iter());
        let was: BTreeMap<ElementId, &Node> = nodes.map(|node| (node.id, node.node())).collect();
        let mut text = String::new();
        for gone in &elements.gone {
            if let Some(gone) = was.get(&gone.element) {
                let _ = writeln!(text, "- {}", of(gone));
            }
        }
        let (offer, differ): (Vec<_>, Vec<_>) = elements
            .changed
            .iter()
            .partition(|now| now.changed == [ChangedField::Actions]);
        for now in differ {
            let was = was.get(&now.node.id).map(|was| of(was));
            let now = of(&now.node);
            // A line does not say all that a comparison sees, as whether focus may move to it.
            if let Some(was) = was.filter(|was| *was != now) {
                let _ = writeln!(text, "- {was}\n+ {now}");
            }
        }
        for node in &elements.appeared {
            let _ = writeln!(text, "+ {}", of(node));
        }
        for now in offer {
            let _ = writeln!(text, "~ {}", of(&now.node));
        }
        if text.is_empty() {
            let same = if before.shown.tree == after.shown.tree {
                "nothing"
            } else {
                "nothing of an element's line, but where some of them stand"
            };
            let unseen = match privacy {
                Privacy::Redact => "; a text may have changed, which this trace leaves out",
                _ => "",
            };
            return format!("({same}{unseen})\n");
        }
        text
    }
}
