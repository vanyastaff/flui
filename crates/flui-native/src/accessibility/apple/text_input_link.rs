//! Which node the view that edits a field is named for, told to the iOS
//! adapter so VoiceOver follows the field while the keyboard types into it.
//!
//! The text input session knows no semantics node, and the field it edits is
//! the tree's focus. So the view is named for the focus of the latest update
//! the bridge applied, when that focus is an editable field it may name, and
//! named again whenever an applied update moves the focus to another such
//! field while the view edits: a field focused before or after the keyboard
//! comes up ends up named either way. A focus on anything else (the root
//! when nothing claims focus, a button) names nothing, so the adapter never
//! moves VoiceOver to it, and clears a field named before.
//!
//! A password field is not named: the adapter reads the live view's text
//! unit for unit, while the field publishes one mask character per
//! grapheme, so positions would disagree; VoiceOver reads its stand-in.
//! Pure Rust, so its rules run on every host.

use accesskit::{Node, NodeId, Role, TreeId, TreeUpdate};
use rustc_hash::FxHashSet;

/// What the bridge tells the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkChange<V> {
    /// `view` edits the node.
    Name(V, NodeId),
    /// No view edits a field any more.
    Clear,
}

/// The editing view, the fields the view may be named for, the focus of the
/// latest applied update when it is one, and the node the adapter was last
/// told the view edits.
#[derive(Debug)]
pub(crate) struct TextInputLink<V> {
    editing: Option<V>,
    /// The fields of the updates since the last self-contained one. Ids are
    /// generational and a removed node is never published again, so a field
    /// that left the tree stays here until the next self-contained update
    /// (each activation publishes one) or until the set reaches
    /// [`MAX_FIELDS`] and starts over from the focus, whichever comes first.
    fields: FxHashSet<NodeId>,
    focus: Option<NodeId>,
    named: Option<NodeId>,
}

impl<V> Default for TextInputLink<V> {
    fn default() -> Self {
        Self {
            editing: None,
            fields: FxHashSet::default(),
            focus: None,
            named: None,
        }
    }
}

impl<V: Clone> TextInputLink<V> {
    /// `view` became the first responder for a field.
    pub(crate) fn began(&mut self, view: V) -> Option<LinkChange<V>> {
        self.editing = Some(view);
        self.named = None;
        self.name()
    }

    /// The view stopped editing; a view that never began tells nothing.
    pub(crate) fn ended(&mut self) -> Option<LinkChange<V>> {
        self.editing.take()?;
        self.named = None;
        Some(LinkChange::Clear)
    }

    /// `update` is applied to the adapter. Only the main tree's updates
    /// count: a subtree's focus is not the field the keyboard edits.
    pub(crate) fn applied(&mut self, update: &TreeUpdate) -> Option<LinkChange<V>> {
        if update.tree_id != TreeId::ROOT {
            return None;
        }
        if update.tree.is_some() {
            self.fields.clear();
        } else if self.fields.len() >= MAX_FIELDS {
            // The field in focus may have been published long ago.
            self.fields.retain(|id| *id == update.focus);
        }
        for (id, node) in &update.nodes {
            if is_nameable_field(node) {
                self.fields.insert(*id);
            } else {
                self.fields.remove(id);
            }
        }
        self.focus = self.fields.contains(&update.focus).then_some(update.focus);
        self.name()
    }

    /// The editing view named for the focus, when the focus is a field and
    /// the adapter was told another node or none; cleared when the focus
    /// left the named field for anything the view may not be named for (a
    /// password field, a button), which would otherwise keep reading the
    /// live view's text as the old field's.
    fn name(&mut self) -> Option<LinkChange<V>> {
        let view = self.editing.clone()?;
        let Some(focus) = self.focus else {
            return self.named.take().map(|_| LinkChange::Clear);
        };
        if self.named == Some(focus) {
            return None;
        }
        self.named = Some(focus);
        Some(LinkChange::Name(view, focus))
    }
}

