//! What a read returns: handles, nodes, the tree around them, the query that
//! scopes a read, and the one-line outline an agent reads in place of JSON
//! (ADR-0080 "Handles", "Vocabulary", "Replies" and "Reads and waits").
//!
//! [`Node`] leaves out a field that holds its default, and one type describes an element whichever
//! backend read it.

use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;

pub(crate) mod element_line;
mod handle;
mod outline;
mod preorder;

pub use element_line::{TextLimit, element_line, line_of_run};
pub use outline::{Outline, outline, outline_within};
pub use preorder::{Place, Places, Preorder, PreorderWriter, Siblings};

use crate::arguments::ActionForm;
use crate::version::{PROTOCOL_VERSION, ProtocolVersion};
use crate::wire::{ActionName, CheckedState, Role};

/// Why a string is not a handle of the kind asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseHandleError {
    text: String,
    /// What a handle of the kind looks like.
    expected: &'static str,
}

impl ParseHandleError {
    /// `text`, where `expected` was looked for.
    pub(crate) fn new(text: &str, expected: &'static str) -> Self {
        Self {
            text: text.to_owned(),
            expected,
        }
    }
}

impl fmt::Display for ParseHandleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not a handle of this kind; expected {}",
            self.text, self.expected
        )
    }
}

impl std::error::Error for ParseHandleError {}

/// How a handle is written on the wire: its `Display` and `FromStr`, as text.
macro_rules! handle_text {
    ($name:ident, $pattern:expr) => {
        #[cfg(feature = "serde")]
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        #[cfg(feature = "serde")]
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }

        #[cfg(feature = "schemars")]
        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({
                    "type": "string",
                    "pattern": $pattern
                })
            }
        }
    };
}

pub(crate) use handle_text;

/// A handle that names a place and which of the things that stood in it is meant.
macro_rules! place_handle {
    ($(#[$meta:meta])* $name:ident, $prefix:literal, regions: $regions:literal, $pattern:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(NonZeroU64);

        impl $name {
            /// The `n`th handle of a backend that counts from 1 and reuses no number, or `None` for
            /// zero.
            #[must_use]
            pub const fn nth(n: u32) -> Option<Self> {
                match handle::nth(n) {
                    Some(packed) => Some(Self(packed)),
                    None => None,
                }
            }

            /// The handle whose [`as_u64`](Self::as_u64) is `packed`, or `None` where no handle has
            /// that number: one whose generation is zero.
            #[must_use]
            pub const fn from_u64(packed: u64) -> Option<Self> {
                match handle::admitted(packed, $regions) {
                    Some(packed) => Some(Self(packed)),
                    None => None,
                }
            }

            /// The handle as one number, `(generation << 32) | slot`: the form of the generational id,
            /// or of the name of a render object (`count << 32 | slot`, ADR-0565 §4),
            /// a FLUI app keeps the thing under.
            #[must_use]
            pub const fn as_u64(self) -> u64 {
                self.0.get()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                handle::write(f, $prefix, self.0)
            }
        }

        impl FromStr for $name {
            type Err = ParseHandleError;

            /// Only the spelling [`Display`](fmt::Display) writes.
            fn from_str(text: &str) -> Result<Self, Self::Err> {
                text.strip_prefix($prefix)
                    .and_then(|place| handle::read(place, $regions))
                    .map(Self)
                    .ok_or_else(|| ParseHandleError::new(text, concat!("one as the app writes it, such as `", $prefix, "12`")))
            }
        }

        handle_text!($name, $pattern);
    };
}

place_handle! {
    /// An element's handle, `e12` on the wire.
    ///
    /// A handle names one element for as long as the backend can see it and is never re-bound to
    /// another: an action on an element that has gone answers `gone`. `12` is the element's place in
    /// the app's tree, counted from 1. The app gives a place that was left to a later element, whose
    /// handle then says which one it is: `e12.3` is the third in its place, and `e12` the first. A
    /// region a render object marks inside itself, such as a link in a text, has places of its own,
    /// `e12r`.
    ElementId, "e", regions: true, "^e[1-9][0-9]*r?(\\.[1-9][0-9]*)?$"
}

place_handle! {
    /// A window's handle, `w3` on the wire, and `w3.2` for the second window in the place of a closed
    /// one.
    WindowId, "w", regions: false, "^w[1-9][0-9]*(\\.[1-9][0-9]*)?$"
}

impl ElementId {
    /// The render object that published the element, by its name in the app's inspected trees: a
    /// FLUI app keeps the two under one id. `None` for a region a render object marks inside
    /// itself, which has no object of its own.
    ///
    /// ```
    /// use flui_protocol::tree::ElementId;
    ///
    /// # fn main() -> Result<(), flui_protocol::tree::ParseHandleError> {
    /// let button: ElementId = "e12.3".parse()?;
    /// assert_eq!(button.render_object().map(|object| object.to_string()), Some("r11.3".to_owned()));
    /// let link: ElementId = "e12r".parse()?;
    /// assert_eq!(link.render_object(), None);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn render_object(self) -> Option<crate::inspect::InspectHandle> {
        handle::object(self.0).map(|(slot, generation)| {
            crate::inspect::InspectHandle::render_object(slot, generation)
        })
    }
}

