//! An answer as lines of text: what a model reads of it, and what `flui drive` prints.
//!
//! An element is a line, `- role "name" [ref=e12] [state] [actions=…]`, a tree its
//! [outline](flui_protocol::tree::outline()), and what an action or a wait says beside its
//! elements the JSON of the first line. The same tree as JSON is several times as long. The
//! application's code that ran is a line for each entry too, `- handler app::Home::build at
//! src/lib.rs:46:26`.

use std::any::TypeId;
use std::fmt::Write as _;

use flui_protocol::act::ActOutcome;
use flui_protocol::layout::{LayoutReading, LayoutShiftsReading};
use flui_protocol::locator::Matches;
use flui_protocol::method::{Method as _, WindowSnapshot};
use flui_protocol::overlay::SourceLocation;
use flui_protocol::perf::PerfExplanation;
use flui_protocol::session::{QualifiedHandle, RunMark};
use flui_protocol::snapshot::{NodeChange, SnapshotDelta, SnapshotReading};
use flui_protocol::trail::{MarksUnseen, Trail, TrailEntry, TrailEntryId};
use flui_protocol::tree::{Node, TextLimit, Tree, element_line, outline_within};
use flui_protocol::wait::WaitOutcome;
use serde::Deserialize as _;
use serde_json::{Value, json};

use super::Row;

/// Writes an answer as text, its lines within so many bytes; an error when it does not read
/// as the method's answer.
pub(super) type Written = fn(&Value, Page<'_>) -> serde_json::Result<String>;

/// What an answer is written for.
#[derive(Clone, Copy)]
pub(super) struct Page<'a> {
    /// The method it is the answer of.
    pub(super) row: &'a Row,
    /// The run of the app that gave it, which its handles are of.
    pub(super) run: RunMark,
    /// How many bytes its elements may take.
    pub(super) budget: usize,
}

impl Page<'_> {
    /// The page with `budget` bytes for its elements.
    fn within(self, budget: usize) -> Self {
        Self { budget, ..self }
    }
}

/// How an answer of type `T` is written, for the types that are read as lines.
pub(super) fn of<T: 'static>() -> Option<Written> {
    let types: [(TypeId, Written); 8] = [
        (TypeId::of::<Tree>(), |answer, page| {
            Ok(tree(&Tree::deserialize(answer)?, page))
        }),
        (TypeId::of::<Matches>(), |answer, page| {
            Ok(matches(&Matches::deserialize(answer)?, page))
        }),
        (TypeId::of::<ActOutcome>(), act),
        (TypeId::of::<WaitOutcome>(), wait),
        (TypeId::of::<LayoutReading>(), |answer, page| {
            let reading = LayoutReading::deserialize(answer)?;
            Ok(reading.lines(Some(page.run), page.budget))
        }),
        (TypeId::of::<LayoutShiftsReading>(), |answer, _| {
            LayoutShiftsReading::deserialize(answer).map(|reading| reading.to_string())
        }),
        (TypeId::of::<PerfExplanation>(), |answer, page| {
            PerfExplanation::deserialize(answer).map(|told| told.lines(page.budget))
        }),
        (TypeId::of::<Trail>(), |answer, page| {
            Ok(trail(&Trail::deserialize(answer)?, page))
        }),
    ];
    let (_, written) = types.into_iter().find(|(id, _)| *id == TypeId::of::<T>())?;
    Some(written)
}

fn tree(tree: &Tree, page: Page<'_>) -> String {
    // What is wrong with the tree is said beside its elements, not in their place.
    let mut lines = Lines::within(page.run, page.budget / 8, TextLimit::WHOLE);
    let defects = defects(tree, page.run);
    lines.all(
        defects
            .iter()
            .map(|defect| Line::from(format!("(the published tree is wrong: {defect})\n"))),
    );
    let wrong = lines.text;
    let outline = outline_within(
        &tree.nodes,
        Some(page.run),
        page.budget.saturating_sub(wrong.len()),
    );
    let mut text = outline.text;
    if tree.truncated || outline.left_out > 0 {
        text.push_str(
            "(some elements were left out: read again with one of those above as the root to see \
             inside it)\n",
        );
    }
    if outline.cut_texts > 0 {
        text.push_str(CUT_TEXTS);
    }
    text.push_str(&wrong);
    text
}

