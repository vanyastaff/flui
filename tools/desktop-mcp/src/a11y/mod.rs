//! The accessibility seam: one trait, one backend per OS API.
//!
//! [`AccessibilityBackend`] is what the tools call; `uia` implements it with
//! Windows UI Automation. Another OS gets its own module behind the same trait
//! (AX through `objc2-application-services` on macOS, AT-SPI through `atspi`
//! on Linux); until then [`Unsupported`] answers every call with the reason.

// Only the UI Automation backend reads ARIA roles.
#[cfg(target_os = "windows")]
mod role;
#[cfg(target_os = "windows")]
mod uia;

use std::time::Instant;

use flui_protocol::tree::{Preorder, PreorderWriter};
pub use flui_protocol::{wire::ActionName, wire::Checked, wire::Role};
#[cfg(target_os = "windows")]
pub(crate) use role::role_from_aria;
use serde::Serialize;

use crate::error::{ToolError, ToolResult};
use crate::geometry::Rect;

/// One element as the tools report it. A flag that is at its default
/// (`enabled`, an unfocused or unfocusable element) is left out, so a tree
/// costs the reader only what is notable about each node.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Node {
    /// Session handle (`"e12"`) that later calls pass as `element`.
    pub id: String,
    /// What kind of control it is, in the [`Role`] vocabulary.
    pub role: Role,
    /// What the OS calls it (a UI Automation control type on Windows).
    pub native_role: String,
    /// Accessible name (label).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Supplementary text (UI Automation's `FullDescription`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Current value, for elements with a value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Developer-assigned id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// Toolkit class name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    /// Bounds in screen coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// Whether the element accepts interaction; reported only when it does
    /// not.
    #[serde(skip_serializing_if = "std::ops::Not::not", rename = "disabled")]
    pub disabled: bool,
    /// Whether the element has keyboard focus now.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub focused: bool,
    /// Whether the element can take keyboard focus.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub focusable: bool,
    /// The checked state of a checkable element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    /// Whether an expandable element is expanded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    /// Whether a selectable item is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// The tools that act on this element.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionName>,
    /// The window (`"w3"`) this element is a root of; on roots only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// Child elements, in tree order. A reply holds them behind this one ([`listed`]).
    #[serde(skip)]
    pub children: Vec<Node>,
    /// Children left out because `max_depth` or the read's budget was
    /// reached (a lower bound past a few hundred).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omitted_children: Option<usize>,
    /// The read stopped before it had seen all of this element's children
    /// (its budget or time ran out): there may be more than the tree and
    /// `omitted_children` show. Read it with `root` for the rest.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub children_unread: bool,
    /// The element is gone: an action removed it (a Close or Delete
    /// button), and the other fields are its state from just before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// A searched property was cut or could not be read: its shown value
    /// (an empty name, `Unknown`, a trailing `…`) is not the real one, so the
    /// node matches no property query rather than a wrong one. A handle-only
    /// query still identifies it; state predicates check their own observations.
    #[serde(skip)]
    pub unmatchable: bool,
    /// State properties that were unreadable or clipped, so predicates must
    /// not treat their serialized defaults as observations.
    #[serde(skip)]
    pub unread_states: Vec<&'static str>,
    /// Whether the element holds a text value (the Value pattern), read
    /// with a call of its own.
    #[serde(skip)]
    pub has_text_value: bool,
    /// The OS window this root was read from, for the session to name.
    #[serde(skip)]
    pub native_window: Option<u32>,
}

/// `s` under Unicode full case folding, so a case-insensitive substring
/// matches the way Unicode defines it: `Straße` contains `STRASSE`, and a
/// final sigma folds like any other. Folding is per character, so a
/// substring folds the same on its own as inside a longer name.
pub fn fold(s: &str) -> String {
    caseless::default_case_fold_str(s)
}