/// A resolved element across windows, `w3/e12` on the wire (ADR-0238 §4).
///
/// An [`ElementId`] is scoped to its window, so a session that spans windows names both.
/// The app mints both parts; a client only hands back what it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementRef {
    /// The window the element is in.
    pub window: WindowId,
    /// The element, generation-checked by the app.
    pub element: ElementId,
}

impl ElementRef {
    /// `element` in `window`.
    #[must_use]
    pub const fn new(window: WindowId, element: ElementId) -> Self {
        Self { window, element }
    }
}

impl fmt::Display for ElementRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.window, self.element)
    }
}

impl FromStr for ElementRef {
    type Err = ParseHandleError;

    /// Only `w<n>/e<n>`, each part in its handle's one spelling.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (window, element) = text.split_once('/').ok_or_else(|| {
            ParseHandleError::new(text, "a window's handle and an element's, such as `w3/e12`")
        })?;
        Ok(Self {
            window: window.parse()?,
            element: element.parse()?,
        })
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ElementRef {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ElementRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for ElementRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ElementRef".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^w[1-9][0-9]*(\\.[1-9][0-9]*)?/e[1-9][0-9]*r?(\\.[1-9][0-9]*)?$"
        })
    }
}

/// A revision of a window's semantics tree: it grows by one at every publish after which an agent may
/// read another tree, so two readings compare by revision. Only the tree's owner advances it,
/// with [`next`](Self::next); a reader compares what it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct TreeRevision(u64);

impl TreeRevision {
    /// The revision of a tree that has published nothing yet.
    pub const ZERO: Self = Self(0);

    /// The revision after this one.
    ///
    /// # Panics
    ///
    /// When the revision space is spent, which a window cannot reach at any publish rate:
    /// a revision that stopped growing would let two different trees read as one.
    #[must_use]
    #[expect(
        clippy::panic,
        reason = "a window cannot exhaust 2^64 tree revisions, and wrapping would alias distinct trees"
    )]
    pub const fn next(self) -> Self {
        match self.0.checked_add(1) {
            Some(next) => Self(next),
            None => panic!("BUG: a semantics tree's revision space is spent"),
        }
    }

    /// The revision's number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for TreeRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// An axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// One element as a read reports it. A state at its default (enabled, not
