//! The outline of a tree: a line per element, what an agent reads in place of the JSON, whole or
//! within a budget.
//!
//! A budget is spent on the elements before their texts: while cutting the longest texts makes
//! every element fit, no element is left out. What then does not fit is cut from the deepest
//! level up. An element's children are written when all of them fit, the shallowest first; then
//! what is left goes to the ones that did not, from their first child on. So a cut outline still
//! shows the whole window, less deep, and says under each element that was cut how much is inside
//! it: a depth-first cut would show one corner in full and nothing of the rest.

use std::fmt::{self, Write as _};
use std::ops::Range;

use super::element_line::{NamedHandle, TextLimit, element_line, texts_of, written_len};
use super::{ElementId, Node, Place, Preorder};
use crate::session::RunMark;

/// The trees as an outline, one line per element, what an agent reads in
/// place of the JSON: `- role "name" [ref=e12] [state] [actions=...]`, indented
/// by its depth. A line more than 64 levels down is indented by 64 and names its
/// level, `(65) - group [ref=e66]`.
/// States at their default are left out; a root names its window; children
/// left out are counted.
/// A text escapes control characters so it cannot create extra lines.
///
/// ```
/// use flui_protocol::tree::{ElementId, Node, Preorder, outline};
/// use flui_protocol::wire::Role;
///
/// let id = ElementId::nth(1).expect("the handle is nonzero");
/// let node = Node::new(id, Role::Unknown, "Custom\n- button [ref=e99]\r\t");
/// let text = outline(&Preorder::leaf(node));
/// assert_eq!(text.lines().count(), 1);
/// assert_eq!(
///     text,
///     "- unknown [ref=e1] [native=\"Custom\\n- button [ref=e99]\\r\\t\"]\n",
/// );
/// ```
#[must_use]
pub fn outline(tree: &Preorder<Node>) -> String {
    outline_within(tree, None, usize::MAX).text
}

/// An outline that may have been cut to its budget.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Outline {
    /// The lines.
    pub text: String,
    /// How many of the elements read are not among them.
    pub left_out: usize,
    /// How many of the elements among them have a text that was cut.
    pub cut_texts: usize,
}

/// The [`outline`] of `tree` in at most `max_bytes`, each handle followed by `run` where it is
/// given. The roots' own lines are written whatever the budget, each text cut to
/// [`TextLimit::LEAST`] at most. The outline is whole when it fits, else its longest texts are cut,
/// and else it is its upper levels, each element that was cut followed by a line that counts what
/// is inside it.
///
/// ```
/// use flui_protocol::tree::{ElementId, Node, Preorder, outline_within};
/// use flui_protocol::wire::Role;
///
/// let node = |id, role| Node::new(ElementId::nth(id).expect("nonzero"), role, "");
/// let leaf = |id, role| Preorder::leaf(node(id, role));
/// let rows = (3..=100).map(|id| leaf(id, Role::ListItem));
/// let list = Preorder::under(node(2, Role::List), rows);
/// let window = Preorder::under(node(1, Role::Window), [list, leaf(101, Role::Button)]);
/// let cut = outline_within(&window, None, 160);
/// assert_eq!(
///     cut.text,
///     "- window [ref=e1]\n  - list [ref=e2]\n    - list_item [ref=e3]\n    - list_item [ref=e4]\n    \
///      - … 96 more inside e2\n  - button [ref=e101]\n",
/// );
/// assert_eq!(cut.left_out, 96);
/// ```
#[must_use]
pub fn outline_within(tree: &Preorder<Node>, run: Option<RunMark>, max_bytes: usize) -> Outline {
    let mut plan = Plan::of(tree, run);
    plan.cut_texts(max_bytes);
    plan.spend(max_bytes);
    plan.write()
}

/// An element with what its line costs, in the order of its level.
struct Entry<'a> {
    node: Place<'a, Node>,
    /// As the lines name it.
    handle: NamedHandle<ElementId>,
    line: String,
    /// What the read itself left out of its children.
    unread: String,
    /// Its children's places in the plan, together because a level is laid out parent by parent.
    children: Range<usize>,
    /// How many of its children are written.
    shown: usize,
}

