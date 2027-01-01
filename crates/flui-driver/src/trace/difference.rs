//! What differs between two moments of a window, as a person reads it.

use std::collections::BTreeMap;
use std::fmt;

use flui_protocol::snapshot::{SnapshotDelta, TreeSnapshot};
use flui_protocol::tree::{ElementId, Node, TextLimit, Tree, element_line};

use super::format::{Privacy, WindowEvidence};

/// What differs between two moments of one window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Difference {
    /// The elements that went, that are otherwise and that came, as a client reads them.
    pub elements: SnapshotDelta,
    /// The same in the lines an outline has of them. One that is otherwise in what no line says, as in
    /// where it stands, has none.
    pub lines: Vec<DifferenceLine>,
    /// Whether the window's pixels are otherwise; none where the trace lacks the picture of either.
    pub is_redrawn: Option<bool>,
    is_same_tree: bool,
}

/// An element at one of the two moments.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DifferenceLine {
    /// Which of the two the line is of.
    pub sign: Sign,
    /// The element.
    pub element: ElementId,
    /// Its line in the outline.
    pub text: String,
}

/// Which of two moments a line is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Sign {
    /// Before: the element went, or is otherwise now.
    Before,
    /// After: the element came, or was otherwise before.
    After,
    /// After, where the element offers other actions and is the same but for them.
    Offers,
}

impl fmt::Display for Sign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Before => "-",
            Self::After => "+",
            Self::Offers => "~",
        })
    }
}

impl fmt::Display for DifferenceLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.sign, self.text)
    }
}

impl Difference {
    /// What differs between a window as it `showed` with the elements `was`, and as it `shows` with the
    /// elements `is`; none where the two are of two windows.
    #[must_use]
    pub fn between(
        (showed, was): (&WindowEvidence, &Tree),
        (shows, is): (&WindowEvidence, &Tree),
    ) -> Option<Self> {
        if showed.window != shows.window {
            return None;
        }
        let tree = |tree: &Tree| TreeSnapshot::new(shows.window, tree.clone());
        let elements = tree(was).delta_to(&tree(is), false, usize::MAX);
        let pictures = showed.picture.as_ref().zip(shows.picture.as_ref());
        Some(Self {
            lines: lines(was, &elements),
            elements,
            is_redrawn: pictures.map(|(was, is)| was != is),
            is_same_tree: showed.tree == shows.tree,
        })
    }

    /// What is said where no line differs; none where one does. `privacy`, the trace's, says whether a
    /// text that is otherwise is seen to be.
    #[must_use]
    pub fn without_lines(&self, privacy: Privacy) -> Option<String> {
        if !self.lines.is_empty() {
            return None;
        }
        let same = match (self.is_same_tree, self.is_redrawn) {
            (true, Some(true)) => "its pixels, and nothing of its elements",
            (true, Some(false)) => "nothing",
            (true, None) => "nothing of its elements",
            (false, _) => "nothing an element's line says, as where it stands",
        };
        let unseen = match privacy {
            Privacy::Redact => "; a text may have changed, which this trace leaves out",
            Privacy::KeepText => "",
        };
        Some(format!("{same}{unseen}"))
    }
}

/// The lines of `elements`, which differ from those of the tree `was`.
fn lines(was: &Tree, elements: &SnapshotDelta) -> Vec<DifferenceLine> {
    let was: BTreeMap<ElementId, &Node> = was
        .nodes
        .iter()
        .map(|node| (node.id, node.node()))
        .collect();
    let of = |sign: Sign, node: &Node| DifferenceLine {
        sign,
        element: node.id,
        text: line(node),
    };
    let mut lines = Vec::new();
    for gone in &elements.gone {
        lines.extend(was.get(&gone.element).map(|gone| of(Sign::Before, gone)));
    }
    let mut offers = Vec::new();
    for change in &elements.changed {
        let Some(was) = was.get(&change.node.id) else {
            continue;
        };
        let is = &change.node;
        // A line does not say all that a comparison sees, as whether focus may move to it.
        if line(&without_actions(was)) != line(&without_actions(is)) {
            lines.extend([of(Sign::Before, was), of(Sign::After, is)]);
        } else if line(was) != line(is) {
            offers.push(of(Sign::Offers, is));
        }
    }
    for node in &elements.appeared {
        // One of another role is another element under the same handle.
        lines.extend(was.get(&node.id).map(|was| of(Sign::Before, was)));
        lines.push(of(Sign::After, node));
    }
    lines.extend(offers);
    lines
}

/// `node` as an outline has it, its mark and its depth aside.
fn line(node: &Node) -> String {
    let line = element_line(node, None, TextLimit::WHOLE);
    line.trim_start_matches("- ").trim_end().to_owned()
}

fn without_actions(node: &Node) -> Node {
    let mut node = node.clone();
    node.actions.clear();
    node
}
