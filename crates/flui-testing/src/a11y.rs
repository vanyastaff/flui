//! Query the raw accessibility snapshot supplied to a platform adapter.
//!
//! A test asserts against the same [`accesskit::TreeUpdate`] a platform adapter
//! would hand to the OS, produced by the same translation
//! (`flui_semantics::tree_to_update`). There is deliberately no second,
//! test-only role vocabulary. Queries inspect root-reachable payload nodes,
//! including hidden and transparent containers; an OS adapter can filter those
//! nodes before exposing them to assistive technology. For the filtered agent
//! projection, use the development agent's read protocol.
//!
//! Reach it through [`TestPlatform::accessibility_tree`](crate::scenario::TestPlatform::accessibility_tree)
//! or [`HeadlessHost::published_a11y_tree`](crate::host::HeadlessHost::published_a11y_tree)
//! — the semantics phase is a no-op until something asks for it, exactly as in
//! production.

use rustc_hash::{FxBuildHasher, FxHashMap};
use std::fmt::{self, Write as _};

use accesskit::{Node, TreeUpdate};
use flui_foundation::PresentationId;
use flui_rendering::PipelineCell;
use flui_runtime::ui_runtime::UiRuntime;
use flui_semantics::{ActionDecodeError, ActionOutcome, SemanticsActionError};

// AccessKit's vocabulary is this module's vocabulary, so a consumer writes
// `use flui_testing::a11y::Role` and never has to add accesskit itself at a
// version that must match ours. Named items only — a glob would enrol every
// future accesskit item into this crate's contract without anyone deciding to.
// `ActionRequest` and its payload type are here because they are the
// *parameter* of `invoke_semantics_action`: a caller cannot construct a
// request, or a replacement for its target tree, without naming them. The two
// geometry payloads are aliased because `Rect` and `Point` are otherwise
// indistinguishable from this crate's own vocabulary at a call site, and a
// caller constructing a scroll-offset request needs `Point` to name the offset
// the platform sends.
pub use accesskit::{
    Action, ActionData, ActionRequest, Live, NodeId, Point as A11yPoint, Rect as A11yRect, Role,
    ScrollUnit, SortDirection as A11ySortDirection, Toggled, TreeId,
};

// ============================================================================
// A11yTree
// ============================================================================

/// A snapshot of the accessibility tree, queryable by role and label.
///
/// # Traversal order
///
/// Queries return matches in **pre-order from the root**, preserving structural
/// reading order before any adapter filtering. This is not the order the nodes
/// arrive in: the semantics tree
/// stores nodes in a slab, so emission order follows slab indices and shifts as
/// freed slots are reused. Sorting by that would make `find_all(...)[0]`
/// silently pick a different node after an unrelated rebuild.
///
/// # Reachability
///
/// Only nodes reachable from the root are queryable. A node that was built
/// but never linked into the tree is invisible
/// to assistive technology, and a finder that returned it would report a control
/// as present that no user can reach. [`unreachable_count`](Self::unreachable_count)
/// exposes how many such nodes exist, so "built but detached" stays diagnosable
/// instead of merely absent. Reachability does not imply OS visibility:
/// hidden nodes and transparent containers remain queryable in this raw
/// snapshot, and adapters apply their own filtering.
///
/// # Announcements
///
/// The two nodes a presentation speaks announcements through are not
/// authored content: queries and [`len`](Self::len) leave them out, and
/// [`announcement`](Self::announcement) reads what they say.
#[derive(Debug, Clone)]
pub struct A11yTree {
    update: TreeUpdate,
    /// Indices into `update.nodes`, pre-order from the root.
    order: Vec<usize>,
    /// Single index over `update.nodes` mapping each `NodeId` to its slot,
    /// parent slot, and queryability.
    by_id: FxHashMap<NodeId, IndexedNode>,
    /// The presentation's announcer nodes, which carry announcements rather
    /// than authored content and so are not queryable nodes.
    announcers: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct IndexedNode {
    pos: usize,
    parent_pos: Option<usize>,
    visited: bool,
    queryable: bool,
}

impl A11yTree {
    /// Builds the queryable snapshot from a raw update.
    #[must_use]
    pub fn new(update: TreeUpdate) -> Self {
        let mut by_id: FxHashMap<NodeId, IndexedNode> =
            FxHashMap::with_capacity_and_hasher(update.nodes.len(), FxBuildHasher);
        for (i, (id, _)) in update.nodes.iter().enumerate() {
            by_id.insert(
                *id,
                IndexedNode {
                    pos: i,
                    parent_pos: None,
                    visited: false,
                    queryable: false,
                },
            );
        }

        let mut order = Vec::with_capacity(update.nodes.len());
        let mut announcers = Vec::new();

        if let Some(tree) = update.tree.as_ref() {
            let mut stack = vec![tree.root];
            while let Some(id) = stack.pop() {
                let Some(entry) = by_id.get_mut(&id) else {
                    continue;
                };
                // `visited` doubles as the cycle guard: a malformed update
                // whose children loop back to an ancestor terminates here
                // rather than spinning a test run forever.
                if entry.visited {
                    continue;
                }
                entry.visited = true;
                let i = entry.pos;
                let node = &update.nodes[i].1;
                if is_announcer(node) {
                    announcers.push(i);
                    continue;
                }
                entry.queryable = true;
                order.push(i);
                // Reversed, so popping yields children left-to-right.
                for &child in node.children().iter().rev() {
                    if child != tree.root
                        && let Some(child_entry) = by_id.get_mut(&child)
                        && child_entry.parent_pos.is_none()
                    {
                        child_entry.parent_pos = Some(i);
                    }
                    stack.push(child);
                }
            }
        }

        Self {
            update,
            order,
            by_id,
            announcers,
        }
    }