/// What is wrong with `tree` as published, each defect as the protocol's JSON.
fn defects(tree: &Tree, run: RunMark) -> Vec<Value> {
    let mut reading = json!({ "diagnostics": tree.diagnostics });
    let snapshot = Row::find(WindowSnapshot::NAME).expect("BUG: the table has `window.snapshot`");
    snapshot.qualify(&mut reading, Some(run));
    match reading["diagnostics"].take() {
        Value::Array(defects) => defects,
        _ => Vec::new(),
    }
}

/// How a text that was cut is read whole.
const CUT_TEXTS: &str = "(a text with `… more characters` after it was cut: read the window with \
     its element as the root to see more of it)\n";

fn matches(found: &Matches, page: Page<'_>) -> String {
    if found.matches.is_empty() && found.omitted == 0 {
        return "(no element matches)\n".to_owned();
    }
    let nodes = found.matches.iter().map(|one| &one.node);
    let mut lines = Lines::of(nodes.clone(), page);
    lines.elements(nodes);
    lines.omitted(found.omitted);
    lines.end()
}

/// What an action came to, the application's code that ran for it, then what it changed.
fn act(answer: &Value, page: Page<'_>) -> serde_json::Result<String> {
    let outcome = ActOutcome::deserialize(answer)?;
    let mut text = without(answer, &["snapshot", "trail"], page);
    let ran = outcome.trail.as_ref();
    let part = page.within(page.budget / 4);
    let ran = ran.map_or_default(|trail| act_trail(trail, part));
    text.push_str(&ran);
    let page = page.within(page.budget.saturating_sub(ran.len()));
    match &outcome.snapshot {
        Some(SnapshotReading::Delta(changes)) => text.push_str(&delta(changes, page)),
        Some(SnapshotReading::Full(whole)) => text.push_str(&tree(whole, page)),
        _ => {}
    }
    Ok(text)
}

/// Where the rest of a trail is read: a tool no group but `control` lists.
const APP_TRAIL: &str = "`app.trail`, a `control` tool";

/// `, since t47@7f2m`, as a call names the entry a trail is read on from; nothing for its start.
fn since(entry: Option<TrailEntryId>, page: Page<'_>) -> String {
    entry.map_or_default(|entry| format!(", since {}", QualifiedHandle::new(entry, page.run)))
}

/// The part of the application's trail `app.trail` answers.
fn trail(trail: &Trail, page: Page<'_>) -> String {
    let (mut text, last) = ran(trail, page);
    if trail.entries.is_empty() && trail.dropped == 0 && trail.omitted == 0 {
        let since = last.map_or_default(|entry| {
            let entry = QualifiedHandle::new(entry, page.run);
            format!(" since entry {entry}")
        });
        let _ = writeln!(text, "(nothing of the app ran{since})");
    }
    text.push_str(&untold(trail, last, page));
    text
}

/// What an act's trail says: the code that ran, or that none was seen to take the act's input.
fn act_trail(trail: &Trail, page: Page<'_>) -> String {
    let (mut text, last) = ran(trail, page);
    if trail.is_unhandled() {
        let reached = trail.entries.last().map(|entry| entry.id).or(trail.since);
        let up_to = reached.map_or_default(|entry| {
            let entry = QualifiedHandle::new(entry, page.run);
            format!(", up to entry {entry}")
        });
        let _ = writeln!(text, "(no handler of the app was seen to run{up_to})");
    }
    text.push_str(&untold(trail, last, page));
    text
}

/// The entries, a line for each, `- write at src/lib.rs:47:19, 1 reader`, and the one to read on
/// from.
///
/// Those alike are one line where they last ran, so one the budget cut may have run before one that is
/// written: a part that was cut is read again from its start, in shorter answers.
fn ran(trail: &Trail, page: Page<'_>) -> (String, Option<TrailEntryId>) {
    let entries = &trail.entries;
    let Some(last) = entries.last() else {
        return (String::new(), trail.since);
    };
    let mut lines = Lines::within(page.run, page.budget, TextLimit::WHOLE);
    let written = lines.all(entries.iter().map(|entry| Line::from(entry_line(entry))));
    let text = lines.end();
    let left_out = match trail.framework {
        0 => String::new(),
        framework => format!(", {framework} of the framework's own left out"),
    };
    if written == entries.len() {
        let reached = QualifiedHandle::new(last.id, page.run);
        let text = format!("ran, up to entry {reached}{left_out}:\n{text}");
        return (text, Some(last.id));
    }
    let after = trail.since.map_or_default(|entry| {
        let entry = QualifiedHandle::new(entry, page.run);
        format!(" after entry {entry}")
    });
    let since = since(trail.since, page);
    let shorter = written.max(1);
    let text = format!(
        "ran{after}{left_out}:\n{text}(read it in parts: {APP_TRAIL}{since} with `max_entries` \
         {shorter})\n"
    );
    (text, trail.since)
}

