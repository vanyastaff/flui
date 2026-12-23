//! An answer that holds elements as text: what a model reads of it, and what `flui drive` prints.
//!
//! An element is a line, `- role "name" [ref=e12] [state] [actions=…]`, a tree its
//! [outline](flui_protocol::tree::outline()), and what an action or a wait says beside its
//! elements the JSON of the first line. The same tree as JSON is several times as long.

use std::any::TypeId;
use std::fmt::Write as _;

use flui_protocol::act::ActOutcome;
use flui_protocol::locator::Matches;
use flui_protocol::snapshot::{NodeChange, SnapshotDelta, SnapshotReading};
use flui_protocol::tree::{Node, TextLimit, Tree, element_line, outline_within};
use flui_protocol::wait::WaitOutcome;
use serde::Deserialize as _;
use serde_json::Value;

/// Writes an answer as text, its elements within so many bytes; an error when it does not read
/// as the method's answer.
pub(super) type Written = fn(&Value, usize) -> serde_json::Result<String>;

/// How an answer of type `T` is written, for the types that hold elements.
pub(super) fn of<T: 'static>() -> Option<Written> {
    let types: [(TypeId, Written); 4] = [
        (TypeId::of::<Tree>(), |answer, budget| {
            Ok(tree(&Tree::deserialize(answer)?, budget))
        }),
        (TypeId::of::<Matches>(), |answer, budget| {
            Ok(matches(&Matches::deserialize(answer)?, budget))
        }),
        (TypeId::of::<ActOutcome>(), act),
        (TypeId::of::<WaitOutcome>(), wait),
    ];
    let (_, written) = types.into_iter().find(|(id, _)| *id == TypeId::of::<T>())?;
    Some(written)
}

fn tree(tree: &Tree, budget: usize) -> String {
    // What is wrong with the tree is said beside its elements, not in their place.
    let mut wrong = Lines::within(budget / 8, TextLimit::WHOLE);
    wrong.all(tree.diagnostics.iter().map(|diagnostic| {
        let read = serde_json::to_string(diagnostic).expect("BUG: a diagnostic serializes");
        Line::from(format!("(the published tree is wrong: {read})\n"))
    }));
    let outline = outline_within(&tree.roots, budget.saturating_sub(wrong.text.len()));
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
    text.push_str(&wrong.text);
    text
}

/// How a text that was cut is read whole.
const CUT_TEXTS: &str = "(a text with `… more characters` after it was cut: read the window with \
     its element as the root to see more of it)\n";

fn matches(found: &Matches, budget: usize) -> String {
    if found.matches.is_empty() && found.omitted == 0 {
        return "(no element matches)\n".to_owned();
    }
    let nodes = found.matches.iter().map(|one| &one.node);
    let mut lines = Lines::of(nodes.clone(), budget);
    lines.elements(nodes);
    lines.omitted(found.omitted);
    lines.end()
}

/// What an action came to, then what it changed.
fn act(answer: &Value, budget: usize) -> serde_json::Result<String> {
    let outcome = ActOutcome::deserialize(answer)?;
    let mut text = without(answer, "snapshot");
    match &outcome.snapshot {
        Some(SnapshotReading::Delta(changes)) => text.push_str(&delta(changes, budget)),
        Some(SnapshotReading::Full(whole)) => text.push_str(&tree(whole, budget)),
        _ => {}
    }
    Ok(text)
}

fn delta(changes: &SnapshotDelta, budget: usize) -> String {
    if changes.is_empty() && !changes.truncated {
        return "(no element appeared, went or changed)\n".to_owned();
    }
    let changed: Vec<String> = changes.changed.iter().map(what_changed).collect();
    // As the line it was read by named it.
    let gone = changes.gone.iter();
    let gone: Vec<String> = gone.map(|gone| format!("- {}\n", gone.element)).collect();
    // The texts are cut for what stands beside them too.
    let beside: usize = changed.iter().chain(&gone).map(String::len).sum();
    let nodes = changes.appeared.iter();
    let nodes = nodes.chain(changes.changed.iter().map(|change| &change.node));
    let texts = TextLimit::within(nodes, budget.saturating_sub(beside));
    let mut lines = Lines::within(budget, texts);
    if !changes.appeared.is_empty() {
        lines.text.push_str("appeared:\n");
        lines.elements(changes.appeared.iter());
    }
    if !changes.changed.is_empty() {
        lines.text.push_str("changed:\n");
        let elements = changes.changed.iter().map(|change| &change.node);
        lines.all(elements.zip(changed).map(|(node, changed)| Line {
            text: format!("{}{changed}", element_line(node, texts).trim_end()),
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
fn wait(answer: &Value, budget: usize) -> serde_json::Result<String> {
    let outcome = WaitOutcome::deserialize(answer)?;
    let found = &outcome.observation;
    let mut lines = Lines::of(&found.matched, budget);
    lines.text = without(answer, "observation");
    lines.elements(found.matched.iter());
    let said = u32::try_from(found.matched.len()).unwrap_or(u32::MAX);
    lines.omitted(found.count.saturating_sub(said));
    Ok(lines.end())
}

/// `answer` as a line of JSON without its `key`, which is written another way.
fn without(answer: &Value, key: &str) -> String {
    let mut rest = answer.clone();
    if let Some(rest) = rest.as_object_mut() {
        rest.remove(key);
    }
    format!("{rest}\n")
}

/// Lines within a budget, which several lists share.
struct Lines {
    text: String,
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
    fn within(budget: usize, texts: TextLimit) -> Self {
        Self {
            text: String::new(),
            left: budget,
            texts,
            are_cut: false,
        }
    }

    /// For lists that hold `nodes`, whose longest texts are cut where the lines do not fit.
    fn of<'a>(nodes: impl IntoIterator<Item = &'a Node>, budget: usize) -> Self {
        Self::within(budget, TextLimit::within(nodes, budget))
    }

    /// Writes the line of each of `nodes`, those inside it aside, until one does not fit.
    fn elements<'a>(&mut self, nodes: impl ExactSizeIterator<Item = &'a Node>) {
        let texts = self.texts;
        self.all(nodes.map(|node| Line {
            text: element_line(node, texts),
            is_cut: texts.cuts(node),
        }));
    }

    /// Writes `lines` until one does not fit, and says how many were not written.
    fn all(&mut self, lines: impl ExactSizeIterator<Item = Line>) {
        let total = lines.len();
        for (written, line) in lines.enumerate() {
            let Some(left) = self.left.checked_sub(line.text.len()) else {
                // A shorter line of a later list is no reason to go on.
                self.left = 0;
                let _ = writeln!(self.text, "- … {} more", total - written);
                return;
            };
            self.left = left;
            self.text.push_str(&line.text);
            self.are_cut |= line.is_cut;
        }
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
