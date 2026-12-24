//! What an adapter holds after content moved or a list changed its rows
//! (ADR-0483 §§1, 6, 7): each update is applied to an `accesskit_consumer`
//! tree, as every adapter applies it, and compared with a whole publication of
//! the same tree.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use accesskit::{Affine, NodeId};
use accesskit_consumer::{
    FilterResult, NodeRef, Tree, TreeChangeHandler, common_filter_with_root_exception as filter,
};
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{RenderId, SemanticsId};
use flui_semantics::{
    AccessibilityNodeId, SemanticsAnchor, SemanticsNode, SemanticsOwner, SemanticsRelation,
    SemanticsRole, TreeUpdate, tree_to_update,
};
use rustc_hash::FxHashMap;

const ROW_HEIGHT: f64 = 50.0;
const VIEW_HEIGHT: f64 = 200.0;

/// The nodes an adapter registered with the desktop, kept as the AT-SPI one
/// keeps them (`accesskit_atspi_common`, `AdapterChangeHandler`).
#[derive(Default)]
struct Registered(BTreeSet<NodeId>);

impl Registered {
    fn add_subtree(&mut self, node: &NodeRef<'_>) {
        self.0.insert(node.locate().0);
        for child in node.filtered_children(&filter) {
            self.add_subtree(&child);
        }
    }

    fn remove_subtree(&mut self, node: &NodeRef<'_>) {
        for child in node.filtered_children(&filter) {
            self.remove_subtree(&child);
        }
        self.0.remove(&node.locate().0);
    }
}

impl TreeChangeHandler for Registered {
    fn node_added(&mut self, node: &NodeRef<'_>) {
        if filter(node) == FilterResult::Include {
            self.0.insert(node.locate().0);
        }
    }

    fn node_updated(&mut self, old: &NodeRef<'_>, new: &NodeRef<'_>) {
        match (filter(old), filter(new)) {
            (FilterResult::ExcludeSubtree, FilterResult::Include) => self.add_subtree(new),
            (FilterResult::ExcludeNode, FilterResult::Include) => {
                self.0.insert(new.locate().0);
            }
            (FilterResult::Include, FilterResult::ExcludeSubtree) => self.remove_subtree(old),
            (FilterResult::Include, FilterResult::ExcludeNode) => {
                self.0.remove(&old.locate().0);
            }
            _ => {}
        }
    }

    fn focus_moved(&mut self, _old: Option<&NodeRef<'_>>, _new: Option<&NodeRef<'_>>) {}

    fn node_removed(&mut self, node: &NodeRef<'_>) {
        if filter(node) == FilterResult::Include {
            self.0.remove(&node.locate().0);
        }
    }
}

/// An owner whose updates reach one adapter.
struct Published {
    owner: SemanticsOwner,
    received: Rc<RefCell<Vec<TreeUpdate>>>,
    /// The adapter panics on what it is handed.
    refuses: Rc<Cell<bool>>,
    adapter: Option<(Tree, Registered)>,
    /// Every node the adapter holds, as it was sent.
    held: FxHashMap<NodeId, accesskit::Node>,
}

impl Published {
    fn new() -> Self {
        let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
        let refuses: Rc<Cell<bool>> = Rc::default();
        Self {
            owner: SemanticsOwner::new(Self::callback(&received, &refuses)),
            received,
            refuses,
            adapter: None,
            held: FxHashMap::default(),
        }
    }

    fn callback(
        received: &Rc<RefCell<Vec<TreeUpdate>>>,
        refuses: &Rc<Cell<bool>>,
    ) -> Rc<dyn Fn(&TreeUpdate)> {
        let (received, refuses) = (Rc::clone(received), Rc::clone(refuses));
        Rc::new(move |update| {
            received.borrow_mut().push(update.clone());
            assert!(!refuses.get(), "the adapter refuses the update");
        })
    }

    /// Puts another adapter, which holds nothing, in the place of this one.
    fn change_adapter(&mut self) {
        self.adapter = None;
        self.held.clear();
        let callback = Self::callback(&self.received, &self.refuses);
        self.owner.set_callback(callback);
    }

