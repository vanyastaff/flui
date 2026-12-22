//! Replacing a tree around the nodes it keeps (ADR-0483 §2): whatever nodes the
//! caller names, the tree keeps one root, one parent for each node, and no
//! cycle.

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SemanticsId};
use flui_semantics::{SemanticsNode, SemanticsTree};

fn node(render: usize) -> SemanticsNode {
    SemanticsNode::new().with_source_render_id(RenderId::new(render))
}

/// The root over `a`, over `b`, over `c`, and `d` under the root as well.
struct Chain {
    tree: SemanticsTree,
    root: SemanticsId,
    a: SemanticsId,
    b: SemanticsId,
    c: SemanticsId,
    d: SemanticsId,
}

impl Chain {
    fn new() -> Self {
        let mut tree = SemanticsTree::new();
        let c = tree.insert(node(4));
        let b = tree.insert_over(node(3), &[c]);
        let a = tree.insert_over(node(2), &[b]);
        let d = tree.insert(node(5));
        let root = tree.insert_over(node(1), &[a, d]);
        tree.set_root(Some(root));
        Self {
            tree,
            root,
            a,
            b,
            c,
            d,
        }
    }
}

/// Each node's parent lists it, once, and nothing else does.
#[track_caller]
fn assert_linked(tree: &SemanticsTree) {
    for (id, node) in tree.iter() {
        let listing: Vec<SemanticsId> = tree
            .iter()
            .flat_map(|(over, above)| above.children().iter().map(move |&child| (over, child)))
            .filter(|&(_, child)| child == id)
            .map(|(over, _)| over)
            .collect();
        assert_eq!(listing, Vec::from_iter(node.parent()), "{id:?}");
    }
}

#[test]
fn a_kept_root_stays_with_all_below_it() {
    let Chain { mut tree, root, .. } = Chain::new();
    assert!(tree.take_all_but(&[root]).is_empty());
    assert_eq!(tree.root(), None, "until it is put somewhere");
    assert_eq!(tree.len(), 5);
    assert_linked(&tree);
}

#[test]
fn a_kept_node_below_another_stays_there() {
    let Chain {
        mut tree, a, c, d, ..
    } = Chain::new();
    let taken = tree.take_all_but(&[a, c, d]);
    assert_eq!(taken.len(), 1, "the root alone");
    assert_eq!((tree.parent(a), tree.parent(d)), (None, None));
    assert_linked(&tree);

    let root = tree.insert_over(node(1), &[d, a]);
    tree.set_root(Some(root));
    assert_linked(&tree);
}

#[test]
fn a_kept_node_outside_what_is_taken_stays_where_it_is() {
    let Chain {
        mut tree,
        root,
        a,
        b,
        d,
        ..
    } = Chain::new();
    let taken = tree.take_below(a, &[d]);
    assert_eq!(taken.len(), 2);
    assert_eq!(tree.parent(d), Some(root));
    assert!(!tree.contains(b));
}

#[test]
fn a_node_is_not_put_over_what_it_lies_below() {
    let below: [fn(&Chain) -> SemanticsId; 4] = [
        |chain| chain.root,
        |chain| chain.a,
        |chain| chain.b,
        |chain| chain.c,
    ];
    for over in below {
        let mut chain = Chain::new();
        let over = over(&chain);
        let Chain { tree, root, .. } = &mut chain;
        assert!(tree.replace_over(over, node(9), &[*root]).is_some());
        assert_eq!(tree.get(over).expect("it is live").children(), []);
        assert_eq!(tree.parent(*root), None);
        assert_linked(tree);
    }
}

#[test]
fn a_replaced_node_lets_go_of_the_children_it_is_not_given() {
    let Chain {
        mut tree, a, b, d, ..
    } = Chain::new();
    // Neither has been taken from its parent: one stays, the other is refused.
    assert!(tree.replace_over(a, node(9), &[b, d]).is_some());
    assert_eq!(tree.get(a).expect("it is live").children(), [b]);
    assert_linked(&tree);
}

#[test]
fn an_origin_that_is_not_finite_is_the_parents() {
    let Chain { mut tree, a, b, .. } = Chain::new();
    tree.set_origin(b, Offset::new(3.0, 4.0));
    for origin in [Offset::new(f64::NAN, 1.0), Offset::INFINITE] {
        tree.set_origin(a, origin);
        assert_eq!(tree.window_origin(b), Offset::new(3.0, 4.0));
    }
}

#[test]
fn a_replaced_node_is_found_by_its_own_identity() {
    let Chain { mut tree, a, b, .. } = Chain::new();
    let find = |tree: &SemanticsTree, render: usize| {
        tree.find_by_accessibility_id(RenderId::new(render).into())
    };
    assert!(tree.replace_over(a, node(9), &[]).is_some());
    assert_eq!((find(&tree, 9), find(&tree, 2)), (Some(a), None));
    assert!(tree.replace_over(b, node(3), &[]).is_some());
    assert_eq!(find(&tree, 3), Some(b));
}

#[test]
fn a_tree_that_keeps_nothing_is_empty() {
    let Chain { mut tree, .. } = Chain::new();
    assert_eq!(tree.take_all_but(&[]).len(), 5);
    assert_eq!((tree.root(), tree.len()), (None, 0));
    assert_eq!(tree.find_by_accessibility_id(RenderId::new(1).into()), None);
}