fn entry_line(entry: &TrailEntry) -> String {
    let mut line = format!("- {}", entry.kind.name());
    if let Some(name) = &entry.name {
        // A closure is named for the function it is written in.
        let _ = write!(line, " {}", name.trim_end_matches("::{{closure}}"));
    }
    if let Some(text) = &entry.text {
        // On its own line, and nothing to a terminal, whatever it says.
        line.push(' ');
        for char in text.chars() {
            if char.is_control() {
                let _ = write!(line, "{}", char.escape_default());
            } else {
                line.push(char);
            }
        }
    }
    if let Some(SourceLocation {
        file,
        line: row,
        column,
        ..
    }) = &entry.at
    {
        let _ = write!(line, " at {file}:{row}:{column}");
    }
    match entry.taken {
        Some(true) => line.push_str(", taken"),
        Some(false) => line.push_str(", not taken"),
        None => {}
    }
    match entry.readers {
        Some(1) => line.push_str(", 1 reader"),
        Some(readers) => {
            let _ = write!(line, ", {readers} readers");
        }
        None => {}
    }
    if entry.times > 1 {
        let _ = write!(line, ", {} times", entry.times);
    }
    if entry.framework {
        line.push_str(" (the framework's own)");
    }
    line.push('\n');
    line
}

/// What `trail` leaves out after `last`, and how to read it.
fn untold(trail: &Trail, last: Option<TrailEntryId>, page: Page<'_>) -> String {
    let since = since(last, page);
    let mut text = String::new();
    if trail.entries.is_empty() && trail.framework > 0 {
        let framework = trail.framework;
        let _ = writeln!(
            text,
            "({framework} of the framework's own ran: {APP_TRAIL}, with `include_framework`)"
        );
    }
    if trail.dropped > 0 {
        let _ = writeln!(text, "({} earlier are gone)", trail.dropped);
    }
    if trail.omitted > 0 {
        let omitted = trail.omitted;
        let _ = writeln!(text, "({omitted} more: {APP_TRAIL}{since})");
    }
    if trail.input_waits {
        let _ = writeln!(
            text,
            "(some input still waits, as a tap does for a double tap's second and a wheel for its \
             end: what it runs is in {APP_TRAIL}{since})"
        );
    }
    match trail.marks_unseen {
        Some(MarksUnseen::CompiledOut) => {
            text.push_str("(a `mark!` is no code in this build, without debug assertions)\n");
        }
        Some(_) => text.push_str(
            "(no `mark!` is kept: the app's log is set up without `flui_log::marks::layer`)\n",
        ),
        None => {}
    }
    text
}

fn delta(changes: &SnapshotDelta, page: Page<'_>) -> String {
    if changes.is_empty() && !changes.truncated {
        return "(no element appeared, went or changed)\n".to_owned();
    }
    let changed: Vec<String> = changes.changed.iter().map(what_changed).collect();
    // As the line it was read by named it.
    let gone = changes.gone.iter();
    let gone: Vec<String> = gone
        .map(|gone| format!("- {}\n", QualifiedHandle::new(gone.element, page.run)))
        .collect();
    // The texts are cut for what stands beside them too.
    let beside: usize = changed.iter().chain(&gone).map(String::len).sum();
    let nodes = changes.appeared.iter();
    let nodes = nodes.chain(changes.changed.iter().map(|change| &change.node));
    let texts = TextLimit::within(nodes, Some(page.run), page.budget.saturating_sub(beside));
    let mut lines = Lines::within(page.run, page.budget, texts);
    if !changes.appeared.is_empty() {
        lines.text.push_str("appeared:\n");
        lines.elements(changes.appeared.iter());
    }
    if !changes.changed.is_empty() {
        lines.text.push_str("changed:\n");
        let elements = changes.changed.iter().map(|change| &change.node);
        lines.all(elements.zip(changed).map(|(node, changed)| Line {
            text: format!(
                "{}{changed}",
                element_line(node, Some(page.run), texts).trim_end()
            ),
            is_cut: texts.cuts(node),
        }));
    }
    if !changes.gone.is_empty() {
        lines.text.push_str("gone:\n");
        lines.all(gone.into_iter().map(Line::from));
    }
    if changes.truncated {
        lines
            .text
            .push_str("(more changed than is said here: read the window)\n");
    }
    lines.end()
}