    /// Publishes, hands the adapter what was sent and holds what it has now to
    /// a whole publication and to its own filter. Answers the nodes sent, by
    /// label, and whether the update was a whole tree.
    #[track_caller]
    fn deliver(&mut self) -> (Vec<String>, bool) {
        self.owner.flush();
        let mut sent = Vec::new();
        let mut whole = false;
        for update in self.received.borrow_mut().drain(..) {
            whole |= update.tree.is_some();
            sent.extend(
                update
                    .nodes
                    .iter()
                    .map(|(_, node)| node.label().unwrap_or("").to_owned()),
            );
            self.held.extend(update.nodes.iter().cloned());
            if let Some((tree, registered)) = &mut self.adapter {
                tree.update_and_process_changes(update, registered);
            } else {
                let tree = Tree::new(update, true);
                let mut registered = Registered::default();
                registered.add_subtree(&tree.state().root());
                self.adapter = Some((tree, registered));
            }
        }
        self.check();
        (sent, whole)
    }

    #[track_caller]
    fn check(&mut self) {
        let (tree, registered) = self.adapter.as_ref().expect("a tree was published");
        let mut full = self
            .owner
            .to_accesskit_tree_update(None)
            .expect("the tree has a root");
        // The adapter drops what no list names any more.
        let mut reachable = BTreeSet::new();
        let mut pending = vec![full.tree.as_ref().expect("a whole tree").root];
        while let Some(id) = pending.pop() {
            reachable.insert(id);
            pending.extend(self.held[&id].children());
        }
        self.held.retain(|id, _| reachable.contains(id));
        full.nodes.sort_by_key(|(id, _)| *id);
        let mut held: Vec<(NodeId, accesskit::Node)> = self
            .held
            .iter()
            .map(|(id, node)| (*id, node.clone()))
            .collect();
        held.sort_by_key(|(id, _)| *id);
        assert_eq!(held, full.nodes, "what the adapter holds is the whole tree");
        assert_eq!(
            tree.state().focus().map(|node| node.locate().0),
            Some(full.focus),
            "and its focus"
        );

        // A node told of anew differs from the tree's by the flag no adapter reads.
        let plain = tree_to_update(self.owner.tree(), None).expect("the tree has a root");
        for (id, node) in plain.nodes {
            let mut told = self.held[&id].clone();
            told.clear_is_page_breaking_object();
            if id == full.tree.as_ref().expect("a whole tree").root {
                assert_eq!(told.bounds(), node.bounds());
            } else {
                assert_eq!(told, node);
            }
        }

        for node in self.held.values() {
            assert_ne!(
                node.transform(),
                Some(&Affine::IDENTITY),
                "a node in its parent's space names none"
            );
        }

        let mut kept = Registered::default();
        kept.add_subtree(&tree.state().root());
        assert_eq!(
            registered.0, kept.0,
            "the adapter registered the nodes its filter leaves in, and no other"
        );
    }

    fn id(&self, render: usize) -> SemanticsId {
        self.owner
            .tree()
            .find_by_accessibility_id(AccessibilityNodeId::from(RenderId::new(render)))
            .expect("the node is in the tree")
    }
}

fn node(render: usize, label: &str) -> SemanticsNode {
    let mut node = SemanticsNode::new().with_source_render_id(RenderId::new(render));
    node.config_mut().set_label(label);
    node
}

const ROOT: usize = 1;
const LIST: usize = 2;
const FIRST_ROW: usize = 10;

fn row(index: usize) -> SemanticsNode {
    let mut row = node(FIRST_ROW + index, &format!("row {index}"));
    #[expect(clippy::cast_precision_loss, reason = "a small row index")]
    row.set_rect(Rect::from_ltwh(
        0.0,
        index as f64 * ROW_HEIGHT,
        300.0,
        ROW_HEIGHT,
    ));
    row
}

/// A clipping list at `top` whose space lies `scrolled` above its rect.
fn list(top: f64, scrolled: f64) -> SemanticsNode {
    let mut list = node(LIST, "list");
    list.config_mut().set_role(SemanticsRole::List);
    list.set_clips_children(true);
    list.set_origin(Offset::new(0.0, top - scrolled));
    list.set_rect(Rect::from_ltwh(0.0, scrolled, 300.0, VIEW_HEIGHT));
    list
}