/// The most fields the link keeps before it starts over; a field forgotten so
/// is found again when an update publishes it.
const MAX_FIELDS: usize = 1024;

/// An editable text field other than a password, the nodes the adapter
/// follows through a live view (`TextInputNode::is_needed_for` in
/// `accesskit_ios` 0.3.0, less spin buttons and passwords).
fn is_nameable_field(node: &Node) -> bool {
    let field = matches!(
        node.role(),
        Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::DateInput
            | Role::DateTimeInput
            | Role::WeekInput
            | Role::MonthInput
            | Role::TimeInput
            | Role::EmailInput
            | Role::NumberInput
            | Role::PhoneNumberInput
            | Role::UrlInput
            | Role::EditableComboBox
    );
    field && !node.is_read_only()
}

#[cfg(test)]
mod tests {
    use accesskit::{Node, NodeId, Role, TreeId, TreeUpdate};

    use super::{LinkChange, MAX_FIELDS, TextInputLink};

    type Link = TextInputLink<&'static str>;

    const ROOT: NodeId = NodeId(1);
    const FIELD: NodeId = NodeId(2);
    const OTHER_FIELD: NodeId = NodeId(3);
    const BUTTON: NodeId = NodeId(4);
    const PASSWORD: NodeId = NodeId(5);
    const READ_ONLY: NodeId = NodeId(6);

