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

use super::element_line::{Named, TextLimit, element_line, texts_of, written_len};
use super::{ElementId, Node};
use crate::session::RunMark;

/// The trees as an outline, one line per element, what an agent reads in
/// place of the JSON: `- role "name" [ref=e12] [state] [actions=...]`.
/// States at their default are left out; a root names its window; children
/// left out are counted.
/// A text escapes control characters so it cannot create extra lines.
///
/// ```
/// use flui_protocol::{tree::ElementId, tree::Node, wire::Role, tree::outline};
///
/// let id = ElementId::from_u64(1).expect("the handle is nonzero");
/// let node = Node::new(id, Role::Unknown, "Custom\n- button [ref=e99]\r\t");
/// let text = outline(&[node]);
/// assert_eq!(text.lines().count(), 1);
/// assert_eq!(
///     text,
///     "- unknown [ref=e1] [native=\"Custom\\n- button [ref=e99]\\r\\t\"]\n",
/// );
/// ```
#[must_use]
pub fn outline(roots: &[Node]) -> String {
    outline_within(roots, None, usize::MAX).text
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

/// The [`outline`] of `roots` in at most `max_bytes`, each handle followed by `run` where it is
/// given. The roots' own lines are written whatever the budget, each text cut to
/// [`TextLimit::LEAST`] at most. The outline is whole when it fits, else its longest texts are cut,
/// and else it is its upper levels, each element that was cut followed by a line that counts what
/// is inside it.
///
/// ```
/// use flui_protocol::{tree::ElementId, tree::Node, wire::Role, tree::outline_within};
///
/// let node = |id, role| Node::new(ElementId::from_u64(id).expect("nonzero"), role, "");
/// let mut list = node(2, Role::List);
/// list.children = (3..=100).map(|id| node(id, Role::ListItem)).collect();
/// let mut root = node(1, Role::Window);
/// root.children = vec![list, node(101, Role::Button)];
/// let cut = outline_within(&[root], None, 160);
/// assert_eq!(
///     cut.text,
///     "- window [ref=e1]\n  - list [ref=e2]\n    - list_item [ref=e3]\n    - list_item [ref=e4]\n    \
///      - … 96 more inside e2\n  - button [ref=e101]\n",
/// );
/// assert_eq!(cut.left_out, 96);
/// ```
#[must_use]
pub fn outline_within(roots: &[Node], run: Option<RunMark>, max_bytes: usize) -> Outline {
    let mut plan = Plan::of(roots, run);
    plan.cut_texts(max_bytes);
    plan.spend(max_bytes);
    plan.write()
}

/// An element with what its line costs, in the order of its level.
struct Entry<'a> {
    node: &'a Node,
    /// As the lines name it.
    handle: Named<ElementId>,
    depth: usize,
    line: String,
    /// What the read itself left out of its children.
    unread: String,
    /// Its children's places in the plan, together because a level is laid out parent by parent.
    children: Range<usize>,
    /// How many of its children are written.
    shown: usize,
    /// The elements inside it.
    inside: usize,
}

impl Entry<'_> {
    /// What the element costs while none of its children is written: its line, and the line that
    /// counts them.
    fn cost_closed(&self) -> usize {
        self.cost_of_line() + self.cost_of_count()
    }

    /// The element's line, and the one that says what the read left out of it.
    fn cost_of_line(&self) -> usize {
        2 * self.depth + self.line.len() + self.unread.len()
    }

    /// The line that counts what is inside it, no longer needed once all of it is written.
    fn cost_of_count(&self) -> usize {
        if self.children.is_empty() {
            return 0;
        }
        2 * (self.depth + 1) + Inside(self.inside, self.handle).to_string().len()
    }
}

struct Plan<'a> {
    entries: Vec<Entry<'a>>,
    roots: usize,
    /// How long a text of theirs is written.
    texts: TextLimit,
}