/// Replaces the root and the list, keeping the rows that stay.
fn show_rows(published: &mut Published, rows: std::ops::Range<usize>, scrolled: f64) {
    let tree = published.owner.tree_mut();
    let kept: Vec<SemanticsId> = rows
        .clone()
        .filter_map(|index| tree.find_by_accessibility_id(RenderId::new(FIRST_ROW + index).into()))
        .collect();
    drop(tree.take_all_but(&kept));
    let rows: Vec<SemanticsId> = rows
        .map(|index| {
            tree.find_by_accessibility_id(RenderId::new(FIRST_ROW + index).into())
                .unwrap_or_else(|| tree.insert(row(index)))
        })
        .collect();
    let list = tree.insert_over(list(40.0, scrolled), &rows);
    let root = tree.insert_over(node(ROOT, "page"), &[list]);
    tree.set_root(Some(root));
}

/// Rows that scroll move their list's space and nothing else, and those that
/// come into reach or leave it reach the adapter, at every fraction of a
/// device pixel.
#[test]
fn a_scrolled_list_sends_itself_and_the_rows_at_its_edges() {
    for ratio in [1.0, 1.25, 1.5] {
        let mut published = Published::new();
        published.owner.set_device_pixel_ratio(ratio);
        show_rows(&mut published, 0..30, 0.0);
        let (_, whole) = published.deliver();
        assert!(whole, "a new adapter takes the whole tree");

        let mut scrolled = 0.0;
        // Steps inside a row, onto a row's edge, over several rows, and back.
        for step in [
            12.0, 38.0, 0.1, 49.9, 50.0, 100.0, 333.3, 7.7, -50.0, -441.0,
        ] {
            scrolled += step;
            show_rows(&mut published, 0..30, scrolled);
            let (sent, _) = published.deliver();
            assert!(
                sent.contains(&"list".to_owned()),
                "the list moved its rows: {sent:?}"
            );
            // A step of a row at most sends, for each edge, the rows next to it
            // before and after; a longer one sends every row it passes.
            assert!(
                step.abs() > ROW_HEIGHT || sent.len() <= 9,
                "a step of {step} at ratio {ratio} sent {sent:?}"
            );
        }

        published.owner.flush();
        assert!(
            published.received.borrow().is_empty(),
            "a list at rest sends nothing"
        );
    }
}

/// A lazy list that brings rows in and lets others go sends the rows it
/// gained, itself, and the rows at its edges, not the whole tree.
#[test]
fn a_list_that_changes_its_rows_sends_only_what_changed() {
    let mut published = Published::new();
    show_rows(&mut published, 0..6, 0.0);
    published.deliver();
    for (first, scrolled) in [
        (1_usize, 60.0),
        (2, 110.0),
        (6, 300.0),
        (3, 160.0),
        (0, 0.0),
    ] {
        show_rows(&mut published, first..first + 6, scrolled);
        let (sent, whole) = published.deliver();
        assert!(!whole, "the shape changed by the tree's own operations");
        assert!(sent.contains(&"list".to_owned()), "{sent:?}");
        assert!(
            !sent.contains(&"page".to_owned()),
            "the page lists what it listed: {sent:?}"
        );
    }
}

/// A child between a clipping node and its rows that a reader looks through
/// (a sliver group) does not hide the rows from the reach check.
#[test]
fn rows_under_a_transparent_group_are_told_of_too() {
    let mut published = Published::new();
    let place = |published: &mut Published, scrolled: f64| {
        let tree = published.owner.tree_mut();
        let kept: Vec<SemanticsId> = (0..12)
            .filter_map(|index| {
                tree.find_by_accessibility_id(RenderId::new(FIRST_ROW + index).into())
            })
            .collect();
        drop(tree.take_all_but(&kept));
        let rows: Vec<SemanticsId> = if kept.is_empty() {
            (0..12).map(|index| tree.insert(row(index))).collect()
        } else {
            kept
        };
        let mut group = SemanticsNode::new().with_source_render_id(RenderId::new(3));
        group.set_origin(Offset::new(0.0, -scrolled));
        group.set_rect(Rect::from_ltwh(0.0, 0.0, 300.0, 600.0));
        let group = tree.insert_over(group, &rows);
        let list = tree.insert_over(list(0.0, 0.0), &[group]);
        let root = tree.insert_over(node(ROOT, "page"), &[list]);
        tree.set_root(Some(root));
    };
    place(&mut published, 0.0);
    published.deliver();
    for scrolled in [30.0, 60.0, 150.0, 155.0, 0.0] {
        place(&mut published, scrolled);
        let (_, whole) = published.deliver();
        assert!(!whole, "nothing was added");
    }
}