/// focused) is left out of the JSON, so a tree costs the reader
/// only what is notable about each node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Node {
    /// The handle later calls pass as `element`.
    pub id: ElementId,
    /// What kind of control it is, in the [`Role`] vocabulary.
    pub role: Role,
    /// What the backend's own API calls it (a UI Automation control type on
    /// the desktop, an AccessKit role in process).
    pub native_role: String,
    /// Accessible name (label).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub name: Option<String>,
    /// Supplementary text (UI Automation's `FullDescription`), including the
    /// text of an element whose role may not be named, such as a paragraph.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub description: Option<String>,
    /// Current value, for elements with a value.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub value: Option<String>,
    /// Developer-assigned id.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub automation_id: Option<String>,
    /// The widget author's stable identifier (ADR-0240): never announced, matched exactly by a
    /// locator's `identifier`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub identifier: Option<String>,
    /// Toolkit class name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub class_name: Option<String>,
    /// Bounds in physical screen pixels, what pointer tools take. Left out
    /// by a backend that knows no window position, which reports
    /// `surface_rect` instead.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub rect: Option<Rect>,
    /// Bounds in physical pixels from the top-left of the window's drawing
    /// surface, what the in-process backend reports: it knows no window
    /// position. A separate field, so a client that takes `rect` for screen
    /// pixels sees no rectangle rather than a misplaced one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub surface_rect: Option<Rect>,
    /// Whether the element refuses interaction; reported only when it does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub disabled: bool,
    /// Whether the element has keyboard focus now.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub focused: bool,
    /// Whether the element can take keyboard focus.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub focusable: bool,
    /// The checked state of a checkable element.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub checked: Option<CheckedState>,
    /// Whether an expandable element is expanded.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub expanded: Option<bool>,
    /// Whether the element is selected, on any element whose semantics carry a selected
    /// state, whatever its role. A backend whose API reads a selection only through a
    /// selection pattern (UI Automation's `SelectionItem`, the macOS accessibility API's
    /// `AXSelected` on an item) leaves it out elsewhere.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub selected: Option<bool>,
    /// A heading's or tree item's outline level, 1 for the topmost: on an
    /// element whose role is [`Role::Heading`] or [`Role::TreeItem`], from a
    /// backend whose API reports the level.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub level: Option<u8>,
    /// The tools that act on this element. A reader drops a name it does not
    /// know: a tool added after it was built is one it cannot call.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "known_actions"
        )
    )]
    pub actions: Vec<ActionName>,
    /// What the application lets be done with this element beside its actions, by the label assistive
    /// technology offers it under: the swipe of a row that archives it is `Archive Alice` here.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub commands: Vec<String>,
    /// The actions and commands of these that take arguments, each with what it takes.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "forms_of_known_actions"
        )
    )]
    pub forms: Vec<ActionForm>,
    /// The window this element is the root of; on roots only.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
    /// Children left out because `max_depth` or the read's budget was
    /// reached.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub omitted_children: Option<usize>,
    /// The read stopped before it had seen all of this element's children:
    /// there may be more than the tree and `omitted_children` show.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub children_unread: bool,
    /// The element is gone: an action removed it, and the other fields are
    /// its state from just before.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub gone: bool,
}

impl Node {
    /// A node with every optional field at its default.
    #[must_use]
    pub fn new(id: ElementId, role: Role, native_role: impl Into<String>) -> Self {
        Self {
            id,
            role,
            native_role: native_role.into(),
            name: None,
            description: None,
            value: None,
            automation_id: None,
            identifier: None,
            class_name: None,
            rect: None,
            surface_rect: None,
            disabled: false,
            focused: false,
            focusable: false,
            checked: None,
            expanded: None,
            selected: None,
            level: None,
            actions: Vec::new(),
            commands: Vec::new(),
            forms: Vec::new(),
            window: None,
            omitted_children: None,
            children_unread: false,
            gone: false,
        }
    }
}

