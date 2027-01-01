//! The line an element is written as, and how much of its texts the line holds.
//!
//! A name, a value or an identifier is as long as the application made it: the value of an open
//! document is the document. Where the elements have a budget, the longest texts give way first,
//! each cut to the same length, so a long text takes nothing from the elements beside it.

use std::fmt::{self, Write as _};

use super::{ElementId, Node, WindowId};
use crate::arguments::ActionForm;
use crate::session::{QualifiedHandle, RunMark};
use crate::wire::{ActionName, Role};

/// The most bytes a line gives to each text of its element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextLimit(usize);

impl TextLimit {
    /// Every text whole.
    pub const WHOLE: Self = Self(usize::MAX);

    /// The least a text is cut to: enough to tell one text from another.
    pub const LEAST: Self = Self(200);

    /// The largest limit at which the lines of `nodes` of `run`, each alone and not indented, take
    /// `max_bytes`, and [`LEAST`](Self::LEAST) when none does.
    ///
    /// ```
    /// use flui_protocol::tree::{ElementId, Node, TextLimit, element_line};
    /// use flui_protocol::wire::Role;
    ///
    /// let field = |id, value: String| {
    ///     let id = ElementId::nth(id).expect("the handle is nonzero");
    ///     let mut node = Node::new(id, Role::TextInput, "");
    ///     node.value = Some(value);
    ///     node
    /// };
    /// let nodes = [field(1, "short".to_owned()), field(2, "long ".repeat(1_000))];
    /// let limit = TextLimit::within(&nodes, None, 1_000);
    /// let line = |node| element_line(node, None, limit);
    /// let lines: Vec<String> = nodes.iter().map(line).collect();
    /// assert_eq!(lines[0], "- text_input [ref=e1] [value=\"short\"]\n");
    /// assert!(lines[1].ends_with("\"… 4111 more characters]\n"), "{}", lines[1]);
    /// assert!((900..=1_000).contains(&lines.concat().len()));
    /// ```
    #[must_use]
    pub fn within<'a>(
        nodes: impl IntoIterator<Item = &'a Node>,
        run: Option<RunMark>,
        max_bytes: usize,
    ) -> Self {
        let mut whole = 0;
        let mut texts = Vec::new();
        for node in nodes {
            whole += element_line(node, run, Self::WHOLE).len();
            texts.extend(texts_of(node).map(written_len));
        }
        Self::of(texts, whole, max_bytes)
    }

    /// As [`within`](Self::within), of lines that take `whole` bytes with their `texts` whole.
    pub(super) fn of(mut texts: Vec<usize>, whole: usize, max_bytes: usize) -> Self {
        if whole <= max_bytes {
            return Self::WHOLE;
        }
        let beside_texts = whole.saturating_sub(texts.iter().sum());
        let mut left = max_bytes.saturating_sub(beside_texts);
        texts.sort_unstable();
        let mut sharing = texts.len();
        for text in texts {
            let share = left / sharing;
            if text > share {
                return Self(share.max(Self::LEAST.0));
            }
            left -= text;
            sharing -= 1;
        }
        // Unreachable while `whole` counts the texts: they and what is beside them do not fit.
        Self::LEAST
    }

    /// Whether the line of `node` cuts a text of it.
    #[must_use]
    pub fn cuts(self, node: &Node) -> bool {
        self != Self::WHOLE && texts_of(node).any(|text| written_len(text) > self.0)
    }
}

/// A handle as a line names it: with the run it is of where a front end writes the line, and
/// alone where the app or a test does, whose reader is of that run too.
#[derive(Clone, Copy)]
pub(super) struct NamedHandle<H>(pub(super) H, pub(super) Option<RunMark>);

impl<H: fmt::Display> fmt::Display for NamedHandle<H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(handle, run) = self;
        match run {
            Some(run) => QualifiedHandle::new(handle, *run).fmt(f),
            None => handle.fmt(f),
        }
    }
}

/// The element's line, those inside it aside: `- role "name" [ref=e12] [state] [actions=...]`, its
/// handle followed by `run` where that is given (`[ref=e12@7f2m]`).
/// A text longer than `limit` is written to there, followed by how much more there is.
#[must_use]
pub fn element_line(node: &Node, run: Option<RunMark>, limit: TextLimit) -> String {
    let quoted = |text| Quoted { text, limit };
    let mut out = format!("- {}", node.role.name());
    if let Some(name) = &node.name {
        let _ = write!(out, " {}", quoted(name));
    }
    let _ = write!(out, " [ref={}]", NamedHandle(node.id, run));
    if let Some(w) = &node.window {
        let _ = write!(out, " [window={}]", NamedHandle(w, run));
    }
    if node.role == Role::Unknown {
        let _ = write!(out, " [native={}]", quoted(&node.native_role));
    }
    if let Some(id) = &node.automation_id {
        let _ = write!(out, " [id={}]", quoted(id));
    }
    if let Some(identifier) = &node.identifier {
        let _ = write!(out, " [identifier={}]", quoted(identifier));
    }
    if let Some(value) = &node.value {
        let _ = write!(out, " [value={}]", quoted(value));
    }
    if let Some(description) = &node.description {
        let _ = write!(out, " [description={}]", quoted(description));
    }
    if let Some(level) = node.level {
        let _ = write!(out, " [level={level}]");
    }
    if let Some(c) = node.checked {
        let _ = write!(out, " [{c}]");
    }
    if let Some(e) = node.expanded {
        out.push_str(if e { " [expanded]" } else { " [collapsed]" });
    }
    if node.selected == Some(true) {
        out.push_str(" [selected]");
    }
    if node.disabled {
        out.push_str(" [disabled]");
    }
    if node.focused {
        out.push_str(" [focused]");
    }
    if node.gone {
        out.push_str(" [gone]");
    }
    let signature = |action, command: Option<&String>| {
        let form = node
            .forms
            .iter()
            .find(|form| form.action == action && form.command.as_ref() == command);
        form.map_or_else(String::new, |form| form.signature(limit))
    };
    if !node.actions.is_empty() {
        let actions = node.actions.iter();
        let actions: Vec<String> = actions
            .map(|&action| format!("{action}{}", signature(action, None)))
            .collect();
        let _ = write!(out, " [actions={}]", actions.join(","));
    }
    if !node.commands.is_empty() {
        let commands = node.commands.iter();
        let commands: Vec<String> = commands
            .map(|label| {
                format!(
                    "{}{}",
                    quoted(label),
                    signature(ActionName::Command, Some(label))
                )
            })
            .collect();
        let _ = write!(out, " [commands={}]", commands.join(","));
    }
    out.push('\n');
    out
}