    /// The number of queryable (root-reachable) nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether no node is reachable from the root.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Nodes present in the update but not reachable from the root.
    ///
    /// Non-zero means the semantics build produced a node that no assistive
    /// technology will ever announce — see [the type docs](Self#reachability).
    #[must_use]
    pub fn unreachable_count(&self) -> usize {
        self.update.nodes.len() - self.order.len() - self.announcers.len()
    }

    /// What the announcer node of `urgency` says: the last announcement this
    /// snapshot carries, without the mark a repeat appends. `None` when the
    /// presentation keeps no announcer or has announced nothing.
    #[must_use]
    pub fn announcement(&self, urgency: flui_semantics::Urgency) -> Option<&str> {
        self.announcers
            .iter()
            .map(|&i| &self.update.nodes[i].1)
            .find(|node| node.author_id() == Some(urgency.announcer_identifier()))
            .and_then(Node::value)
            .map(|value| value.trim_end_matches('\u{200B}'))
            .filter(|value| !value.is_empty())
    }

    /// Every queryable node, in pre-order.
    pub fn nodes(&self) -> impl Iterator<Item = A11yNode<'_>> + '_ {
        self.order.iter().map(|&i| {
            let (id, node) = &self.update.nodes[i];
            A11yNode {
                id: *id,
                node,
                tree: self,
            }
        })
    }

    /// The focused node, if the update's focus target is reachable.
    #[must_use]
    pub fn focus(&self) -> Option<A11yNode<'_>> {
        let entry = self.by_id.get(&self.update.focus).filter(|e| e.queryable)?;
        let (id, node) = &self.update.nodes[entry.pos];
        Some(A11yNode {
            id: *id,
            node,
            tree: self,
        })
    }

