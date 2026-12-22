//! What an adapter holds after content moved or a list changed its rows
//! (ADR-0483 §§1, 6, 7): each update is applied to an `accesskit_consumer`
//! tree, as every adapter applies it, and compared with a whole publication of
//! the same tree.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use accesskit::NodeId;
use accesskit_consumer::{
    FilterResult, NodeRef, Tree, TreeChangeHandler, common_filter_with_root_exception as filter,
};
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{RenderId, SemanticsId};
use flui_semantics::{
    AccessibilityNodeId, SemanticsAnchor, SemanticsNode, SemanticsOwner, SemanticsRelation,
    SemanticsRole, TreeUpdate,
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
    adapter: Option<(Tree, Registered)>,
    /// Every node the adapter holds, as it was sent.
    held: FxHashMap<NodeId, accesskit::Node>,
}

impl Published {
    fn new() -> Self {
        let received: Rc<RefCell<Vec<TreeUpdate>>> = Rc::default();
        let sink = Rc::clone(&received);
        Self {
            owner: SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
                sink.borrow_mut().push(update.clone());
            })),
            received,
            adapter: None,
            held: FxHashMap::default(),
        }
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
            match &mut self.adapter {
                Some((tree, registered)) => tree.update_and_process_changes(update, registered),
                None => {
                    let tree = Tree::new(update, true);
                    let mut registered = Registered::default();
                    registered.add_subtree(&tree.state().root());
                    self.adapter = Some((tree, registered));
                }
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

/// A child listed after it was published as nobody's is not held by the
/// adapter, so the update that lists it carries the whole tree.
#[test]
fn a_child_attached_after_it_was_clean_reaches_the_adapter() {
    let mut published = Published::new();
    show_rows(&mut published, 0..2, 0.0);
    let loose = published.owner.insert(node(90, "loose"));
    published.deliver();

    let list = published.id(LIST);
    published.owner.add_child(list, loose);
    let (sent, _) = published.deliver();
    assert!(sent.contains(&"loose".to_owned()), "{sent:?}");
}