/// The longest a string property is reported, in characters; a longer one
/// is cut and ends in `…`. A provider's strings are otherwise unbounded (a
/// text control's value is the whole document).
pub const CLIPPED_CHARS: usize = 4_096;

/// What one read of a target's windows saw.
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// One tree per window read, front to back.
    pub roots: Vec<Node>,
    /// Whether the read left anything out — at its element, byte or time
    /// budget, below its depth, or where the provider failed partway: then a
    /// search that found nothing is not proof that nothing matches.
    pub truncated: bool,
}

/// An action performed through an element's control pattern.
#[derive(Debug, Clone)]
#[cfg_attr(
    not(target_os = "windows"),
    allow(
        dead_code,
        reason = "raised by the UIA backend, the only accessibility backend built yet"
    )
)]
pub enum Action {
    /// Invoke (press) it.
    Invoke,
    /// Flip its toggle state.
    Toggle,
    /// Replace its value.
    SetValue(String),
    /// Give it keyboard focus.
    Focus,
    /// Select it within its container.
    Select,
    /// Open it (a combo box, a tree item, a menu).
    Expand,
    /// Close it.
    Collapse,
    /// Scroll its container until it is in view.
    ScrollIntoView,
}

/// Criteria for `find` and `wait_for`; every given criterion must hold.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// Exact accessible name.
    pub name: Option<String>,
    /// Case-insensitive substring of the name.
    pub name_contains: Option<String>,
    /// Case-insensitive substring of the description, where a role that
    /// must not be named (a paragraph, a caption) keeps its text.
    pub description_contains: Option<String>,
    /// A role in the tools' vocabulary (`button`) or the OS's own name
    /// (`Button`, `Edit`), case-insensitive.
    pub role: Option<String>,
    /// Exact automation id.
    pub automation_id: Option<String>,
    /// One element by its handle: what a wait for that element's state
    /// matches.
    pub element: Option<String>,
}

impl Query {
    /// Whether no criterion is given (which would match everything).
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.name_contains.is_none()
            && self.description_contains.is_none()
            && self.role.is_none()
            && self.automation_id.is_none()
            && self.element.is_none()
    }

    /// The query ready to run: each criterion at most [`CLIPPED_CHARS`]
    /// characters (no reported string is longer) and none empty but `name`
    /// (an element without a name has the empty one; nothing has an empty
    /// role or automation id, and every name contains ""), and the substring
    /// criteria folded once here rather than for every node visited.
    pub fn prepared(mut self) -> ToolResult<Self> {
        for (field, value) in [
            ("name_contains", &self.name_contains),
            ("description_contains", &self.description_contains),
            ("role", &self.role),
            ("automation_id", &self.automation_id),
        ] {
            if value.as_deref() == Some("") {
                return Err(ToolError::InvalidArgument(format!(
                    "`{field}` must not be empty; it would match nothing or everything"
                )));
            }
        }
        for (field, value) in [
            ("name", &self.name),
            ("name_contains", &self.name_contains),
            ("description_contains", &self.description_contains),
            ("role", &self.role),
            ("automation_id", &self.automation_id),
        ] {
            if value
                .as_deref()
                .is_some_and(|v| v.chars().count() > CLIPPED_CHARS)
            {
                return Err(ToolError::InvalidArgument(format!(
                    "`{field}` is longer than {CLIPPED_CHARS} characters, longer than any string a read reports"
                )));
            }
        }
        if let Some(element) = &self.element {
            let id = crate::cache::parse_handle(element, crate::error::HandleKind::Element)?;
            self.element = Some(format!("e{id}"));
        }
        self.name_contains = self.name_contains.as_deref().map(fold);
        self.description_contains = self.description_contains.as_deref().map(fold);
        Ok(self)
    }

    /// Whether `node` satisfies every given criterion. Expects a
    /// [`Self::prepared`] query (the substring criteria already folded).
    pub fn matches(&self, node: &Node) -> bool {
        let handle_only = self.element.is_some()
            && self.name.is_none()
            && self.name_contains.is_none()
            && self.description_contains.is_none()
            && self.role.is_none()
            && self.automation_id.is_none();
        if node.unmatchable && !handle_only {
            return false;
        }
        let name = node.name.as_deref().unwrap_or("");
        self.name.as_deref().is_none_or(|n| name == n)
            && self
                .name_contains
                .as_deref()
                .is_none_or(|n| fold(name).contains(n))
            && self.description_contains.as_deref().is_none_or(|d| {
                node.description
                    .as_deref()
                    .is_some_and(|text| fold(text).contains(d))
            })
            && self.role.as_deref().is_none_or(|r| {
                node.role.name().eq_ignore_ascii_case(r) || node.native_role.eq_ignore_ascii_case(r)
            })
            && self
                .automation_id
                .as_deref()
                .is_none_or(|a| node.automation_id.as_deref() == Some(a))
            && self.element.as_deref().is_none_or(|e| node.id == e)
    }

    /// The criteria, formatted for messages.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(n) = &self.name {
            parts.push(format!("name == {n:?}"));
        }
        if let Some(n) = &self.name_contains {
            parts.push(format!("name contains {n:?}"));
        }
        if let Some(d) = &self.description_contains {
            parts.push(format!("description contains {d:?}"));
        }
        if let Some(r) = &self.role {
            parts.push(format!("role == {r}"));
        }
        if let Some(a) = &self.automation_id {
            parts.push(format!("automation_id == {a:?}"));
        }
        if let Some(e) = &self.element {
            parts.push(format!("element {e}"));
        }
        parts.join(" and ")
    }
}