/// `line`, an [`element_line`] as the app wrote it, with its handles as those of `run`; `None` for
/// a line of anything else. A name that holds the form of a handle is not taken for one.
///
/// ```
/// use flui_protocol::session::Epoch;
/// use flui_protocol::tree::{ElementId, Node, TextLimit, element_line, line_of_run};
/// use flui_protocol::wire::Role;
///
/// let id = ElementId::nth(12).expect("the handle is nonzero");
/// let mut node = Node::new(id, Role::Button, "");
/// node.name = Some("Save \"all\" [ref=e99]".to_owned());
/// let run = "3k7f2m9".parse::<Epoch>().expect("an epoch").mark();
/// let line = |run| element_line(&node, run, TextLimit::WHOLE);
/// assert_eq!(line_of_run(&line(None), run), Some(line(Some(run))));
/// assert_eq!(line_of_run("- … 40 more inside e12", run), None);
/// ```
#[must_use]
pub fn line_of_run(line: &str, run: RunMark) -> Option<String> {
    let after_role = line.strip_prefix("- ")?.split_once(' ')?.1;
    let after_name = match after_role.strip_prefix('"') {
        Some(name) => &name[end_of_quoted(name)?..],
        None => after_role,
    };
    let (_, from_handle) = after_name.split_once("[ref=")?;
    let (handle, rest) = from_handle.split_once(']')?;
    let handle: ElementId = handle.parse().ok()?;
    let before = &line[..line.len() - from_handle.len()];
    let mut written = format!("{before}{}]", QualifiedHandle::new(handle, run));
    // A root's window stands behind its handle.
    let window = rest
        .strip_prefix(" [window=")
        .and_then(|rest| rest.split_once(']'));
    let rest = match window {
        Some((window, rest)) => {
            let window: WindowId = window.parse().ok()?;
            let _ = write!(written, " [window={}]", QualifiedHandle::new(window, run));
            rest
        }
        None => rest,
    };
    written.push_str(rest);
    Some(written)
}

/// Where the quoted text `rest` begins inside of ends, its closing quote included.
fn end_of_quoted(rest: &str) -> Option<usize> {
    let mut is_escaped = false;
    rest.char_indices().find_map(|(at, char)| {
        let closes = char == '"' && !is_escaped;
        is_escaped = char == '\\' && !is_escaped;
        closes.then_some(at + 1)
    })
}

/// The texts of the element's line that the application or its toolkit wrote, each as long as it likes.
pub(super) fn texts_of(node: &Node) -> impl Iterator<Item = &str> {
    let native = (node.role == Role::Unknown).then_some(&node.native_role);
    [
        node.name.as_ref(),
        native,
        node.automation_id.as_ref(),
        node.identifier.as_ref(),
        node.value.as_ref(),
        node.description.as_ref(),
    ]
    .into_iter()
    .flatten()
    .chain(&node.commands)
    .map(String::as_str)
    .chain(node.forms.iter().flat_map(ActionForm::texts))
}

/// The bytes `text` takes written whole.
pub(super) fn written_len(text: &str) -> usize {
    /// Counts what is written to it.
    struct Count(usize);
    impl fmt::Write for Count {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0 += text.len();
            Ok(())
        }
    }
    let mut count = Count(0);
    let _ = write!(count, "{text:?}");
    count.0
}

/// A text in quotes with its control characters escaped, so it stays on its line, in at most as
/// many bytes as the limit.
pub(crate) struct Quoted<'a> {
    text: &'a str,
    limit: TextLimit,
}

impl<'a> Quoted<'a> {
    /// `text`, in at most as many bytes as `limit`.
    pub(crate) const fn new(text: &'a str, limit: TextLimit) -> Self {
        Self { text, limit }
    }
}

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// The quotes, and the longest mark that says how much was cut.
        const BESIDE_TEXT: usize = "\"\"… 18446744073709551615 more characters".len();
        let TextLimit(limit) = self.limit;
        if limit == usize::MAX || written_len(self.text) <= limit {
            return write!(f, "{:?}", self.text);
        }
        let mut left = limit.saturating_sub(BESIDE_TEXT);
        let cut = self
            .text
            .char_indices()
            .find_map(|(at, char)| {
                match left.checked_sub(char.escape_debug().map(char::len_utf8).sum()) {
                    Some(rest) => {
                        left = rest;
                        None
                    }
                    None => Some(at),
                }
            })
            .unwrap_or(self.text.len());
        let (kept, rest) = self.text.split_at(cut);
        write!(f, "{kept:?}… {} more characters", rest.chars().count())
    }
}