    /// An update of the main tree holding every kind of node, focused on
    /// `focus`.
    fn update(focus: NodeId) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_children(vec![FIELD, OTHER_FIELD, BUTTON, PASSWORD, READ_ONLY]);
        let mut read_only = Node::new(Role::TextInput);
        read_only.set_read_only();
        TreeUpdate {
            nodes: vec![
                (ROOT, root),
                (FIELD, Node::new(Role::TextInput)),
                (OTHER_FIELD, Node::new(Role::MultilineTextInput)),
                (BUTTON, Node::new(Role::Button)),
                (PASSWORD, Node::new(Role::PasswordInput)),
                (READ_ONLY, read_only),
            ],
            tree: None,
            tree_id: TreeId::ROOT,
            focus,
        }
    }

    /// An update that only moves the focus.
    fn focus_only(focus: NodeId) -> TreeUpdate {
        TreeUpdate {
            nodes: Vec::new(),
            tree: None,
            tree_id: TreeId::ROOT,
            focus,
        }
    }

    #[test]
    fn a_view_that_begins_after_the_focus_moved_is_named_for_it() {
        let mut link = Link::default();
        assert_eq!(link.applied(&update(FIELD)), None, "no view edits yet");
        assert_eq!(link.began("view"), Some(LinkChange::Name("view", FIELD)));
        assert_eq!(link.applied(&focus_only(FIELD)), None, "named once");
    }

    #[test]
    fn a_view_that_begins_before_the_focus_moved_is_named_when_it_moves() {
        let mut link = Link::default();
        link.applied(&update(ROOT));
        assert_eq!(link.began("view"), None, "the root is no field");
        assert_eq!(
            link.applied(&focus_only(FIELD)),
            Some(LinkChange::Name("view", FIELD))
        );
        assert_eq!(
            link.applied(&focus_only(OTHER_FIELD)),
            Some(LinkChange::Name("view", OTHER_FIELD))
        );
    }

    #[test]
    fn a_focus_on_anything_but_an_editable_field_names_nothing() {
        for focus in [ROOT, BUTTON, PASSWORD, READ_ONLY] {
            let mut link = Link::default();
            link.applied(&update(focus));
            assert_eq!(link.began("view"), None, "{focus:?}");
        }
    }

    #[test]
    fn a_field_published_again_as_another_node_is_named_no_more() {
        let mut link = Link::default();
        link.applied(&update(BUTTON));
        link.began("view");
        let reused = TreeUpdate {
            nodes: vec![(FIELD, Node::new(Role::Button))],
            ..focus_only(FIELD)
        };
        assert_eq!(link.applied(&reused), None);
    }

    #[test]
    fn a_subtree_update_moves_nothing() {
        let mut link = Link::default();
        link.began("view");
        let subtree = TreeUpdate {
            tree_id: TreeId(accesskit::Uuid::from_u128(7)),
            ..update(FIELD)
        };
        assert_eq!(link.applied(&subtree), None);
        assert_eq!(
            link.applied(&update(FIELD)),
            Some(LinkChange::Name("view", FIELD))
        );
    }

    #[test]
    fn a_focus_that_leaves_the_named_field_for_one_it_may_not_name_clears() {
        for other in [PASSWORD, BUTTON, ROOT] {
            let mut link = Link::default();
            link.applied(&update(FIELD));
            link.began("view");
            assert_eq!(
                link.applied(&focus_only(other)),
                Some(LinkChange::Clear),
                "{other:?}"
            );
            assert_eq!(link.applied(&focus_only(other)), None, "cleared once");
            assert_eq!(
                link.applied(&focus_only(FIELD)),
                Some(LinkChange::Name("view", FIELD)),
                "back on a field it is named again"
            );
        }
    }

    #[test]
    fn a_field_shown_as_a_password_while_edited_is_named_no_more() {
        let mut link = Link::default();
        link.applied(&update(FIELD));
        link.began("view");
        let shown_as_password = TreeUpdate {
            nodes: vec![(FIELD, Node::new(Role::PasswordInput))],
            ..focus_only(FIELD)
        };
        assert_eq!(link.applied(&shown_as_password), Some(LinkChange::Clear));
    }

    #[test]
    fn a_self_contained_update_forgets_the_fields_it_does_not_hold() {
        let mut link = Link::default();
        link.applied(&update(BUTTON));
        let whole = TreeUpdate {
            nodes: vec![(ROOT, Node::new(Role::Window))],
            tree: Some(accesskit::TreeInfo::new(ROOT)),
            ..focus_only(ROOT)
        };
        link.applied(&whole);
        link.began("view");
        assert_eq!(
            link.applied(&focus_only(FIELD)),
            None,
            "a field the whole tree no longer holds is not named"
        );
    }

    /// A long session publishes more fields than the link keeps, and few
    /// updates stand alone: the field being typed in stays named through the
    /// start over. Red-check: clear every field at the limit.
    /// ```diff
    /// src/accessibility/apple/text_input_link.rs
    /// -            self.fields.retain(|id| *id == update.focus);
    /// +            self.fields.clear();
    /// ```
    #[test]
    fn the_field_in_focus_outlives_the_start_over() {
        let mut link = Link::default();
        link.applied(&update(FIELD));
        assert_eq!(link.began("view"), Some(LinkChange::Name("view", FIELD)));
        let scrolled_by = 100..100 + 2 * u64::try_from(MAX_FIELDS).expect("a small number");
        for id in scrolled_by {
            let row = TreeUpdate {
                nodes: vec![(NodeId(id), Node::new(Role::TextInput))],
                ..focus_only(FIELD)
            };
            assert_eq!(link.applied(&row), None, "still named, at node {id}");
            assert!(link.fields.len() <= MAX_FIELDS + 1);
        }
    }

    #[test]
    fn ending_clears_once_and_a_new_session_names_again() {
        let mut link = Link::default();
        link.applied(&update(FIELD));
        link.began("view");
        assert_eq!(link.ended(), Some(LinkChange::Clear));
        assert_eq!(
            link.ended(),
            None,
            "a view that is not editing tells nothing"
        );
        assert_eq!(link.applied(&focus_only(FIELD)), None, "no view edits");
        assert_eq!(link.began("view"), Some(LinkChange::Name("view", FIELD)));
    }

    #[test]
    fn a_view_that_begins_again_is_named_again() {
        let mut link = Link::default();
        link.applied(&update(FIELD));
        assert_eq!(link.began("first"), Some(LinkChange::Name("first", FIELD)));
        assert_eq!(
            link.began("second"),
            Some(LinkChange::Name("second", FIELD))
        );
    }
}