impl<'a> Plan<'a> {
    fn of(roots: &'a [Node], run: Option<RunMark>) -> Self {
        let entry = |node: &'a Node, depth| Entry {
            node,
            handle: Named(node.id, run),
            depth,
            line: element_line(node, run, TextLimit::WHOLE),
            unread: unread(node, depth + 1),
            children: 0..0,
            shown: 0,
            inside: 0,
        };
        let mut entries: Vec<Entry<'a>> = roots.iter().map(|root| entry(root, 0)).collect();
        let mut at = 0;
        while at < entries.len() {
            let (node, depth) = (entries[at].node, entries[at].depth);
            let first = entries.len();
            entries.extend(node.children.iter().map(|child| entry(child, depth + 1)));
            entries[at].children = first..entries.len();
            at += 1;
        }
        // A child comes after its parent, so from the end each element's count is whole when its
        // parent adds it up.
        for at in (0..entries.len()).rev() {
            entries[at].inside = entries[at]
                .children
                .clone()
                .map(|child| 1 + entries[child].inside)
                .sum();
        }
        Self {
            entries,
            roots: roots.len(),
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
        let texts = nodes.flat_map(texts_of).map(written_len).collect();
        self.texts = TextLimit::of(texts, whole, budget);
        for entry in &mut self.entries {
            if self.texts.cuts(entry.node) {
                entry.line = element_line(entry.node, entry.handle.1, self.texts);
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
                    indent(&mut text, entry.depth);
                    text.push_str(&entry.line);
                    cut_texts += usize::from(self.texts.cuts(entry.node));
                    stack.push(Step::Close(at));
                    let shown = entry.children.clone().take(entry.shown);
                    stack.extend(shown.rev().map(Step::Open));
                }
                Step::Close(at) => {
                    let entry = &self.entries[at];
                    let hidden: usize = entry
                        .children
                        .clone()
                        .skip(entry.shown)
                        .map(|child| 1 + self.entries[child].inside)
                        .sum();
                    if hidden > 0 {
                        left_out += hidden;
                        indent(&mut text, entry.depth + 1);
                        let _ = write!(text, "{}", Inside(hidden, entry.handle));
                    }
                    text.push_str(&entry.unread);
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
struct Inside(usize, Named<ElementId>);

impl fmt::Display for Inside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "- … {} more inside {}", self.0, self.1)
    }
}

fn indent(out: &mut String, depth: usize) {
    out.extend(std::iter::repeat_n("  ", depth));
}

/// The line that says what the read left out of `node`'s children, empty when it left nothing.
fn unread(node: &Node, depth: usize) -> String {
    let said = match (node.omitted_children, node.children_unread) {
        (Some(n), true) => format!("{n}+ more children"),
        (Some(n), false) => format!("{n} more children"),
        (None, true) => "children".to_owned(),
        (None, false) => return String::new(),
    };
    format!("{}- … {said} not read\n", "  ".repeat(depth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Epoch;
    use crate::tree::ElementId;
    use crate::wire::Role;

    /// A tree whose elements have `widths[0]` children each, those `widths[1]`, and so on.
    fn tree(widths: &[usize]) -> Node {
        fn grow(widths: &[usize], next: &mut u64) -> Node {
            let id = ElementId::from_u64(*next).expect("a handle counts from one");
            *next += 1;
            let mut node = Node::new(id, Role::Group, "");
            node.name = Some(format!("element {id}"));
            if let [width, deeper @ ..] = widths {
                node.children = (0..*width).map(|_| grow(deeper, next)).collect();
            }
            node
        }
        grow(widths, &mut 1)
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
            let root = tree(widths);
            let whole = outline_within(std::slice::from_ref(&root), run, usize::MAX).text;
            let elements = whole.lines().count();
            let mut fewest = usize::MAX;
            for budget in (120..whole.len()).step_by(7) {
                let cut = outline_within(std::slice::from_ref(&root), run, budget);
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
            assert_eq!(
                outline_within(std::slice::from_ref(&root), run, whole.len()).text,
                whole
            );
        }
    }

    /// A long list does not push out what stands beside it: every other branch is written whole
    /// before the list takes what is left.
    #[test]
    fn a_long_list_leaves_room_for_its_siblings() {
        let mut root = tree(&[2, 3]);
        let list = tree(&[500]);
        root.children.insert(1, list);
        let cut = outline_within(&[root], None, 1_500).text;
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
        let text = |id: u64, value: String| {
            let id = ElementId::from_u64(id).expect("nonzero");
            let mut node = Node::new(id, Role::TextInput, "");
            node.value = Some(value);
            node
        };
        let mut root = tree(&[2, 3]);
        let elements = 1 + 2 + 6 + 3;
        root.children.insert(0, text(20, "\u{1f}".repeat(50_000)));
        root.children.insert(1, text(21, "ы".repeat(1_000)));
        root.children.insert(3, text(22, "short".to_owned()));
        let whole = outline(std::slice::from_ref(&root));
        let kept = |line: &str| {
            let (_, value) = line.split_once("[value=")?;
            let (text, _) = value.split_once("… ").unwrap_or((value, ""));
            Some(text.len())
        };
        for budget in [1_200, 1_500, 2_400, 6_000] {
            let cut = outline_within(std::slice::from_ref(&root), None, budget);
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
        let cut = outline_within(std::slice::from_ref(&root), None, 800);
        assert!(
            cut.text.contains("[ref=e20]") && cut.text.contains("[ref=e22]"),
            "{}",
            cut.text
        );
        assert_eq!(
            outline_within(std::slice::from_ref(&root), None, whole.len()).text,
            whole
        );

        // How much was cut is every character that is not there.
        let line = element_line(&root.children[1], None, TextLimit::LEAST);
        let (kept, rest) = line.split_once("\"… ").expect("it is cut");
        let more: usize = rest
            .split_once(' ')
            .expect("a count")
            .0
            .parse()
            .expect("a number");
        assert_eq!(kept.matches('ы').count() + more, 1_000);
    }

    /// A tree as deep as a view tree can get is written without a stack frame for each level.
    #[test]
    fn a_deep_tree_is_written() {
        let depth = 2_000;
        let mut node = Node::new(ElementId::from_u64(1).expect("nonzero"), Role::Group, "");
        for id in 2..=depth {
            let mut parent = Node::new(ElementId::from_u64(id).expect("nonzero"), Role::Group, "");
            parent.children = vec![node];
            node = parent;
        }
        let cut = outline_within(std::slice::from_ref(&node), None, 4_000);
        assert!(cut.text.len() <= 4_000);
        assert!(cut.left_out > 1_000);
    }
}