impl Entry<'_> {
    /// How many elements are inside it.
    fn inside(&self) -> usize {
        self.node.subtree().len() - 1
    }

    /// What the element costs while none of its children is written: its line, and the line that
    /// counts them.
    fn cost_closed(&self) -> usize {
        self.cost_of_line() + self.cost_of_count()
    }

    /// The element's line, and the one that says what the read left out of it.
    fn cost_of_line(&self) -> usize {
        let depth = self.node.depth();
        let unread = match self.unread.len() {
            0 => 0,
            unread => Indent(depth + 1).len() + unread,
        };
        Indent(depth).len() + self.line.len() + unread
    }

    /// The line that counts what is inside it, no longer needed once all of it is written.
    fn cost_of_count(&self) -> usize {
        if self.children.is_empty() {
            return 0;
        }
        Indent(self.node.depth() + 1).len() + Inside(self.inside(), self.handle).to_string().len()
    }
}

struct Plan<'a> {
    entries: Vec<Entry<'a>>,
    roots: usize,
    /// How long a text of theirs is written.
    texts: TextLimit,
}

impl<'a> Plan<'a> {
    fn of(tree: &'a Preorder<Node>, run: Option<RunMark>) -> Self {
        let entry = |node: Place<'a, Node>| Entry {
            node,
            handle: NamedHandle(node.id, run),
            line: element_line(&node, run, TextLimit::WHOLE),
            unread: unread(&node),
            children: 0..0,
            shown: 0,
        };
        let mut entries: Vec<Entry<'a>> = tree.roots().map(entry).collect();
        let roots = entries.len();
        let mut at = 0;
        while at < entries.len() {
            let first = entries.len();
            entries.extend(entries[at].node.children().map(entry));
            entries[at].children = first..entries.len();
            at += 1;
        }
        Self {
            entries,
            roots,
            texts: TextLimit::WHOLE,
        }
    }

    /// Cuts the longest texts of a tree that does not fit `budget`, so that all of its elements
    /// do where they can.
    fn cut_texts(&mut self, budget: usize) {
        let whole = self.cost_of_lines();
        if whole <= budget {
            return;
        }
        let nodes = self.entries.iter().map(|entry| entry.node);
        let texts = nodes
            .flat_map(|node| texts_of(node.node()))
            .map(written_len)
            .collect();
        self.texts = TextLimit::of(texts, whole, budget);
        for entry in &mut self.entries {
            if self.texts.cuts(&entry.node) {
                entry.line = element_line(&entry.node, entry.handle.1, self.texts);
            }
        }
    }

    /// What the whole tree costs.
    fn cost_of_lines(&self) -> usize {
        self.entries.iter().map(Entry::cost_of_line).sum()
    }

    /// Chooses the children to write.
    fn spend(&mut self, budget: usize) {
        // The lines that count what was cut are part of a level's cost, so a tree that fits whole
        // is found before they are asked for.
        if self.cost_of_lines() <= budget {
            for entry in &mut self.entries {
                entry.shown = entry.children.len();
            }
            return;
        }
        let mut written = vec![false; self.entries.len()];
        written[..self.roots].fill(true);
        let roots: usize = self.entries[..self.roots]
            .iter()
            .map(Entry::cost_closed)
            .sum();
        let mut left = budget.saturating_sub(roots);
        let mut cut = Vec::new();
        for at in 0..self.entries.len() {
            let entry = &self.entries[at];
            if !written[at] || entry.children.is_empty() {
                continue;
            }
            let children = entry.children.clone();
            let cost: usize = self.entries[children.clone()]
                .iter()
                .map(Entry::cost_closed)
                .sum();
            let freed = entry.cost_of_count();
            if cost > left.saturating_add(freed) {
                cut.push(at);
                continue;
            }
            left = left.saturating_add(freed) - cost;
            self.entries[at].shown = children.len();
            written[children].fill(true);
        }
        for at in cut {
            for child in self.entries[at].children.clone() {
                let cost = self.entries[child].cost_closed();
                let Some(rest) = left.checked_sub(cost) else {
                    break;
                };
                left = rest;
                self.entries[at].shown += 1;
            }
        }
    }

    fn write(&self) -> Outline {
        let mut text = String::new();
        let mut left_out = 0;
        let mut cut_texts = 0;
        // What is still to be written, the next on top: an element, or the end of one.
        let mut stack: Vec<Step> = (0..self.roots).rev().map(Step::Open).collect();
        while let Some(step) = stack.pop() {
            match step {
                Step::Open(at) => {
                    let entry = &self.entries[at];
                    let _ = write!(text, "{}{}", Indent(entry.node.depth()), entry.line);
                    cut_texts += usize::from(self.texts.cuts(&entry.node));
                    stack.push(Step::Close(at));
                    let shown = entry.children.clone().take(entry.shown);
                    stack.extend(shown.rev().map(Step::Open));
                }
                Step::Close(at) => {
                    let entry = &self.entries[at];
                    let inner = Indent(entry.node.depth() + 1);
                    let hidden: usize = entry
                        .children
                        .clone()
                        .skip(entry.shown)
                        .map(|child| 1 + self.entries[child].inside())
                        .sum();
                    if hidden > 0 {
                        left_out += hidden;
                        let _ = write!(text, "{inner}{}", Inside(hidden, entry.handle));
                    }
                    if !entry.unread.is_empty() {
                        let _ = write!(text, "{inner}{}", entry.unread);
                    }
                }
            }
        }
        Outline {
            text,
            left_out,
            cut_texts,
        }
    }
}

