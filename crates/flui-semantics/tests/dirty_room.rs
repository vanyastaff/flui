//! What marking a few nodes dirty and clean again asks of the heap.

use flui_foundation::testing::heap::HeapCounts;
use flui_semantics::{SemanticsNode, SemanticsTree};

/// A frame that changes one node marks it and cleans it again; once the
/// tree has done that, the next frame reuses the dirty set's room.
#[test]
fn marking_a_node_dirty_and_clean_again_reuses_the_dirty_set() {
    let mut tree = SemanticsTree::new();
    let ids: Vec<_> = (0..4).map(|_| tree.insert(SemanticsNode::new())).collect();
    tree.mark_all_clean();
    tree.mark_dirty(ids[1]);
    tree.mark_all_clean();

    let (counts, ()) = HeapCounts::during(|| {
        tree.mark_dirty(ids[2]);
        tree.mark_all_clean();
    });

    assert_eq!(counts, HeapCounts::default(), "{counts:?}");
    assert!(!tree.has_dirty_nodes());
}

/// A full republish grows the dirty set to every node; cleaning it lets
/// that room go instead of keeping it for the tree's life, so the next mark
/// starts a set of its own.
#[test]
fn a_dirty_set_grown_by_a_full_republish_is_let_go() {
    let mut tree = SemanticsTree::new();
    let ids: Vec<_> = (0..1_000)
        .map(|_| tree.insert(SemanticsNode::new()))
        .collect();
    tree.mark_all_dirty();
    tree.mark_all_clean();

    let (counts, ()) = HeapCounts::during(|| tree.mark_dirty(ids[0]));

    assert_eq!(counts.allocations, 1, "{counts:?}");
    tree.mark_all_clean();
    assert!(!tree.has_dirty_nodes());
}