/// A dialog that opens focused, with a field its title names: the update that
/// adds them carries the focus and the relation.
#[test]
fn a_node_an_update_adds_takes_the_focus_and_names_another() {
    let mut published = Published::new();
    show_rows(&mut published, 0..3, 0.0);
    published.deliver();

    let anchor = SemanticsAnchor::new();
    let mut title = node(70, "Rename");
    title.config_mut().add_anchor(anchor.clone());
    let mut field = SemanticsNode::new().with_source_render_id(RenderId::new(71));
    field.config_mut().set_role(SemanticsRole::TextInput);
    field.config_mut().set_focused(true);
    field
        .config_mut()
        .add_relation(SemanticsRelation::LabelledBy, anchor);
    let tree = published.owner.tree_mut();
    let list = tree
        .find_by_accessibility_id(RenderId::new(LIST).into())
        .expect("the list is in the tree");
    drop(tree.take_all_but(&[list]));
    let (title, field) = (tree.insert(title), tree.insert(field));
    let root = tree.insert_over(node(ROOT, "page"), &[list, title, field]);
    tree.set_root(Some(root));

    let (sent, whole) = published.deliver();
    assert!(!whole, "the dialog's nodes are an addition: {sent:?}");
    let (adapter, _) = published.adapter.as_ref().expect("a tree was published");
    let focused = adapter.state().focus().expect("a node has the focus");
    assert_eq!(focused.role(), accesskit::Role::TextInput);
    assert_eq!(focused.label().as_deref(), Some("Rename"));
}

/// A child that was clean and nobody's when the tree was published was never
/// sent, so the update that lists it carries the whole tree.
#[test]
fn a_clean_child_the_adapter_never_had_comes_with_the_whole_tree() {
    let mut published = Published::new();
    show_rows(&mut published, 0..2, 0.0);
    let loose = published.owner.insert(node(90, "loose"));
    published.deliver();

    let rows = [published.id(FIRST_ROW), published.id(FIRST_ROW + 1), loose];
    let tree = published.owner.tree_mut();
    drop(tree.take_all_but(&rows));
    let list = tree.insert_over(list(40.0, 0.0), &rows);
    let root = tree.insert_over(node(ROOT, "page"), &[list]);
    tree.set_root(Some(root));
    let (sent, whole) = published.deliver();
    assert!(whole, "{sent:?}");
    assert!(sent.contains(&"loose".to_owned()), "{sent:?}");
}

/// A node no list names any more is gone from the adapter, whether it left the
/// arena or only its parent, with all below it: listed again as it was, it is
/// sent again, and until then it takes no focus and names nothing.
#[test]
fn a_node_that_only_left_its_parent_is_sent_again_when_it_is_listed_again() {
    let mut published = Published::new();
    let anchor = SemanticsAnchor::new();
    let tree = published.owner.tree_mut();
    let inside = tree.insert(node(80, "inside"));
    let mut dialog = node(81, "Rename");
    dialog.config_mut().add_anchor(anchor.clone());
    dialog.config_mut().set_focused(true);
    let dialog = tree.insert_over(dialog, &[inside]);
    let mut field = SemanticsNode::new().with_source_render_id(RenderId::new(82));
    field.config_mut().set_role(SemanticsRole::TextInput);
    field
        .config_mut()
        .add_relation(SemanticsRelation::LabelledBy, anchor);
    let field = tree.insert(field);
    let root = tree.insert_over(node(ROOT, "page"), &[dialog, field]);
    tree.set_root(Some(root));
    published.deliver();

    // They moved too, which is no reason to send a node no list names.
    published.owner.remove_child(root, dialog);
    let tree = published.owner.tree_mut();
    tree.set_origin(dialog, Offset::new(0.0, 8.0));
    tree.set_origin(inside, Offset::new(0.0, 8.0));
    let (sent, whole) = published.deliver();
    assert!(!whole, "{sent:?}");
    assert!(
        !sent.contains(&"Rename".to_owned()),
        "no list names it: {sent:?}"
    );

    published.owner.add_child(root, dialog);
    let (sent, _) = published.deliver();
    for label in ["Rename", "inside"] {
        assert!(sent.contains(&label.to_owned()), "{sent:?}");
    }
}