    /// Every node with `role`, in pre-order.
    #[must_use]
    pub fn find_all(&self, role: Role) -> Vec<A11yNode<'_>> {
        self.nodes().filter(|n| n.role() == role).collect()
    }

    /// The single node with `role`.
    ///
    /// # Errors
    ///
    /// [`A11yQueryError::NotFound`] if nothing matches, or
    /// [`A11yQueryError::Ambiguous`] if more than one node does. Ambiguity is an
    /// error rather than "take the first" because a test that says *the* button
    /// is asserting there is one; silently picking one would keep passing after
    /// a second button appears.
    pub fn find(&self, role: Role) -> Result<A11yNode<'_>, A11yQueryError> {
        self.exactly_one(
            || A11yQuery::Role(role),
            self.nodes().filter(|node| node.role() == role),
        )
    }

    /// Every node whose label equals `label`, in pre-order.
    #[must_use]
    pub fn find_all_by_label(&self, label: &str) -> Vec<A11yNode<'_>> {
        self.nodes().filter(|n| n.label() == Some(label)).collect()
    }

    /// The single node whose label equals `label`.
    ///
    /// # Errors
    ///
    /// As [`find`](Self::find).
    pub fn find_by_label(&self, label: &str) -> Result<A11yNode<'_>, A11yQueryError> {
        self.exactly_one(
            || A11yQuery::Label(label.to_string()),
            self.nodes().filter(|node| node.label() == Some(label)),
        )
    }

    /// The single node with `role` whose label equals `label`: how a script
    /// finds the control it drives, as assistive technology would.
    ///
    /// # Errors
    ///
    /// As [`find`](Self::find).
    pub fn find_by_role_and_label(
        &self,
        role: Role,
        label: &str,
    ) -> Result<A11yNode<'_>, A11yQueryError> {
        self.exactly_one(
            || A11yQuery::RoleAndLabel(role, label.to_owned()),
            self.nodes()
                .filter(|node| node.role() == role && node.label() == Some(label)),
        )
    }

    /// Where an AccessKit adapter places `node`: its bounds under its own
    /// transform and every ancestor's, in physical pixels relative to the
    /// window's client area. `None` for a node without bounds.
    ///
    /// A screen reader draws its focus ring there and decides by it what a touch
    /// lands on. The bounds of the node alone are in a space of its own, which a
    /// scroll or a move of what holds it leaves as it was.
    #[must_use]
    pub fn window_bounds(&self, node: &A11yNode<'_>) -> Option<A11yRect> {
        let mut rect = node.raw().bounds()?;
        if let Some(transform) = node.raw().transform() {
            rect = transform.transform_rect_bbox(rect);
        }
        let mut parent_pos = self.by_id.get(&node.id()).and_then(|e| e.parent_pos);
        for _ in 0..self.update.nodes.len() {
            let Some(pos) = parent_pos else { break };
            let (parent_id, parent_node) = &self.update.nodes[pos];
            if let Some(transform) = parent_node.transform() {
                rect = transform.transform_rect_bbox(rect);
            }
            parent_pos = self.by_id.get(parent_id).and_then(|e| e.parent_pos);
        }
        Some(rect)
    }

    fn exactly_one<'a>(
        &'a self,
        query: impl FnOnce() -> A11yQuery,
        mut matches: impl Iterator<Item = A11yNode<'a>>,
    ) -> Result<A11yNode<'a>, A11yQueryError> {
        let Some(first) = matches.next() else {
            return Err(A11yQueryError::NotFound {
                query: query(),
                tree: self.describe(),
            });
        };
        let Some(second) = matches.next() else {
            return Ok(first);
        };
        Err(A11yQueryError::Ambiguous {
            query: query(),
            matches: [first, second]
                .into_iter()
                .chain(matches)
                .map(|node| node.describe())
                .collect(),
        })
    }

    /// A one-line-per-node rendering of the tree, for failure messages.
    ///
    /// Carried inside [`A11yQueryError::NotFound`] so a failed `find` shows what
    /// the tree *did* contain. A finder that reports only "not found" makes the
    /// reader re-run the test with ad-hoc printing to learn anything.
    #[must_use]
    pub fn describe(&self) -> String {
        if self.order.is_empty() {
            return "<no reachable semantics nodes>".to_string();
        }
        self.nodes()
            .map(|n| format!("  {}", n.describe()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The underlying update, for assertions this API does not cover.
    #[must_use]
    pub fn raw(&self) -> &TreeUpdate {
        &self.update
    }
}

// ============================================================================
// A11yNode
// ============================================================================

/// One node in an [`A11yTree`].
#[derive(Debug, Clone, Copy)]
pub struct A11yNode<'a> {
    id: NodeId,
    node: &'a Node,
    tree: &'a A11yTree,
}

impl<'a> A11yNode<'a> {
    /// The AccessKit node id.
    #[must_use]
    pub fn id(&self) -> NodeId {
        self.id
    }

    /// The resolved role.
    #[must_use]
    pub fn role(&self) -> Role {
        self.node.role()
    }

    /// The accessible label.
    #[must_use]
    pub fn label(&self) -> Option<&'a str> {
        self.node.label()
    }

    /// The node's value, for controls that carry one.
    #[must_use]
    pub fn value(&self) -> Option<&'a str> {
        self.node.value()
    }

    /// Whether the node is announced as disabled.
    #[must_use]
    pub fn is_disabled(&self) -> bool {
        self.node.is_disabled()
    }

    /// Checkbox/switch/radio state, `None` when the node has no toggle concept.
    #[must_use]
    pub fn toggled(&self) -> Option<Toggled> {
        self.node.toggled()
    }

    /// Whether the node advertises `action`.
    #[must_use]
    pub fn supports_action(&self, action: Action) -> bool {
        self.node.supports_action(action)
    }

    /// The node's zero-based position within its set, if it has one.
    ///
    /// This is what a screen reader reads out as the "12" in "item 12 of 100"
    /// — paired with the set's [`size_of_set`](Self::size_of_set). It is
    /// zero-based, as AccessKit's `position_in_set` is: the platform adapters
    /// add one when they hand it to a screen reader, so the "12" is position
    /// 11 here.
    #[must_use]
    pub fn position_in_set(&self) -> Option<usize> {
        self.node.position_in_set()
    }

    /// The total number of items in the set this node *contains*, if it
    /// declares one — a container's "100".
    ///
    /// A member of the set reads it from its container instead:
    /// [`size_of_containing_set`](Self::size_of_containing_set).
    #[must_use]
    pub fn size_of_set(&self) -> Option<usize> {
        self.node.size_of_set()
    }

    /// The total number of items in the set this node is a member of — the
    /// "100" in "item 12 of 100" — read as an assistive technology reads it:
    /// from the nearest ancestor that declares a size, skipping the generic
    /// containers and text runs it does not keep.
    #[must_use]
    pub fn size_of_containing_set(&self) -> Option<usize> {
        let mut parent_pos = self.tree.by_id.get(&self.id).and_then(|e| e.parent_pos);
        for _ in 0..self.tree.update.nodes.len() {
            let pos = parent_pos?;
            let (parent_id, node) = &self.tree.update.nodes[pos];
            if !matches!(node.role(), Role::GenericContainer | Role::TextRun)
                && let Some(size) = node.size_of_set()
            {
                return Some(size);
            }
            parent_pos = self.tree.by_id.get(parent_id).and_then(|e| e.parent_pos);
        }
        None
    }

    /// How the node's changes are announced, when it is a live region.
    #[must_use]
    pub fn live(&self) -> Option<Live> {
        self.node.live()
    }

    /// A heading's one-based outline level, the "2" in "heading level 2".
    ///
    /// One-based as `aria-level` is; AccessKit stores it zero-based.
    #[must_use]
    pub fn heading_level(&self) -> Option<usize> {
        (self.role() == Role::Heading)
            .then(|| self.node.level())
            .flatten()
            .map(|level| level + 1)
    }

    /// The one-based depth of a tree item, list item or row, the "2" in
    /// "level 2": the same property as a heading's, which AccessKit stores
    /// zero-based.
    #[must_use]
    pub fn outline_level(&self) -> Option<usize> {
        self.node.level().map(|level| level + 1)
    }

    /// The number of rows of the table, grid or tree grid this node is.
    #[must_use]
    pub fn row_count(&self) -> Option<usize> {
        self.node.row_count()
    }

    /// The number of columns of the table, grid or tree grid this node is.
    #[must_use]
    pub fn column_count(&self) -> Option<usize> {
        self.node.column_count()
    }

    /// The zero-based row of this cell, row or header, as AccessKit holds it.
    #[must_use]
    pub fn row_index(&self) -> Option<usize> {
        self.node.row_index()
    }

    /// The zero-based column of this cell or header, as AccessKit holds it.
    #[must_use]
    pub fn column_index(&self) -> Option<usize> {
        self.node.column_index()
    }

    /// How many rows this cell covers, when it covers more than one.
    #[must_use]
    pub fn row_span(&self) -> Option<usize> {
        self.node.row_span()
    }

    /// How many columns this cell covers, when it covers more than one.
    #[must_use]
    pub fn column_span(&self) -> Option<usize> {
        self.node.column_span()
    }

    /// The order the column or row this header heads is sorted in.
    #[must_use]
    pub fn sort_direction(&self) -> Option<A11ySortDirection> {
        self.node.sort_direction()
    }

    /// Whether this container allows more than one selected member.
    #[must_use]
    pub fn is_multiselectable(&self) -> bool {
        self.node.is_multiselectable()
    }

    /// The node's children, in tree order.
    #[must_use]
    pub fn child_ids(&self) -> &'a [NodeId] {
        self.node.children()
    }

    /// The underlying node, for assertions this API does not cover.
    #[must_use]
    pub fn raw(&self) -> &'a Node {
        self.node
    }

    /// A compact one-line rendering, used in query-failure messages.
    #[must_use]
    pub fn describe(&self) -> String {
        // Writing to a String is infallible, so the `fmt::Result`s are dropped.
        let mut out = format!("{:?}", self.role());
        if let Some(level) = self.heading_level() {
            let _ = write!(out, " level={level}");
        }
        if let Some(label) = self.label() {
            let _ = write!(out, " label={label:?}");
        }
        if let Some(value) = self.value() {
            let _ = write!(out, " value={value:?}");
        }
        if let Some(toggled) = self.toggled() {
            let _ = write!(out, " toggled={toggled:?}");
        }
        if self.is_disabled() {
            out.push_str(" disabled");
        }
        out
    }
}