/// The result of a read: one tree per window read, and what the read left
/// out.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Tree {
    /// The schema version the reply was written in; `None` for a reply that
    /// does not say, such as one written before the field existed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub protocol: Option<ProtocolVersion>,
    /// The revision the window last published as this read was made; `None` from a backend that
    /// keeps no revisions, or a read across windows.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub revision: Option<TreeRevision>,
    /// The elements reported, one tree per window read.
    pub nodes: Preorder<Node>,
    /// Whether the read left anything out: its depth or its node budget ran out, for which read
    /// a subtree with `root`, or more nodes; or an element went away while the read walked it,
    /// for which read again. An element gone leaves its parent's children marked unread
    /// (`Node::children_unread`), whether it took the rest of the list with it or was one
    /// element of a list read on to its end, which a read leaves out of the list.
    pub truncated: bool,
    /// What the read found wrong with the published tree, in the order it
    /// walked it. Reported, never repaired: the nodes read as published.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub diagnostics: Vec<TreeDiagnostic>,
}

/// A defect in a published tree that a read reports beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TreeDiagnostic {
    /// Siblings share an identifier, which must be unique among siblings
    /// (ADR-0240 §4): an OS automation client matching it finds only one.
    DuplicateIdentifier {
        /// The identifier they share.
        identifier: String,
        /// Their parent.
        parent: ElementId,
        /// The siblings carrying it, in tree order.
        elements: Vec<ElementId>,
    },
    /// An identifier is on a node the agent and the AccessKit adapters lift
    /// into its parent (one with no role, label or text, or with the
    /// `Generic` or `Presentation` role), so no agent or OS automation
    /// locator selects it (ADR-0240 §3). Its author gives the node a role,
    /// or the identifier to the node that publishes. A read lists one per
    /// identifier and node it is lifted into, at most 4 nodes per identifier
    /// and 256 in all.
    UnpublishedIdentifier {
        /// The identifier nothing can select.
        identifier: String,
        /// The node the read shows in its place: the one it is lifted into.
        parent: ElementId,
    },
    /// A diagnostic a newer schema added.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

/// The action names of a node, less those this build does not know.
#[cfg(feature = "serde")]
fn known_actions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<ActionName>, D::Error> {
    use serde::Deserialize as _;
    let names = <Vec<std::borrow::Cow<'de, str>>>::deserialize(d)?;
    Ok(names
        .iter()
        .filter_map(|name| ActionName::ALL.iter().copied().find(|a| a.name() == name))
        .collect())
}

/// The forms of a node, less those of an action this build does not know, which it cannot call.
#[cfg(feature = "serde")]
fn forms_of_known_actions<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<ActionForm>, D::Error> {
    use serde::Deserialize as _;

    #[derive(serde::Deserialize)]
    struct Form<'a> {
        #[serde(borrow)]
        action: std::borrow::Cow<'a, str>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        arguments: Vec<crate::arguments::ArgumentForm>,
    }

    let forms = <Vec<Form<'de>>>::deserialize(d)?;
    let known = forms.into_iter().filter_map(|form| {
        let action = ActionName::ALL
            .iter()
            .find(|known| known.name() == form.action)?;
        let mut known = ActionForm::new(*action, form.arguments);
        known.command = form.command;
        Some(known)
    });
    Ok(known.collect())
}

impl Tree {
    /// A tree of `nodes` in this crate's [`PROTOCOL_VERSION`].
    #[must_use]
    pub fn new(nodes: Preorder<Node>, truncated: bool) -> Self {
        Self {
            protocol: Some(PROTOCOL_VERSION),
            revision: None,
            nodes,
            truncated,
            diagnostics: Vec::new(),
        }
    }

    /// The tree, reporting what the read found wrong with it.
    #[must_use]
    pub fn diagnostics(mut self, diagnostics: Vec<TreeDiagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    /// The tree, saying which revision it read.
    #[must_use]
    pub fn revision(mut self, revision: TreeRevision) -> Self {
        self.revision = Some(revision);
        self
    }
}

/// `window.snapshot`: a window's semantics tree, or a subtree of it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadParams {
    /// The window to read.
    pub window: WindowId,
    /// What part of it, and how much.
    #[cfg_attr(feature = "serde", serde(default))]
    pub query: ReadQuery,
}