/// Rows the filter left out past the edge of their container come in without
/// having moved when it stops clipping them: it says so, becomes one a reader
/// looks through, or hands them to one that clips nothing.
#[test]
fn rows_come_into_reach_when_what_clipped_them_no_longer_does() {
    let under = |published: &mut Published, page: &str, over: &dyn Fn(&mut SemanticsNode)| {
        let tree = published.owner.tree_mut();
        let rows: Vec<SemanticsId> = (0..12)
            .filter_map(|index| {
                tree.find_by_accessibility_id(RenderId::new(FIRST_ROW + index).into())
            })
            .collect();
        drop(tree.take_all_but(&rows));
        let rows: Vec<SemanticsId> = if rows.is_empty() {
            (0..12).map(|index| tree.insert(row(index))).collect()
        } else {
            rows
        };
        let mut container = list(0.0, 0.0);
        over(&mut container);
        let container = tree.insert_over(container, &rows);
        let root = tree.insert_over(node(ROOT, page), &[container]);
        tree.set_root(Some(root));
    };
    type Change<'a> = &'a dyn Fn(&mut SemanticsNode);
    let as_it_is: Change<'_> = &|_| {};
    let offers = |list: &mut SemanticsNode, is_barred: bool| {
        let config = list.config_mut();
        config.set_role(SemanticsRole::None);
        config.set_label("");
        config.add_custom_action("Undo", flui_semantics::SemanticsActionHandler::new(|_| {}));
        config.set_blocks_user_actions(is_barred);
    };
    let changes: [(Change<'_>, Change<'_>); 4] = [
        (as_it_is, &|list| list.set_clips_children(false)),
        (as_it_is, &|list| {
            list.config_mut().set_role(SemanticsRole::None);
            list.config_mut().set_label("");
        }),
        (as_it_is, &|list| {
            *list = std::mem::take(list).with_source_render_id(RenderId::new(3));
            list.set_clips_children(false);
        }),
        // What it offers is all that keeps it, for as long as it is offered.
        (&|list| offers(list, false), &|list| offers(list, true)),
    ];
    // The root is the window to a reader, with a name of its own or without.
    for ((clipping, change), page) in changes
        .into_iter()
        .flat_map(|change| [(change, "page"), (change, "")])
    {
        let mut published = Published::new();
        under(&mut published, page, clipping);
        published.deliver();
        // The rows past the edge are out of reach, and then in it, and out again.
        under(&mut published, page, change);
        published.deliver();
        under(&mut published, page, clipping);
        published.deliver();
    }
}

/// A node that takes the place of another under an identity of its own is named by the list it is
/// in, though nothing else changed about the node that has the list.
#[test]
fn a_node_with_another_identity_is_listed_by_the_parent_it_had() {
    let mut published = Published::new();
    show_rows(&mut published, 0..3, 0.0);
    published.deliver();
    for (was, now) in [(1, 20), (20, 21)] {
        let id = published.id(FIRST_ROW + was);
        drop(published.owner.tree_mut().replace_over(id, row(now), &[]));
        published.deliver();
    }
    let rows: Vec<SemanticsId> = [0, 21, 2].map(|row| published.id(FIRST_ROW + row)).into();
    let tree = published.owner.tree_mut();
    let list = tree.find_by_accessibility_id(RenderId::new(LIST).into());
    let list = list.expect("the list is in the tree");
    drop(tree.take_below(list, &rows));
    let mut other = self::list(40.0, 0.0);
    other = std::mem::take(&mut other).with_source_render_id(RenderId::new(3));
    drop(tree.replace_over(list, other, &rows));
    published.deliver();
}

/// A new adapter takes the tree as it stands, moved since the last flush or
/// never flushed: a row past the edge in it is told of when it comes in.
#[test]
fn a_new_adapter_is_told_of_the_rows_that_come_in_after_it() {
    for flushed in [false, true] {
        let mut published = Published::new();
        show_rows(&mut published, 0..30, 0.0);
        if flushed {
            published.deliver();
            show_rows(&mut published, 0..30, 700.0);
        }
        published.change_adapter();
        published.deliver();
        for scrolled in [300.0, 500.0, 0.0] {
            show_rows(&mut published, 0..30, scrolled);
            published.deliver();
        }
    }
}