impl Node {
    /// The bytes of the strings this node reports.
    #[cfg_attr(
        not(target_os = "windows"),
        allow(
            dead_code,
            reason = "charged by the UIA backend, the only accessibility backend built yet"
        )
    )]
    pub fn text_bytes(&self) -> usize {
        self.id.len()
            + self.native_role.len()
            + [
                &self.name,
                &self.description,
                &self.value,
                &self.automation_id,
                &self.class_name,
            ]
            .into_iter()
            .flatten()
            .map(String::len)
            .sum::<usize>()
    }

    /// Whether a string property was cut to the longest one reported
    /// ([`CLIPPED_CHARS`] characters and a trailing `…`).
    #[cfg_attr(
        not(target_os = "windows"),
        allow(
            dead_code,
            reason = "checked by the UIA backend, the only accessibility backend built yet"
        )
    )]
    pub fn is_clipped(&self) -> bool {
        [
            &self.name,
            &self.description,
            &self.value,
            &self.automation_id,
            &self.class_name,
        ]
        .into_iter()
        .flatten()
        .any(|s| s.ends_with('…') && s.chars().count() == CLIPPED_CHARS + 1)
    }

    /// Whether a property a query searches (name, description, automation
    /// id) was cut.
    #[cfg_attr(
        not(target_os = "windows"),
        allow(
            dead_code,
            reason = "checked by the UIA backend, the only accessibility backend built yet"
        )
    )]
    pub fn searched_clipped(&self) -> bool {
        [&self.name, &self.description, &self.automation_id]
            .into_iter()
            .flatten()
            .any(|s| s.ends_with('…') && s.chars().count() == CLIPPED_CHARS + 1)
    }

    /// This node without its children, copying nothing below it.
    #[must_use]
    pub fn shallow(&self) -> Self {
        Self {
            id: self.id.clone(),
            role: self.role,
            native_role: self.native_role.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            value: self.value.clone(),
            automation_id: self.automation_id.clone(),
            class_name: self.class_name.clone(),
            rect: self.rect,
            disabled: self.disabled,
            focused: self.focused,
            focusable: self.focusable,
            checked: self.checked,
            expanded: self.expanded,
            selected: self.selected,
            actions: self.actions.clone(),
            window: self.window.clone(),
            children: Vec::new(),
            omitted_children: None,
            children_unread: false,
            gone: false,
            unmatchable: self.unmatchable,
            unread_states: self.unread_states.clone(),
            has_text_value: self.has_text_value,
            native_window: self.native_window,
        }
    }
}

