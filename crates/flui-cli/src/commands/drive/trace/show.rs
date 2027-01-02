//! `flui drive trace show`: a trace's steps in words, and what one of them did to its window.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use flui_driver::trace::{Difference, GapRow, Row, Step, Trace, WindowEvidence};

use flui_protocol::tree::{Tree, outline};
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
        let gaps = trace.rows().iter().map(|row| match row {
            Row::Gap(GapRow { rows, .. }) => *rows,
            _ => 0,
        });
        let missing = gaps.fold(0, u64::saturating_add);
        if ui::is_json() {
            let steps: Vec<Value> = steps.iter().map(|step| summary(trace, step)).collect();
            ui::emit(
                "drive.trace",
                &json!({
                    "dir": ui::path(trace.dir()), "target": trace.header().target,
                    "complete": trace.is_complete(), "missing": missing, "steps": steps,
                }),
            );
            return Ok(());
        }
        let mut text = String::from(" step        at      took\n");
        let mut failed = None;
        let listed = steps.iter().filter(|step| self.all || !step.only_reads());
        let listed: Vec<_> = listed.collect();
        for step in &listed {
            let seq = step.command.seq;
            let took = step.took().map_or_else(|| "-".to_owned(), seconds);
            let words = line(&trace.in_words(step.command));
            let at = seconds(Duration::from_millis(step.command.t_ms));
            let _ = writeln!(text, "{seq:>5} {at:>9} {took:>9}  {words}");
            if let Some(why) = step.failure() {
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
                "Not listed: {reads} that only read the app, which `--all` lists too"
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

/// `step` as an entry of the list.
fn summary(trace: &Trace, step: &Step<'_>) -> Value {
    json!({
        "seq": step.command.seq,
        "t_ms": step.command.t_ms,
        "took_ms": step.result.map(|result| result.t_ms.saturating_sub(step.command.t_ms)),
        "method": step.command.method,
        "words": trace.in_words(step.command),
        "only_read": step.only_reads(),
        "failure": step.failure(),
    })
}

fn seconds(time: Duration) -> String {
    format!("{:.3}s", time.as_secs_f64())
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

/// What a window held at one moment, as far as the trace reads.
struct Moment<'a> {
    window_evidence: &'a WindowEvidence,
    tree: Option<Tree>,
    picture: Option<PathBuf>,
    /// Why a part of it does not read: a trace is a directory, which a copy may lack files of.
    unread: Option<String>,
}

impl<'a> Moment<'a> {
    fn read(trace: &Trace, window_evidence: &'a WindowEvidence) -> Self {
        let tree = trace.tree(window_evidence);
        let picture = window_evidence.picture.as_deref();
        let picture = picture.map(|name| trace.evidence(name)).transpose();
        let unread = tree.as_ref().err().or(picture.as_ref().err());
        let unread = unread.map(ToString::to_string);
        Self {
            window_evidence,
            tree: tree.unwrap_or_default(),
            picture: picture.unwrap_or_default(),
            unread,
        }
    }

    /// What differs between this moment and the one `after` it; none where they are of two windows, or
    /// the trace lacks the elements of either.
    fn difference_to(&self, after: &Self) -> Option<Difference> {
        let (was, is) = (self.tree.as_ref()?, after.tree.as_ref()?);
        Difference::between((self.window_evidence, was), (after.window_evidence, is))
    }

    fn to_json(&self) -> Value {
        json!({
            "window": self.window_evidence.window,
            "outline": self.tree.as_ref().map(|tree| outline(&tree.nodes)),
            "truncated": self.tree.as_ref().map(|tree| tree.truncated),
            "picture": self.picture.as_ref().map(|file| file.display().to_string()),
            "unread": self.unread,
        })
    }

    /// The elements, then [`beside`](Self::beside) them.
    fn text(&self) -> String {
        let Some(tree) = &self.tree else {
            return "(the trace holds none of its elements)\n".to_owned() + &self.beside();
        };
        let mut text = outline(&tree.nodes);
        if tree.truncated {
            text.push_str("(the window held more elements, which the trace did not read)\n");
        }
        text + &self.beside()
    }

    /// Where its picture is, and what of it does not read.
    fn beside(&self) -> String {
        let mut text = String::new();
        if let Some(file) = &self.picture {
            let _ = writeln!(text, "picture: {}", file.display());
        }
        if let Some(why) = &self.unread {
            let _ = writeln!(text, "! {}", line(why));
        }
        text
    }
}

fn one(trace: &Trace, step: &Step<'_>) -> CliResult<()> {
    let read = |window_evidence| Moment::read(trace, window_evidence);
    let before = step.before.map(read);
    let after = step.after().map(read);
    let both = before.as_ref().zip(after.as_ref());
    let difference = both.and_then(|(before, after)| before.difference_to(after));
    let result = step.result;
    if ui::is_json() {
        let mut event = summary(trace, step);
        event["params"] = step.command.params.clone();
        event["answer"] = json!(result.and_then(|result| result.ok.as_ref()));
        event["before"] = json!(before.as_ref().map(Moment::to_json));
        event["after"] = json!(after.as_ref().map(Moment::to_json));
        event["redrawn"] = json!(
            difference
                .as_ref()
                .and_then(|difference| difference.is_redrawn)
        );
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
        step.took().map_or_else(
            || "never answered".to_owned(),
            |took| format!("took {}", seconds(took))
        ),
        line(&trace.in_words(step.command)),
    );
    if let Some(why) = step.failure() {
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
            let _ = writeln!(text, "\n{} before the step:", before.window_evidence.window);
            text.push_str(&before.text());
        }
        None => text.push_str("\nThe trace does not say what the window showed before the step\n"),
    }
    if let Some((difference, after)) = difference.as_ref().zip(after.as_ref()) {
        text.push_str("\nwhat the step changed (- before, + after, ~ its actions alone):\n");
        for line in &difference.lines {
            let _ = writeln!(text, "{line}");
        }
        if let Some(nothing) = difference.without_lines(trace.header().privacy) {
            let _ = writeln!(text, "({nothing})");
        }
        if difference.elements.truncated {
            text.push_str(
                "(the window held more elements than the trace read: one that is said to have gone or \
                 come may only have moved past the last it read)\n",
            );
        }
        text.push_str(&after.beside());
    } else if let Some(after) = &after {
        let is_another = before
            .as_ref()
            .is_some_and(|before| before.window_evidence.window != after.window_evidence.window);
        let another = if is_another { ", another window" } else { "" };
        let _ = writeln!(
            text,
            "\n{} after the step{another}:",
            after.window_evidence.window
        );
        text.push_str(&after.text());
    }
    answer::to_stdout(&text)
}