// ============================================================================
// A11yQueryError
// ============================================================================

/// What a unique-node query searched for.
///
/// Kept as a typed value rather than a pre-rendered string so a test can match
/// on the query a failure names without parsing a message.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum A11yQuery {
    /// Match on [`A11yNode::role`].
    Role(Role),
    /// Match on an exact [`A11yNode::label`].
    Label(String),
    /// Match on both a role and an exact label.
    RoleAndLabel(Role, String),
}

impl fmt::Display for A11yQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Role(role) => write!(f, "role == {role:?}"),
            Self::Label(label) => write!(f, "label == {label:?}"),
            Self::RoleAndLabel(role, label) => {
                write!(f, "role == {role:?} and label == {label:?}")
            }
        }
    }
}

/// Why a unique-node query did not resolve.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum A11yQueryError {
    /// Nothing matched.
    #[error("no semantics node matched {query}; reachable nodes were:\n{tree}")]
    NotFound {
        /// The predicate that was searched for.
        query: A11yQuery,
        /// The tree as it actually was, from [`A11yTree::describe`].
        tree: String,
    },
    /// More than one node matched.
    #[error("{} semantics nodes matched {query}, expected exactly one:\n  {}", matches.len(), matches.join("\n  "))]
    Ambiguous {
        /// The predicate that was searched for.
        query: A11yQuery,
        /// One [`A11yNode::describe`] line per match.
        matches: Vec<String>,
    },
}