/// Depth-first matches of `query` in `roots`, children dropped.
pub fn search(roots: &[Node], query: &Query) -> Vec<Node> {
    fn walk(node: &Node, query: &Query, out: &mut Vec<Node>) {
        if query.matches(node) {
            out.push(node.shallow());
        }
        for child in &node.children {
            walk(child, query, out);
        }
    }
    let mut out = Vec::new();
    for root in roots {
        walk(root, query, &mut out);
    }
    out
}

/// The trees as an outline, one line per element, what an agent reads in
/// place of the JSON: `- role "name" [ref=e12] [state] [actions=...]`.
/// States at their default are left out; a root names its window; children
/// left out are counted.
pub fn outline(roots: &[Node]) -> String {
    fn line(node: &Node, depth: usize, out: &mut String) {
        use std::fmt::Write as _;
        let _ = write!(out, "{}- {}", "  ".repeat(depth), node.role.name());
        if let Some(name) = &node.name {
            let _ = write!(out, " {name:?}");
        }
        let _ = write!(out, " [ref={}]", node.id);
        if let Some(w) = &node.window {
            let _ = write!(out, " [window={w}]");
        }
        if node.role == Role::Unknown {
            let _ = write!(out, " [native={:?}]", node.native_role);
        }
        if let Some(id) = &node.automation_id {
            let _ = write!(out, " [id={id:?}]");
        }
        if let Some(value) = &node.value {
            let _ = write!(out, " [value={value:?}]");
        }
        if let Some(description) = &node.description {
            let _ = write!(out, " [description={description:?}]");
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
        if !node.actions.is_empty() {
            let names: Vec<&str> = node.actions.iter().map(|a| a.name()).collect();
            let _ = write!(out, " [actions={}]", names.join(","));
        }
        out.push('\n');
        for child in &node.children {
            line(child, depth + 1, out);
        }
        if let Some(n) = node.omitted_children {
            let _ = writeln!(
                out,
                "{}- … {n}{} more children not read",
                "  ".repeat(depth + 1),
                if node.children_unread { "+" } else { "" }
            );
        } else if node.children_unread {
            let _ = writeln!(out, "{}- … children not read", "  ".repeat(depth + 1));
        }
    }
    let mut out = String::new();
    for root in roots {
        line(root, 0, &mut out);
    }
    out
}

/// The trees of `roots` as a reply holds them: one list, each node saying how deep it stands, as the
/// protocol of a FLUI app has it.
pub fn listed(roots: Vec<Node>) -> Preorder<Node> {
    fn write(mut node: Node, into: &mut PreorderWriter<Node>) {
        let below = std::mem::take(&mut node.children);
        into.open(node);
        for child in below {
            write(child, into);
        }
        into.close();
    }
    let mut listed = PreorderWriter::new();
    for root in roots {
        write(root, &mut listed);
    }
    listed.finish()
}

/// How many elements `roots` hold.
pub fn count(roots: &[Node]) -> usize {
    roots.iter().map(|n| 1 + count(&n.children)).sum()
}

/// A few indented lines naming the tree's elements, for timeout messages.
pub fn summarize(roots: &[Node], max_lines: usize) -> String {
    fn walk(node: &Node, depth: usize, lines: &mut Vec<String>, max: usize) {
        if lines.len() >= max {
            return;
        }
        let name = node.name.as_deref().unwrap_or("");
        lines.push(format!(
            "{}{} {} {name:?}",
            "  ".repeat(depth),
            node.id,
            node.role.name()
        ));
        for child in &node.children {
            walk(child, depth + 1, lines, max);
        }
    }
    let mut lines = Vec::new();
    for root in roots {
        walk(root, 0, &mut lines, max_lines);
    }
    if lines.is_empty() {
        "(empty)".to_owned()
    } else {
        lines.join("\n")
    }
}

/// Where a pointer click on an element lands.
#[derive(Debug, Clone, Copy)]
pub struct ClickPoint {
    /// Physical screen x.
    pub x: i32,
    /// Physical screen y.
    pub y: i32,
    /// The top-level window the element belongs to, when the backend can
    /// tell: a click must land in that window, not a sibling of the process.
    pub window: Option<u32>,
}

/// An OS accessibility API, reached from the one worker thread.
pub trait AccessibilityBackend {
    /// Whether this backend works on this OS; checked first, so an
    /// unsupported OS says so rather than failing on a target's binding.
    fn available(&self) -> ToolResult<()>;

    /// Checks session issuance without querying the provider. An unknown
    /// handle is not evidence of an element having disappeared.
    fn validate_handle(&mut self, element: &str) -> ToolResult<()>;

    /// Retires a handle after another desktop API confirms its owner is gone.
    fn invalidate_handle(&mut self, element: &str);

    /// The element trees of the given top-level windows, `max_depth` levels
    /// below each window and `max_nodes` elements in all, read until
    /// `deadline` at most. A window that closes while it is read is left
    /// out; none left is `NotFound`. Each root names its window in
    /// `native_window`.
    fn tree(
        &mut self,
        windows: &[u32],
        max_depth: usize,
        max_nodes: usize,
        deadline: Instant,
    ) -> ToolResult<Read>;

    /// The subtree under a previously issued element, read like [`Self::tree`].
    fn subtree(
        &mut self,
        element: &str,
        max_depth: usize,
        max_nodes: usize,
        deadline: Instant,
    ) -> ToolResult<Read>;

    /// Performs `action` on a previously issued element and returns its
    /// state afterwards.
    fn act(&mut self, element: &str, action: &Action) -> ToolResult<Node>;

    /// The point a click on `element` should target.
    fn click_point(&mut self, element: &str) -> ToolResult<ClickPoint>;

    /// Whether the element at `(x, y)` is `element` or one of its
    /// descendants: checked before every click on an element, since a
    /// sibling or an overlay inside the same window can appear over it after
    /// its clickable point was read.
    fn hits(&mut self, element: &str, x: i32, y: i32) -> ToolResult<bool>;

    /// Asks the accessibility API to focus a top-level window.
    fn focus_window(&mut self, window: u32) -> ToolResult<()>;
}

/// The backend for an OS without one yet.
#[derive(Debug)]
pub struct Unsupported {
    reason: String,
}

impl Unsupported {
    /// Answers every call with `reason`.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    fn err<T>(&self) -> ToolResult<T> {
        Err(ToolError::NotSupported(self.reason.clone()))
    }
}