/// The row next to an edge is the next one shown: hiding rows brings in one
/// past them, which moved no more than they did.
#[test]
fn hiding_rows_at_an_edge_changes_which_past_it_is_in_reach() {
    let mut published = Published::new();
    show_rows(&mut published, 0..12, 25.0);
    published.deliver();
    for hidden in [true, false, true] {
        for index in [4, 5] {
            let id = published.id(FIRST_ROW + index);
            let mut row = row(index);
            row.config_mut().set_hidden(hidden);
            drop(published.owner.tree_mut().replace_over(id, row, &[]));
            published.deliver();
        }
    }
}

/// What a hidden group holds is hidden with it, so the row past the group is
/// next to the one before it, though a reader looks through a group that is
/// shown.
#[test]
fn the_rows_of_a_hidden_group_are_not_next_to_an_edge() {
    let mut published = Published::new();
    let tree = published.owner.tree_mut();
    let rows: Vec<SemanticsId> = (0..12).map(|index| tree.insert(row(index))).collect();
    let mut group = SemanticsNode::new().with_source_render_id(RenderId::new(3));
    group.set_rect(Rect::from_ltwh(0.0, 250.0, 300.0, 100.0));
    group.config_mut().set_hidden(true);
    let group = tree.insert_over(group, &rows[5..7]);
    let listed = [&rows[..5], &[group], &rows[7..]].concat();
    let over = tree.insert_over(list(0.0, 25.0), &listed);
    let root = tree.insert_over(node(ROOT, "page"), &[over]);
    tree.set_root(Some(root));
    published.deliver();
    // The row before the group is in the window, past its edge, and in it.
    for scrolled in [-60.0, 25.0, -60.0] {
        let tree = published.owner.tree_mut();
        drop(tree.replace_over(over, list(0.0, scrolled), &listed));
        published.deliver();
    }
}

/// An adapter that panics on an update has none of it: the retry tells of the
/// same rows, those whose reach is the adapter's own to judge among them.
#[test]
fn a_retry_tells_of_the_rows_the_failed_update_did() {
    let mut published = Published::new();
    show_rows(&mut published, 0..30, 0.0);
    published.deliver();

    // A row's height on: a row that was beyond the edge now touches it.
    show_rows(&mut published, 0..30, ROW_HEIGHT);
    published.refuses.set(true);
    let failure = flui_foundation::panic::catch(|| published.owner.flush());
    assert!(failure.is_err(), "the adapter refused the update");
    let refused: BTreeSet<NodeId> = published
        .received
        .borrow_mut()
        .drain(..)
        .flat_map(|update| update.nodes.into_iter().map(|(id, _)| id))
        .collect();
    published.refuses.set(false);

    published.owner.flush();
    let retried: BTreeSet<NodeId> = published
        .received
        .borrow()
        .iter()
        .flat_map(|update| update.nodes.iter().map(|&(id, _)| id))
        .collect();
    assert!(refused.len() > 1, "the list and rows at its edges");
    assert_eq!(retried, refused);
    published.deliver();
}

/// What a refused update would have told is not taken for told when the
/// content moved back before the retry.
#[test]
fn a_retry_after_the_content_moved_back_tells_nothing_of_where_it_was() {
    let mut published = Published::new();
    show_rows(&mut published, 0..30, 0.0);
    published.deliver();

    show_rows(&mut published, 0..30, 300.0);
    published.refuses.set(true);
    let failure = flui_foundation::panic::catch(|| published.owner.flush());
    assert!(failure.is_err(), "the adapter refused the update");
    published.received.borrow_mut().clear();
    published.refuses.set(false);

    for scrolled in [0.0, 300.0] {
        show_rows(&mut published, 0..30, scrolled);
        published.deliver();
    }
}

/// A hidden row a reader's focus is on is next to its neighbours until the
/// focus leaves it, which moves nothing.
#[test]
fn a_hidden_row_is_left_out_once_it_loses_the_focus() {
    let mut published = Published::new();
    show_rows(&mut published, 0..12, 25.0);
    published.deliver();
    let id = published.id(FIRST_ROW + 5);
    for focused in [true, false, true, false] {
        let mut row = row(5);
        row.config_mut().set_hidden(true);
        row.config_mut().set_focused(focused);
        drop(published.owner.tree_mut().replace_over(id, row, &[]));
        published.deliver();
    }
}