impl ReadParams {
    /// The whole of `window`.
    #[must_use]
    pub fn new(window: WindowId) -> Self {
        Self {
            window,
            query: ReadQuery::new(),
        }
    }

    /// `window`, scoped by `query`.
    #[must_use]
    pub fn query(mut self, query: ReadQuery) -> Self {
        self.query = query;
        self
    }
}

/// How much of a tree a read returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadQuery {
    /// Read under this element instead of from the window.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub root: Option<ElementId>,
    /// Levels below the root to read; the root alone is depth 0.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_depth: Option<usize>,
    /// Elements to report at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_nodes: Option<usize>,
}

impl ReadQuery {
    /// The whole tree, unbounded.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read under `root`.
    #[must_use]
    pub fn root(mut self, root: ElementId) -> Self {
        self.root = Some(root);
        self
    }

    /// Read at most `depth` levels below the root.
    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = Some(depth);
        self
    }

    /// Report at most `nodes` elements.
    #[must_use]
    pub fn max_nodes(mut self, nodes: usize) -> Self {
        self.max_nodes = Some(nodes);
        self
    }
}

/// The namespace of the identifiers the framework itself publishes (ADR-0240): no widget
/// identifier begins with it.
pub const FRAMEWORK_IDENTIFIER_PREFIX: &str = "flui:";

/// The most characters of a name, value, description or identifier the normalized outline keeps,
/// and so the most a reader of an OS accessibility tree needs to read of one.
pub const OUTLINE_TEXT_LIMIT: usize = 1024;

/// The roles whose selection the normalized outline keeps: the wire roles of the nodes UI
/// Automation offers as `SelectionItem` (`accesskit_windows` 0.35). A selection on another role
/// is one UI Automation cannot read. A FLUI node of one of these roles carries a selection only
/// where it is offered the pattern: publication drops `aria-selected` from a role ARIA 1.2 does
/// not give it to (a list item, a term, a radio button), so what folds to these roles without
/// the pattern reports none.
const SELECTION_ROLES: [Role; 5] = [
    Role::RadioButton,
    Role::Tab,
    Role::ListItem,
    Role::TreeItem,
    Role::GridCell,
];