impl AccessibilityBackend for Unsupported {
    fn available(&self) -> ToolResult<()> {
        self.err()
    }
    fn validate_handle(&mut self, _: &str) -> ToolResult<()> {
        self.err()
    }
    fn invalidate_handle(&mut self, _: &str) {}
    fn tree(&mut self, _: &[u32], _: usize, _: usize, _: Instant) -> ToolResult<Read> {
        self.err()
    }
    fn subtree(&mut self, _: &str, _: usize, _: usize, _: Instant) -> ToolResult<Read> {
        self.err()
    }
    fn act(&mut self, _: &str, _: &Action) -> ToolResult<Node> {
        self.err()
    }
    fn click_point(&mut self, _: &str) -> ToolResult<ClickPoint> {
        self.err()
    }
    fn hits(&mut self, _: &str, _: i32, _: i32) -> ToolResult<bool> {
        self.err()
    }
    fn focus_window(&mut self, _: u32) -> ToolResult<()> {
        self.err()
    }
}

/// The backend for this OS.
pub fn backend() -> Box<dyn AccessibilityBackend> {
    #[cfg(target_os = "windows")]
    {
        match uia::Uia::try_new() {
            Ok(b) => Box::new(b),
            Err(e) => Box::new(Unsupported::new(format!(
                "UI Automation failed to initialize: {e}"
            ))),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(Unsupported::new(format!(
            "accessibility tools are not supported on {} yet (UIA only)",
            std::env::consts::OS
        )))
    }
}

/// A bare node for other modules' tests.
#[cfg(test)]
pub fn tests_node() -> Node {
    tests::node("e1", Role::TextInput, "field", Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn node(id: &str, role: Role, name: &str, children: Vec<Node>) -> Node {
        Node {
            id: id.into(),
            role,
            native_role: format!("{role:?}"),
            name: (!name.is_empty()).then(|| name.into()),
            description: None,
            value: None,
            automation_id: None,
            class_name: None,
            rect: None,
            disabled: false,
            focused: false,
            focusable: false,
            checked: None,
            expanded: None,
            selected: None,
            actions: Vec::new(),
            window: None,
            children,
            omitted_children: None,
            children_unread: false,
            gone: false,
            unmatchable: false,
            unread_states: Vec::new(),
            has_text_value: false,
            native_window: None,
        }
    }

    /// The node this server serializes is flui-protocol's `Node`: its JSON
    /// reads back as one and writes out unchanged, and both outlines agree,
    /// so an in-process backend built on the protocol type answers in the
    /// same shape.
    fn the_desktop_node_is_a_protocol_node() {
        let mut field = tests_node();
        field.value = Some("draft".into());
        field.description = Some("Search the archive".into());
        field.automation_id = Some("query".into());
        field.class_name = Some("Edit".into());
        field.rect = Some(Rect {
            x: -4,
            y: 10,
            width: 120,
            height: 24,
        });
        field.focused = true;
        field.focusable = true;
        field.actions = vec![ActionName::SetValue, ActionName::Focus];
        let mut check = node("e2", Role::CheckBox, "Remember", Vec::new());
        check.checked = Some(Checked::Mixed);
        check.disabled = true;
        let mut tree = node("e3", Role::TreeItem, "Folder", Vec::new());
        tree.expanded = Some(false);
        tree.selected = Some(true);
        tree.omitted_children = Some(4);
        tree.children_unread = true;
        let mut gone = node("e4", Role::Unknown, "", Vec::new());
        gone.native_role = "Custom\n- button [ref=e99]\r\t".into();
        gone.gone = true;
        let mut root = node(
            "e5",
            Role::Window,
            "Counter",
            vec![field, check, tree, gone],
        );
        root.window = Some("w3".into());
        // Backend-private fields stay out of the wire.
        root.unmatchable = true;
        root.has_text_value = true;
        root.native_window = Some(9);
        let roots = vec![root];

        let text = outline(&roots);
        let wire = serde_json::to_value(listed(roots)).expect("desktop nodes serialize");
        let protocol: Preorder<flui_protocol::tree::Node> =
            serde_json::from_value(wire.clone()).expect("a desktop node reads as a protocol node");
        assert_eq!(
            serde_json::to_value(&protocol).ok(),
            Some(wire),
            "the protocol node writes the same JSON back"
        );
        assert_eq!(
            text.lines().count(),
            6,
            "native text cannot forge a node line"
        );
        assert!(text.contains("[native=\"Custom\\n- button [ref=e99]\\r\\t\"]"));
        assert_eq!(flui_protocol::tree::outline(&protocol), text);
    }

    fn only_a_clipped_searched_property_makes_a_node_unmatchable() {
        let cut = format!("{}…", "x".repeat(CLIPPED_CHARS));
        let mut n = node("1", Role::TextInput, "field", Vec::new());
        let bytes = n.text_bytes();
        n.description = Some(cut.clone());
        assert!(
            n.is_clipped(),
            "a cut description makes the read incomplete"
        );
        assert!(
            n.searched_clipped(),
            "description_contains searches the description"
        );
        assert_eq!(
            n.text_bytes(),
            bytes + cut.len(),
            "it counts against the budget"
        );
        n.description = None;
        n.value = Some(cut.clone());
        n.class_name = Some(cut.clone());
        assert!(n.is_clipped());
        assert!(!n.searched_clipped());
        n.automation_id = Some(cut.clone());
        assert!(n.searched_clipped());
        n.automation_id = None;
        n.name = Some(cut);
        assert!(n.searched_clipped());
    }

    fn sample() -> Vec<Node> {
        vec![node(
            "e1",
            Role::Window,
            "Counter",
            vec![
                node("e2", Role::Label, "0", vec![]),
                node("e3", Role::Button, "Increment", vec![]),
                node("e4", Role::Button, "Reset count", vec![]),
            ],
        )]
    }

    fn criteria_combine_with_and() {
        let q = Query {
            role: Some("button".into()),
            name_contains: Some("INC".into()),
            ..Query::default()
        }
        .prepared()
        .expect("BUG: short criteria are valid");
        let found = search(&sample(), &q);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "e3");
    }

    /// `name_contains` uses full case folding: a German sharp s matches its
    /// capital spelling, a final sigma matches a capital one.
    fn name_contains_folds_unicode_case() {
        let named = |name: &str| node("e1", Role::Label, name, vec![]);
        let query = |needle: &str| {
            Query {
                name_contains: Some(needle.into()),
                ..Query::default()
            }
            .prepared()
            .expect("BUG: a short criterion is valid")
        };
        assert!(query("STRASSE").matches(&named("Hauptstraße 1")));
        assert!(query("ΟΣ").matches(&named("λόγος και")));
        assert!(!query("strasse").matches(&named("Hauptstrase")));
        // The window-title filter folds the same way.
        assert!(fold("Hauptstraße").contains(&fold("STRASSE")));
    }

    /// `description_contains` searches the description the same folded
    /// way, so a paragraph (which has no name) can be found by its text;
    /// it never matches a node without one, nor the name.
    fn description_contains_finds_an_unnamed_paragraph() {
        let mut paragraph = node("e1", Role::Label, "", vec![]);
        paragraph.description = Some("Probe paragraph über STRASSE".into());
        let query = |needle: &str| {
            Query {
                description_contains: Some(needle.into()),
                ..Query::default()
            }
            .prepared()
            .expect("BUG: a short criterion is valid")
        };
        assert!(query("probe PARAGRAPH").matches(&paragraph));
        assert!(query("straße").matches(&paragraph));
        assert!(!query("probe").matches(&node("e2", Role::Label, "Probe", vec![])));
        assert_eq!(query("Probe").describe(), "description contains \"probe\"");
        assert!(
            Query {
                description_contains: Some(String::new()),
                ..Query::default()
            }
            .prepared()
            .is_err(),
            "an empty substring is refused"
        );
        assert!(
            Query {
                description_contains: Some("x".repeat(CLIPPED_CHARS + 1)),
                ..Query::default()
            }
            .prepared()
            .is_err(),
            "a criterion longer than any reported string is refused"
        );
    }

    /// A node whose searched properties were not read in full matches no
    /// query, not even `name: ""` against its missing name.
    fn an_unreadable_node_matches_nothing() {
        let mut unread = node("e1", Role::Unknown, "", vec![]);
        unread.unmatchable = true;
        let query = Query {
            name: Some(String::new()),
            ..Query::default()
        };
        assert!(!query.matches(&unread));
        unread.unmatchable = false;
        assert!(query.matches(&unread));
    }

    fn handle_only_queries_can_wait_on_independently_read_state() {
        let mut node = tests_node();
        node.unmatchable = true;
        node.focused = true;
        let query = Query {
            element: Some(node.id.clone()),
            ..Query::default()
        }
        .prepared()
        .expect("BUG: valid handle");
        let state = crate::params::StateArg {
            focused: Some(true),
            ..crate::params::StateArg::default()
        };
        let found = search(&[node.clone()], &query);
        assert_eq!(found.len(), 1);
        assert!(state.holds(&found[0]));
        node.unread_states.push("focused");
        assert!(!state.holds(&search(&[node.clone()], &query)[0]));
        let named = Query {
            name: node.name.clone(),
            ..query
        };
        assert!(search(&[node], &named).is_empty());
    }

    fn exact_name_is_case_sensitive() {
        let q = Query {
            name: Some("increment".into()),
            ..Query::default()
        };
        assert!(search(&sample(), &q).is_empty());
    }

    fn search_is_depth_first_and_flat() {
        let q = Query {
            role: Some("Button".into()),
            ..Query::default()
        };
        let ids: Vec<_> = search(&sample(), &q).into_iter().map(|n| n.id).collect();
        assert_eq!(ids, ["e3", "e4"], "the native name matches too");
        let q = Query {
            role: Some("window".into()),
            ..Query::default()
        };
        assert!(search(&sample(), &q)[0].children.is_empty());
        let q = Query {
            element: Some("e4".into()),
            ..Query::default()
        };
        assert_eq!(search(&sample(), &q).len(), 1, "a handle names one element");
    }

    /// The outline carries the handle, the name and what is notable, one
    /// line per element, and nothing at its default.
    fn outline_is_one_line_per_element() {
        let mut roots = sample();
        roots[0].window = Some("w2".into());
        roots[0].children[1].actions = vec![ActionName::Invoke, ActionName::Focus];
        roots[0].children[1].focused = true;
        roots[0].children[2].disabled = true;
        roots[0].omitted_children = Some(3);
        let text = outline(&roots);
        assert_eq!(
            text,
            "- window \"Counter\" [ref=e1] [window=w2]\n\
             \x20 - label \"0\" [ref=e2]\n\
             \x20 - button \"Increment\" [ref=e3] [focused] [actions=invoke,focus]\n\
             \x20 - button \"Reset count\" [ref=e4] [disabled]\n\
             \x20 - … 3 more children not read\n"
        );
        assert_eq!(count(&roots), 4);
    }

    fn summary_is_bounded() {
        let text = summarize(&sample(), 2);
        assert_eq!(text.lines().count(), 2);
        assert!(text.starts_with("e1 window \"Counter\""), "{text}");
        assert_eq!(summarize(&[], 5), "(empty)");
    }

    #[test]
    fn find_criteria_matching() {
        crate::test_rows::run_rows(&[
            (
                "only_a_clipped_searched_property_makes_a_node_unmatchable",
                only_a_clipped_searched_property_makes_a_node_unmatchable,
            ),
            ("criteria_combine_with_and", criteria_combine_with_and),
            (
                "name_contains_folds_unicode_case",
                name_contains_folds_unicode_case,
            ),
            (
                "description_contains_finds_an_unnamed_paragraph",
                description_contains_finds_an_unnamed_paragraph,
            ),
            (
                "an_unreadable_node_matches_nothing",
                an_unreadable_node_matches_nothing,
            ),
            ("exact_name_is_case_sensitive", exact_name_is_case_sensitive),
            (
                "handle_only_queries_can_wait_on_independently_read_state",
                handle_only_queries_can_wait_on_independently_read_state,
            ),
        ]);
    }

    #[test]
    fn tree_reading_shape() {
        crate::test_rows::run_rows(&[
            (
                "search_is_depth_first_and_flat",
                search_is_depth_first_and_flat,
            ),
            (
                "outline_is_one_line_per_element",
                outline_is_one_line_per_element,
            ),
            ("summary_is_bounded", summary_is_bounded),
            (
                "the_desktop_node_is_a_protocol_node",
                the_desktop_node_is_a_protocol_node,
            ),
        ]);
    }
}