/// The edges of a list that scrolls across are its sides, for its last child
/// too, alone in the window past the end.
#[test]
fn a_list_scrolled_across_tells_of_the_children_at_its_sides() {
    let across =
        |rect: Rect<f64>| Rect::from_ltwh(rect.top(), rect.left(), rect.height(), rect.width());
    let list = |scrolled: f64| {
        let mut list = list(0.0, scrolled);
        list.set_origin(Offset::new(-scrolled, 0.0));
        list.set_rect(across(list.rect()));
        list
    };
    let mut published = Published::new();
    let tree = published.owner.tree_mut();
    let columns: Vec<SemanticsId> = (0..12)
        .map(|index| {
            let mut column = row(index);
            column.set_rect(across(column.rect()));
            tree.insert(column)
        })
        .collect();
    let over = tree.insert_over(list(0.0), &columns);
    let root = tree.insert_over(node(ROOT, "page"), &[over]);
    tree.set_root(Some(root));
    published.deliver();
    for scrolled in [30.0, 170.0, 400.0, 395.0, 0.0, 560.0, 0.0] {
        let tree = published.owner.tree_mut();
        drop(tree.replace_over(over, list(scrolled), &columns));
        let (_, whole) = published.deliver();
        assert!(!whole, "nothing was added");
    }
}

/// A row under a group in a group, which a reader looks through both, is next
/// to its neighbours in the list: one that moves away takes them out of reach.
#[test]
fn a_row_that_moves_under_nested_groups_changes_the_reach_of_the_next() {
    let mut published = Published::new();
    let tree = published.owner.tree_mut();
    let rows: Vec<SemanticsId> = (0..12).map(|index| tree.insert(row(index))).collect();
    let group = |render| {
        let mut group = SemanticsNode::new().with_source_render_id(RenderId::new(render));
        group.set_rect(Rect::from_ltwh(0.0, 0.0, 300.0, 600.0));
        group
    };
    let inner = tree.insert_over(group(3), &rows);
    let outer = tree.insert_over(group(4), &[inner]);
    let over = tree.insert_over(list(0.0, 25.0), &[outer]);
    let root = tree.insert_over(node(ROOT, "page"), &[over]);
    tree.set_root(Some(root));
    published.deliver();
    for top in [5_000.0, 200.0] {
        let mut moved = row(4);
        moved.set_rect(Rect::from_ltwh(0.0, top, 300.0, ROW_HEIGHT));
        drop(published.owner.tree_mut().replace_over(rows[4], moved, &[]));
        let (sent, _) = published.deliver();
        assert!(sent.contains(&"row 5".to_owned()), "{sent:?}");
    }
}

/// A row next to one that touches an edge may be in reach or not by the
/// adapter's own arithmetic, so it is told of with each update of its list.
#[test]
fn a_row_the_adapter_judges_for_itself_is_sent_each_time() {
    let mut published = Published::new();
    show_rows(&mut published, 0..12, ROW_HEIGHT);
    published.deliver();
    for (scrolled, touches) in [(ROW_HEIGHT, true), (ROW_HEIGHT + 5.0, false)] {
        for time in ["on its way", "at rest", "at rest still"] {
            show_rows(&mut published, 0..12, scrolled);
            let (sent, _) = published.deliver();
            // Row 5 touches the lower edge, next to row 4 in the window.
            assert!(
                touches == sent.contains(&"row 6".to_owned()) || time == "on its way",
                "{time} at {scrolled}: {sent:?}"
            );
        }
    }
}

/// A rect with one side that is not finite has no area for the adapter.
#[test]
fn a_rect_with_a_side_that_is_not_finite_has_no_area() {
    for side in 0..4 {
        let mut sides = [0.0, 0.0, 300.0, ROW_HEIGHT];
        sides[side] = f64::NAN;
        let [left, top, right, bottom] = sides;
        let mut published = Published::new();
        show_rows(&mut published, 0..1, 0.0);
        let id = published.id(FIRST_ROW);
        let mut row = row(0);
        row.set_rect(Rect::new(left, top, right, bottom));
        let identity = row.accessibility_id().expect("it has a source");
        drop(published.owner.tree_mut().replace_over(id, row, &[]));
        published.owner.flush();
        let bounds = published.received.borrow()[0]
            .nodes
            .iter()
            .find(|(id, _)| id.0 == identity.as_u64())
            .and_then(|(_, node)| node.bounds());
        assert_eq!(bounds, Some(accesskit::Rect::ZERO), "side {side}");
    }
}