/// The normalized outline of ADR-0095 §4: what is left of `tree` when what only one backend
/// reports is taken out, so the in-process tree and an OS accessibility tree of the same app
/// state project to the same text.
///
/// - Each root is its window, whose frame and title are the OS's: the outline starts at the
///   roots' children, and a title bar (with its buttons and system menu) is left out with
///   everything under it.
/// - A node whose identifier is in the framework's own namespace, [`FRAMEWORK_IDENTIFIER_PREFIX`]
///   (the announcer's live regions, which a read reports as announcements rather than nodes),
///   is left out with everything under it.
/// - Roles are the wire's, which is already the fold to what UI Automation can express.
/// - A node's identifier is its identifier, or the OS's automation id where it has none: an
///   adapter publishes the identifier as the automation id (ADR-0240 §3).
/// - Handles, native names (`native_role`, `class_name`), rectangles, focus, actions and a
///   heading's level are left out: they differ by backend or by the moment of the read.
/// - A selection is kept on the roles whose selection UI Automation reads, those it
///   offers as `SelectionItem` (radio button, tab, list item, tree item, grid cell): a selected
///   node of another role, which the in-process backend reports, is written without it.
/// - One node per line, indented by depth as an [`outline()`]: `- role "name" [identifier="…"] [value="…"]
///   [description="…"] [true|false|mixed] [expanded|collapsed] [selected] [disabled]`, each text
///   cut to its first [`OUTLINE_TEXT_LIMIT`] characters, where a reader of an OS tree cuts it.
///
/// ```
/// use flui_protocol::tree::{ElementId, Node, Preorder, normalized_outline};
/// use flui_protocol::wire::Role;
///
/// let id = |n| ElementId::nth(n).expect("the handle is nonzero");
/// let window = Node::new(id(1), Role::Window, "Window");
/// let mut button = Node::new(id(7), Role::Button, "Button");
/// button.name = Some("Increment".to_owned());
/// button.automation_id = Some("increment".to_owned());
/// let tree = Preorder::under(window, [Preorder::leaf(button)]);
/// assert_eq!(
///     normalized_outline(&tree),
///     "- button \"Increment\" [identifier=\"increment\"]\n",
/// );
/// ```
#[must_use]
pub fn normalized_outline(tree: &Preorder<Node>) -> String {
    use std::fmt::Write as _;
    fn cut(text: &str) -> &str {
        if text.len() <= OUTLINE_TEXT_LIMIT {
            return text;
        }
        text.char_indices()
            .nth(OUTLINE_TEXT_LIMIT)
            .map_or(text, |(end, _)| &text[..end])
    }
    let mut out = String::new();
    // The depth of the last node left out: what is deeper than it, until one that is not, is below it.
    let mut left_out: Option<usize> = None;
    for node in tree {
        if node.depth() == 0 || left_out.is_some_and(|depth| node.depth() > depth) {
            continue;
        }
        let identifier = node.identifier.as_ref().or(node.automation_id.as_ref());
        let framework = identifier.is_some_and(|id| id.starts_with(FRAMEWORK_IDENTIFIER_PREFIX));
        left_out = (node.role == Role::TitleBar || framework).then_some(node.depth());
        if left_out.is_some() {
            continue;
        }
        let _ = write!(
            out,
            "{}- {}",
            outline::Indent(node.depth() - 1),
            node.role.name()
        );
        if let Some(name) = &node.name {
            let _ = write!(out, " {:?}", cut(name));
        }
        if let Some(identifier) = identifier {
            let _ = write!(out, " [identifier={:?}]", cut(identifier));
        }
        if let Some(value) = &node.value {
            let _ = write!(out, " [value={:?}]", cut(value));
        }
        if let Some(description) = &node.description {
            let _ = write!(out, " [description={:?}]", cut(description));
        }
        if let Some(checked) = node.checked {
            let _ = write!(out, " [{checked}]");
        }
        if let Some(expanded) = node.expanded {
            out.push_str(if expanded {
                " [expanded]"
            } else {
                " [collapsed]"
            });
        }
        if node.selected == Some(true) && SELECTION_ROLES.contains(&node.role) {
            out.push_str(" [selected]");
        }
        if node.disabled {
            out.push_str(" [disabled]");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: u32) -> ElementId {
        ElementId::nth(n).expect("test handles are non-zero")
    }

    #[cfg(feature = "serde")]
    #[test]
    fn element_ids_serialize_as_e_handles_and_refuse_other_spellings() {
        assert_eq!(
            serde_json::to_value(e(7)).ok(),
            Some(serde_json::json!("e7"))
        );
        assert_eq!(
            serde_json::from_value::<ElementId>(serde_json::json!("e7")).ok(),
            Some(e(7))
        );
        for refused in [
            serde_json::json!(7),
            serde_json::json!("7"),
            serde_json::json!("w7"),
            serde_json::json!("e0"),
            serde_json::json!("e07"),
        ] {
            assert!(
                serde_json::from_value::<ElementId>(refused.clone()).is_err(),
                "{refused} must not deserialize as an element handle"
            );
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_node_at_its_defaults_serializes_only_role_id_and_native_role() {
        let node = Node::new(e(1), Role::Button, "Button");
        assert_eq!(
            serde_json::to_value(&node).ok(),
            Some(serde_json::json!({"id": "e1", "role": "button", "native_role": "Button"}))
        );
        let back: Node = serde_json::from_value(serde_json::json!(
            {"id": "e1", "role": "button", "native_role": "Button"}
        ))
        .expect("the defaults are optional on the way in");
        assert_eq!(back, node);
    }

    /// A reported heading level, a selection on a node of any role and the context-menu action
    /// are each written under their own name and read back; a node without one writes nothing of
    /// it.
    #[cfg(feature = "serde")]
    #[test]
    fn a_reported_level_selection_or_context_menu_is_written_and_read_back() {
        type Row = (&'static str, fn(&mut Node), serde_json::Value);
        let rows: [Row; 4] = [
            (
                "a heading's level",
                |node| node.level = Some(2),
                serde_json::json!({"level": 2}),
            ),
            (
                "a selection on a node of no selection role",
                |node| node.selected = Some(false),
                serde_json::json!({"selected": false}),
            ),
            (
                "the context-menu action",
                |node| node.actions = vec![ActionName::ShowContextMenu],
                serde_json::json!({"actions": ["show_context_menu"]}),
            ),
            (
                "the commands of its own",
                |node| node.commands = vec!["Archive \"Alice\"".to_owned()],
                serde_json::json!({"commands": ["Archive \"Alice\""]}),
            ),
        ];
        for (name, set, written) in rows {
            let mut node = Node::new(e(1), Role::Label, "Label");
            set(&mut node);
            let mut expected =
                serde_json::json!({"id": "e1", "role": "label", "native_role": "Label"});
            for (key, value) in written.as_object().expect("a row writes an object") {
                expected[key] = value.clone();
            }
            let json = serde_json::to_value(&node).expect("a node serializes");
            assert_eq!(json, expected, "{name}");
            assert_eq!(
                serde_json::from_value::<Node>(json).ok(),
                Some(node),
                "{name} reads back"
            );
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_tree_says_its_version_and_a_reply_without_one_reads_as_unversioned() {
        let window = Node::new(e(1), Role::Window, "Window");
        let tree = Tree::new(Preorder::leaf(window), false);
        assert_eq!(
            serde_json::to_value(&tree).ok(),
            Some(serde_json::json!({
                "protocol": crate::version::PROTOCOL_VERSION.to_string(),
                "nodes": [{"depth": 0, "id": "e1", "role": "window", "native_role": "Window"}],
                "truncated": false
            }))
        );
        // A reply written before the field existed still reads, and is not
        // labelled with this reader's version.
        let older: Tree =
            serde_json::from_value(serde_json::json!({"nodes": [], "truncated": false}))
                .expect("the version is optional on the way in");
        assert_eq!(older.protocol, None);
        assert_eq!(older.diagnostics, Vec::new());
    }

    /// A diagnostic is tagged by its kind, and one a newer schema added reads
    /// as unknown rather than failing the whole read.
    #[cfg(feature = "serde")]
    #[test]
    fn diagnostics_are_tagged_and_an_unknown_kind_still_reads() {
        let tree = Tree::new(Preorder::new(), false).diagnostics(vec![
            TreeDiagnostic::DuplicateIdentifier {
                identifier: "delete".into(),
                parent: e(1),
                elements: vec![e(2), e(3)],
            },
        ]);
        let wire = serde_json::to_value(&tree).expect("a tree serializes");
        assert_eq!(
            wire["diagnostics"],
            serde_json::json!([{
                "kind": "duplicate_identifier",
                "identifier": "delete",
                "parent": "e1",
                "elements": ["e2", "e3"]
            }])
        );
        assert_eq!(serde_json::from_value::<Tree>(wire).ok(), Some(tree));
        let newer: Vec<TreeDiagnostic> =
            serde_json::from_value(serde_json::json!([{"kind": "from_the_future", "x": 1}]))
                .expect("an unknown kind reads");
        assert_eq!(newer, vec![TreeDiagnostic::Unknown]);
    }

    /// Surface-relative bounds travel under their own name, so a client that
    /// reads `rect` as screen pixels finds none rather than a misplaced one.
    #[cfg(feature = "serde")]
    #[test]
    fn surface_bounds_are_not_spelled_rect() {
        let mut node = Node::new(e(1), Role::Button, "Button");
        node.surface_rect = Some(Rect {
            x: 4,
            y: 8,
            width: 10,
            height: 20,
        });
        let json = serde_json::to_value(&node).expect("a node serializes");
        assert_eq!(json.get("rect"), None);
        assert_eq!(
            json.get("surface_rect"),
            Some(&serde_json::json!({"x": 4, "y": 8, "width": 10, "height": 20}))
        );
    }

    /// A reply from a newer schema still reads: a role this build does not
    /// know is `unknown` (its native role still says what it is), and an
    /// action name it does not know is dropped, since it cannot call it.
    #[cfg(feature = "serde")]
    #[test]
    fn a_newer_role_or_action_name_does_not_fail_the_read() {
        let node: Node = serde_json::from_value(serde_json::json!({
            "id": "e1",
            "role": "carousel",
            "native_role": "Carousel",
            "actions": ["invoke", "swipe", "focus"]
        }))
        .expect("a node with names from a newer schema reads");
        assert_eq!(node.role, Role::Unknown);
        assert_eq!(node.actions, [ActionName::Invoke, ActionName::Focus]);
    }

    #[test]
    fn outline_is_one_line_per_element() {
        let mut button = Node::new(e(3), Role::Button, "Button");
        button.name = Some("Increment".into());
        button.actions = vec![ActionName::Invoke, ActionName::Focus];
        let mut custom = Node::new(e(4), Role::Unknown, "Custom");
        custom.disabled = true;
        custom.omitted_children = Some(2);
        let mut root = Node::new(e(1), Role::Window, "Window");
        root.name = Some("Counter".into());
        root.window = Some(WindowId::nth(3).expect("non-zero"));
        let tree = Preorder::under(root, [button, custom].map(Preorder::leaf));

        assert_eq!(
            outline(&tree),
            "- window \"Counter\" [ref=e1] [window=w3]\n\
             \x20 - button \"Increment\" [ref=e3] [actions=invoke,focus]\n\
             \x20 - unknown [ref=e4] [native=\"Custom\"] [disabled]\n\
             \x20   - … 2 more children not read\n"
        );
    }

    /// The agent's outline names a heading's level, the context-menu action and the commands; the normalized
    /// outline drops them and keeps a selection only on a role UI Automation reads one of.
    #[test]
    fn a_level_is_outlined_and_a_selection_off_a_selection_role_is_not_normalized() {
        let mut heading = Node::new(e(2), Role::Heading, "Heading");
        heading.name = Some("Settings".into());
        heading.level = Some(1);
        let mut item = Node::new(e(3), Role::Label, "Label");
        item.name = Some("Home".into());
        item.selected = Some(true);
        item.actions = vec![ActionName::Invoke, ActionName::ShowContextMenu];
        let mut tab = Node::new(e(4), Role::Tab, "Tab");
        tab.name = Some("Away".into());
        tab.selected = Some(true);
        tab.commands = vec!["Close Away".into(), "Mute".into()];
        let root = Node::new(e(1), Role::Window, "Window");
        let tree = Preorder::under(root, [heading, item, tab].map(Preorder::leaf));

        assert_eq!(
            outline(&tree),
            "- window [ref=e1]\n\
             \x20 - heading \"Settings\" [ref=e2] [level=1]\n\
             \x20 - label \"Home\" [ref=e3] [selected] [actions=invoke,show_context_menu]\n\
             \x20 - tab \"Away\" [ref=e4] [selected] [commands=\"Close Away\",\"Mute\"]\n"
        );
        assert_eq!(
            normalized_outline(&tree),
            "- heading \"Settings\"\n\
             - label \"Home\"\n\
             - tab \"Away\" [selected]\n"
        );
    }
}