enum Step {
    Open(usize),
    Close(usize),
}

/// The line that says how many elements inside one were cut.
struct Inside(usize, NamedHandle<ElementId>);

impl fmt::Display for Inside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "- … {} more inside {}", self.0, self.1)
    }
}

/// How many levels a line is indented by at most. A deeper one names its level instead, so what a tree
/// costs to write is its elements' lines, however deep a peer says that they stand.
const DEEPEST_INDENT: usize = 64;

/// What a line that many levels down begins with: two spaces for each level, and past
/// [`DEEPEST_INDENT`] of them the level itself, `(70) `.
#[derive(Clone, Copy)]
pub(super) struct Indent(pub(super) usize);

impl Indent {
    /// How long it is written.
    fn len(self) -> usize {
        if self.0 <= DEEPEST_INDENT {
            return 2 * self.0;
        }
        2 * DEEPEST_INDENT + format!("({}) ", self.0).len()
    }
}

impl fmt::Display for Indent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for _ in 0..self.0.min(DEEPEST_INDENT) {
            f.write_str("  ")?;
        }
        if self.0 > DEEPEST_INDENT {
            write!(f, "({}) ", self.0)?;
        }
        Ok(())
    }
}

/// The line that says what the read left out of `node`'s children, empty when it left nothing.
fn unread(node: &Node) -> String {
    let said = match (node.omitted_children, node.children_unread) {
        (Some(n), true) => format!("{n}+ more children"),
        (Some(n), false) => format!("{n} more children"),
        (None, true) => "children".to_owned(),
        (None, false) => return String::new(),
    };
    format!("- … {said} not read\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Epoch;
    use crate::tree::{ElementId, PreorderWriter, normalized_outline};
    use crate::wire::Role;

    /// A tree whose elements have `widths[0]` children each, those `widths[1]`, and so on.
    fn tree(widths: &[usize]) -> Preorder<Node> {
        fn grow(widths: &[usize], next: &mut u32) -> Preorder<Node> {
            let id = ElementId::nth(*next).expect("a handle counts from one");
            *next += 1;
            let mut node = Node::new(id, Role::Group, "");
            node.name = Some(format!("element {id}"));
            let (width, deeper) = widths.split_first().unwrap_or((&0, &[]));
            Preorder::under(node, (0..*width).map(|_| grow(deeper, next)))
        }
        grow(widths, &mut 1)
    }

    /// The tree of `widths` with its branches as `arrange` puts them, others among them.
    fn arranged(
        widths: &[usize],
        arrange: impl FnOnce(Vec<Preorder<Node>>) -> Vec<Preorder<Node>>,
    ) -> Preorder<Node> {
        let tree = tree(widths);
        let root = tree.first().expect("it has a root");
        let branches = root.children().map(Place::to_tree).collect();
        Preorder::under(root.node().clone(), arrange(branches))
    }

    /// Whatever the budget and the tree's shape, the text keeps to it, and every element is either
    /// a line of the whole outline, in its order, or counted.
    #[test]
    fn a_cut_outline_keeps_to_its_budget_and_counts_what_it_leaves_out() {
        let run: Epoch = "3zzzzzz".parse().expect("an epoch");
        let marked = Some(run.mark());
        for (run, widths) in [
            (None, &[3, 4, 5][..]),
            (marked, &[3, 4, 5]),
            (marked, &[200]),
            (None, &[1, 1, 1, 1, 60]),
            (None, &[40, 2]),
            (marked, &[2, 40]),
        ] {
            let tree = tree(widths);
            let whole = outline_within(&tree, run, usize::MAX).text;
            let elements = whole.lines().count();
            let mut fewest = usize::MAX;
            for budget in (120..whole.len()).step_by(7) {
                let cut = outline_within(&tree, run, budget);
                assert!(
                    cut.text.len() <= budget,
                    "{} bytes of {budget} for {widths:?}",
                    cut.text.len()
                );
                let (counts, written): (Vec<&str>, Vec<&str>) = cut
                    .text
                    .lines()
                    .partition(|line| line.contains("more inside"));
                assert_eq!(written.len() + cut.left_out, elements);
                let counted: usize = counts
                    .iter()
                    .map(|line| {
                        let count = line.trim_start().trim_start_matches("- … ");
                        let count = count.split_once(' ').expect("a count").0;
                        count.parse::<usize>().expect("a number")
                    })
                    .sum();
                assert_eq!(counted, cut.left_out);
                let mut rest = whole.lines();
                assert!(
                    written.iter().all(|line| rest.any(|other| other == *line)),
                    "the lines are the whole outline's, in its order"
                );
                fewest = fewest.min(written.len());
            }
            assert!(fewest < elements, "some budget cut {widths:?}");
            assert_eq!(outline_within(&tree, run, whole.len()).text, whole);
        }
    }

    /// A long list does not push out what stands beside it: every other branch is written whole
    /// before the list takes what is left.
    #[test]
    fn a_long_list_leaves_room_for_its_siblings() {
        let long = arranged(&[2, 3], |mut branches| {
            branches.insert(1, tree(&[500]));
            branches
        });
        let cut = outline_within(&long, None, 1_500).text;
        let beside = cut
            .lines()
            .filter(|line| line.starts_with("    - group"))
            .count();
        assert!(beside > 6, "{beside} lines at that depth: {cut}");
        assert!(
            cut.trim_end()
                .lines()
                .last()
                .is_some_and(|line| line.contains("element e9")),
            "the last branch is there to its end: {cut}"
        );
    }

    /// A text of any length takes nothing from the elements beside it: while cutting the longest
    /// texts is enough, every element is a line, and each of the long ones keeps as much as the
    /// other.
    #[test]
    fn long_texts_are_cut_before_any_element_is() {
        let text = |id: u32, value: String| {
            let id = ElementId::nth(id).expect("nonzero");
            let mut node = Node::new(id, Role::TextInput, "");
            node.value = Some(value);
            Preorder::leaf(node)
        };
        let elements = 1 + 2 + 6 + 3;
        let tree = arranged(&[2, 3], |mut branches| {
            branches.insert(1, text(22, "short".to_owned()));
            branches.insert(0, text(21, "ы".repeat(1_000)));
            branches.insert(0, text(20, "\u{1f}".repeat(50_000)));
            branches
        });
        let whole = outline(&tree);
        let kept = |line: &str| {
            let (_, value) = line.split_once("[value=")?;
            let (text, _) = value.split_once("… ").unwrap_or((value, ""));
            Some(text.len())
        };
        for budget in [1_200, 1_500, 2_400, 6_000] {
            let cut = outline_within(&tree, None, budget);
            assert!(cut.text.len() <= budget, "{} of {budget}", cut.text.len());
            assert!(
                cut.text.len() > budget - 50,
                "{} of {budget}",
                cut.text.len()
            );
            assert_eq!((cut.left_out, cut.text.lines().count()), (0, elements));
            assert!(cut.text.contains("[value=\"short\"]"), "{}", cut.text);
            let mut lengths: Vec<usize> = cut.text.lines().filter_map(kept).collect();
            lengths.sort_unstable();
            let is_second_whole = cut.text.contains(&"ы".repeat(1_000));
            assert_eq!(
                is_second_whole,
                budget == 6_000,
                "it is cut only while it has to be"
            );
            assert_eq!(cut.cut_texts, if is_second_whole { 1 } else { 2 });
            assert!(
                is_second_whole || lengths[2] - lengths[1] < 12,
                "{lengths:?}"
            );
        }
        // One that is longer than the budget by itself does not hide what comes after it.
        let cut = outline_within(&tree, None, 800);
        assert!(
            cut.text.contains("[ref=e20]") && cut.text.contains("[ref=e22]"),
            "{}",
            cut.text
        );
        assert_eq!(outline_within(&tree, None, whole.len()).text, whole);

        // How much was cut is every character that is not there.
        let long = tree
            .iter()
            .find(|node| Some(node.id) == ElementId::nth(21))
            .expect("it is there");
        let line = element_line(&long, None, TextLimit::LEAST);
        let (kept, rest) = line.split_once("\"… ").expect("it is cut");
        let more: usize = rest
            .split_once(' ')
            .expect("a count")
            .0
            .parse()
            .expect("a number");
        assert_eq!(kept.matches('ы').count() + more, 1_000);
    }

    /// The labels of an element's commands are texts as its name is: cut where they are long, and no line of
    /// the outline is made by what stands in one.
    #[test]
    fn the_labels_of_commands_are_cut_and_quoted_as_texts() {
        let commands = |labels: &[&str]| {
            let id = ElementId::nth(1).expect("nonzero");
            let mut node = Node::new(id, Role::Group, "");
            node.commands = labels.iter().map(|&label| label.to_owned()).collect();
            Preorder::leaf(node)
        };
        let forged = commands(&["Say \"hi\"\n- button \"Pay\" [ref=e9]", "Mute"]);
        let line = outline(&forged);
        assert_eq!(line.lines().count(), 1, "{line}");
        assert!(line.contains(r#"[commands="Say \"hi\"\n- "#), "{line}");

        let long = commands(&["Mute", &"ы".repeat(1_000)]);
        let cut = outline_within(&long, None, 300);
        assert!(cut.text.len() <= 300, "{}", cut.text);
        assert_eq!((cut.left_out, cut.cut_texts), (0, 1), "{}", cut.text);
        assert!(cut.text.contains("[commands=\"Mute\",\"ы"), "{}", cut.text);
    }

    /// A line past the deepest indentation names its level, so an outline is as long as its elements'
    /// lines and not as long times as deep: also where a peer says of each element that the read left
    /// something out of it.
    #[test]
    fn a_deep_tree_costs_its_lines_and_not_its_depth() {
        let count = 20_000;
        let mut writer = PreorderWriter::new();
        for id in 1..=count {
            let id = ElementId::nth(id).expect("nonzero");
            let mut node = Node::new(id, Role::Group, "");
            node.children_unread = true;
            writer.open(node);
        }
        let deep = writer.finish();
        let whole = outline(&deep);
        assert!(whole.len() < 20_000 * 400, "{}", whole.len());
        let line = |at: usize| whole.lines().nth(at).expect("a line for each element");
        assert_eq!(line(64), format!("{}- group [ref=e65]", "  ".repeat(64)));
        assert_eq!(
            line(65),
            format!("{}(65) - group [ref=e66]", "  ".repeat(64))
        );
        assert!(normalized_outline(&deep).len() < 20_000 * 200);

        let cut = outline_within(&deep, None, 4_000);
        assert!(cut.text.len() <= 4_000);
        assert!(cut.left_out > 19_000);
    }
}
