//! The reads of a whole semantics tree a snapshot returned: a node's children and every node
//! below the window, in tree order.

use flui_protocol::tree::ElementId;
use flui_semantics::SemanticsRole;
use flui_testing::scenario::tree::{children_of, nodes_below_window};
use flui_testing::scenario::{Tester, find};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{Column, Semantics, SizedBox};

/// A labelled leaf node, 20 logical pixels square.
fn leaf(label: &str) -> BoxedView {
    Semantics::new()
        .container(true)
        .label(label)
        .child(SizedBox::new(20.0, 20.0))
        .into_view()
        .boxed()
}

/// A group `id` around `children`.
fn group(id: &str, children: impl IntoView) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Group)
        .identifier(id)
        .child(children)
        .into_view()
        .boxed()
}

#[test]
fn the_tree_reads_name_a_nodes_children_and_every_node_below_the_window_in_order() {
    let mut t = Tester::mount(Column::new((
        group("outer", Column::new((leaf("a"), leaf("b")))),
        leaf("c"),
    )));
    let tree = t.snapshot();
    let outer = t.read(&find::id("outer"));

    let below: Vec<(Option<&str>, Option<&str>)> = nodes_below_window(&tree)
        .into_iter()
        .map(|node| (node.identifier.as_deref(), node.name.as_deref()))
        .collect();
    assert_eq!(
        below,
        [
            (Some("outer"), None),
            (None, Some("a")),
            (None, Some("b")),
            (None, Some("c")),
        ],
        "each node once, before its children, and no window root"
    );

    let children: Vec<Option<&str>> = children_of(&tree, outer.id)
        .expect("the group is a node of the tree")
        .iter()
        .map(|node| node.name.as_deref())
        .collect();
    assert_eq!(children, [Some("a"), Some("b")]);

    let leaf_a = t.read(&find::text("a"));
    assert_eq!(
        children_of(&tree, leaf_a.id).map(|below| below.len()),
        Some(0),
        "a node of the tree with no children has an empty list, not none"
    );
    assert_eq!(
        children_of(
            &tree,
            ElementId::from_u64(u64::MAX).expect("an element that never was")
        ),
        None,
        "an id no node of the tree has"
    );
    t.finish();
}