/// Why a platform accessibility action could not be delivered.
///
/// Split from [`SemanticsActionError`] because the two answer different
/// questions: that one says the *node* refused, this one adds the case where the
/// framework had nothing to deliver the request to at all. Keeping them distinct
/// is what lets a test assert the second — a platform action with no FLUI
/// counterpart is a dropped request, and a dropped request that no test can name
/// is the failure mode this module exists to catch.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InvokeActionError {
    /// The platform request did not decode: an id FLUI never exports, an
    /// action with no FLUI counterpart, or a payload that does not fit the
    /// action. Refused before the request touches the tree, so a malformed
    /// request never reads as "the tree changed".
    #[error(transparent)]
    Decode(#[from] ActionDecodeError),

    /// Resolution against the presentation's current semantics tree failed.
    #[error(transparent)]
    Resolution(#[from] SemanticsActionError),
}

/// Deliver an accessibility action to the node it addresses, as a platform
/// adapter would.
///
/// Crate-private: a widget's action handlers are owner-local and run only
/// inside its UI runtime, so the public entry point is
/// [`TestPlatform::accessibility_action`](crate::scenario::TestPlatform::accessibility_action), which
/// enters the UI runtime around this.
///
/// The write half of this module: [`A11yTree::nodes`] and
/// [`A11yNode::supports_action`] say what the tree *advertises*, and this says
/// whether pressing it *does* anything. A node can do both and still be dead:
/// an action advertised outbound that the inbound adapter cannot route back is
/// a control a screen reader can see and press to no effect. So a round trip
/// starts from the platform's own request type rather than from FLUI's
/// action enum. Taking [`accesskit::ActionRequest`] whole is what makes the
/// test cross the production decoder (`PipelineOwner::decode_semantics_action`) instead
/// of starting one step past it, where a routing gap is invisible.
///
/// The decoded request goes to the door production passes,
/// `PresentationState::dispatch_semantics_action`, through
/// [`RuntimeProbe::dispatch_semantics_action`](flui_runtime::testing::RuntimeProbe::dispatch_semantics_action) (ADR-0424 §7): its two
/// closing checks, the resolution, the tap regions told of an activation, and
/// the handler, run with no pipeline borrow held. No step is sequenced here.
///
/// **`ActionRequest::target_tree` is not consulted.** A presentation hosts one
/// semantics tree today, so `presentation` is the only tree a request can be
/// addressed to and there is nothing to route on. `target_node` is still
/// validated: a value that is not a valid node id is rejected rather than
/// looked up in whichever tree happens to be mounted. The field becomes
/// load-bearing the moment one presentation can host more than one tree, which
/// is why it is named here rather than silently ignored.
///
/// A payload that does not fit its action is refused while it is decoded;
/// numeric values are checked against the current node's range by the owner.
/// Neither invokes a callback. Expand and collapse retain their explicit
/// direction.
///
/// # Errors
///
/// [`InvokeActionError::Decode`] when the request does not decode: a node id
/// FLUI never exports, an action with no FLUI counterpart, or a payload that
/// does not fit. [`InvokeActionError::Resolution`] when the presentation is
/// closing or has no semantics owner, when the node id is unknown, or when the
/// node does not effectively support the action, the last of which is how
/// `block_user_actions` becomes observable. An action that was reached and not done is no error: it
/// answers [`ActionOutcome::NotPerformed`].
pub(crate) fn invoke_semantics_action(
    ui_runtime: &UiRuntime,
    presentation: PresentationId,
    cell: &PipelineCell,
    request: accesskit::ActionRequest,
) -> Result<ActionOutcome, InvokeActionError> {
    let translated = cell.with(|owner| owner.decode_semantics_action(&request))?;
    Ok(ui_runtime
        .probe()
        .dispatch_semantics_action(presentation, translated)?)
}

/// Whether `node` is one of a presentation's announcer nodes.
fn is_announcer(node: &Node) -> bool {
    node.author_id().is_some_and(|id| {
        [
            flui_semantics::Urgency::Polite,
            flui_semantics::Urgency::Assertive,
        ]
        .iter()
        .any(|urgency| urgency.announcer_identifier() == id)
    })
}

#[cfg(test)]
mod tests {

    use accesskit::{TreeId, TreeInfo};

    use super::*;

    fn node(role: Role, label: &str, children: &[NodeId]) -> Node {
        let mut n = Node::new(role);
        n.set_label(label.to_string());
        n.set_children(children.to_vec());
        n
    }

    /// Root -> [a, b], where `b` is emitted *before* `a` and the root last, so
    /// slab order and tree order disagree on every element.
    fn scrambled_update() -> TreeUpdate {
        let (root, a, b) = (NodeId(0), NodeId(1), NodeId(2));
        TreeUpdate {
            nodes: vec![
                (b, node(Role::Button, "b", &[])),
                (a, node(Role::Button, "a", &[])),
                (root, node(Role::GenericContainer, "root", &[a, b])),
            ],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: a,
        }
    }

    #[test]
    fn queries_return_tree_order_not_emission_order() {
        let tree = A11yTree::new(scrambled_update());

        let labels: Vec<_> = tree
            .nodes()
            .map(|n| n.label().unwrap().to_string())
            .collect();
        assert_eq!(
            labels,
            ["root", "a", "b"],
            "pre-order from the root, not the order nodes were emitted in"
        );

        let buttons = tree.find_all(Role::Button);
        assert_eq!(
            buttons
                .iter()
                .map(|n| n.label().unwrap())
                .collect::<Vec<_>>(),
            ["a", "b"],
            "`find_all(...)[0]` must be the first button a screen reader reaches"
        );
    }

    #[test]
    fn window_bounds_composes_ancestors_and_terminates_on_cyclic_updates() {
        let (root, group, button) = (NodeId(10), NodeId(11), NodeId(12));
        let mut root_node = node(Role::Window, "win", &[group]);
        root_node.set_transform(accesskit::Affine::translate(accesskit::Vec2::new(5.0, 7.0)));
        let mut group_node = node(Role::GenericContainer, "group", &[button]);
        group_node.set_transform(accesskit::Affine::translate(accesskit::Vec2::new(
            10.0, 20.0,
        )));
        let mut button_node = node(Role::Button, "ok", &[root]);
        button_node.set_bounds(A11yRect::new(1.0, 2.0, 31.0, 22.0));

        let tree = A11yTree::new(TreeUpdate {
            nodes: vec![
                (button, button_node),
                (group, group_node),
                (root, root_node),
            ],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: button,
        });
        let found = tree.focus().expect("focused button is reachable");
        assert_eq!(found.id(), button);
        assert_eq!(
            tree.window_bounds(&found),
            Some(A11yRect::new(16.0, 29.0, 46.0, 49.0))
        );
    }
}