/// What follows an element's line that says what of it changed.
fn what_changed(change: &NodeChange) -> String {
    let fields: Vec<&str> = change.changed.iter().map(|field| field.name()).collect();
    format!(" ({})\n", fields.join(", "))
}

/// How a wait ended, then the elements it found.
fn wait(answer: &Value, page: Page<'_>) -> serde_json::Result<String> {
    let outcome = WaitOutcome::deserialize(answer)?;
    let found = &outcome.observation;
    let mut lines = Lines::of(&found.matched, page);
    lines.text = without(answer, &["observation"], page);
    lines.elements(found.matched.iter());
    let said = u32::try_from(found.matched.len()).unwrap_or(u32::MAX);
    lines.omitted(found.count.saturating_sub(said));
    Ok(lines.end())
}

/// `answer`, the page's, as a line of JSON without its `keys`, which are written another way.
fn without(answer: &Value, keys: &[&str], page: Page<'_>) -> String {
    let mut rest = answer.clone();
    if let Some(rest) = rest.as_object_mut() {
        for key in keys {
            rest.remove(*key);
        }
    }
    page.row.qualify(&mut rest, Some(page.run));
    format!("{rest}\n")
}

/// Lines within a budget, which several lists share.
struct Lines {
    text: String,
    /// The run their handles are of.
    run: RunMark,
    /// The bytes left.
    left: usize,
    /// How long a text of an element is written.
    texts: TextLimit,
    /// Whether a line that was written holds a text that was cut.
    are_cut: bool,
}

/// One of them.
struct Line {
    text: String,
    is_cut: bool,
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        let is_cut = false;
        Self { text, is_cut }
    }
}

impl Lines {
    fn within(run: RunMark, budget: usize, texts: TextLimit) -> Self {
        Self {
            text: String::new(),
            run,
            left: budget,
            texts,
            are_cut: false,
        }
    }

    /// For lists that hold `nodes`, whose longest texts are cut where the lines do not fit.
    fn of<'a>(nodes: impl IntoIterator<Item = &'a Node>, page: Page<'_>) -> Self {
        let texts = TextLimit::within(nodes, Some(page.run), page.budget);
        Self::within(page.run, page.budget, texts)
    }

    /// Writes the line of each of `nodes`, those inside it aside, until one does not fit.
    fn elements<'a>(&mut self, nodes: impl ExactSizeIterator<Item = &'a Node>) {
        let (run, texts) = (self.run, self.texts);
        self.all(nodes.map(|node| Line {
            text: element_line(node, Some(run), texts),
            is_cut: texts.cuts(node),
        }));
    }

    /// Writes `lines` until one does not fit, and says how many were not written. Answers how many
    /// were.
    fn all(&mut self, lines: impl ExactSizeIterator<Item = Line>) -> usize {
        let total = lines.len();
        for (written, line) in lines.enumerate() {
            let Some(left) = self.left.checked_sub(line.text.len()) else {
                // A shorter line of a later list is no reason to go on.
                self.left = 0;
                let _ = writeln!(self.text, "- … {} more", total - written);
                return written;
            };
            self.left = left;
            self.text.push_str(&line.text);
            self.are_cut |= line.is_cut;
        }
        total
    }

    /// Says how many the answer itself left out.
    fn omitted(&mut self, count: u32) {
        if count > 0 {
            let _ = writeln!(self.text, "({count} more)");
        }
    }

    /// The text, and how to read what was cut of it.
    fn end(mut self) -> String {
        if self.are_cut {
            self.text.push_str(CUT_TEXTS);
        }
        self.text
    }
}
