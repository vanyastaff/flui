//! Thin re-export of the canonical headless harness shared by every
//! widget-layer test suite.
//!
//! Historically this file was a hand-maintained copy of `flui-widgets`'
//! harness, and the copies drifted: this crate's pointer dispatch kept
//! reusing `PointerId::PRIMARY` for every contact after the canonical
//! harness moved to a fresh pointer id per Down (production-faithful — a
//! platform never recycles an id into a still-tracked gesture). The harness
//! now lives once in [`flui_testing::widgets`], so mount ordering, contact
//! identity, and virtual-clock policy are shared instead of forked. Note the
//! dispatch consequences: a contact Move/Up requires a preceding Down, and a
//! contactless hover is `dispatch_pointer_hover`, not `dispatch_pointer_move`.

pub use flui_testing::widgets::*;

/// Runs every `(name, scenario)` row of a table-driven test. Every row runs,
/// and the failure report names each row that failed.
pub fn run_cases(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                })
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            failures.push(format!("case `{name}` failed: {message}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The children of the node `id` in `tree`, as a read of the whole tree reports them; `None`
/// when no node of the tree is `id`. A located node carries no children, so a test that says a
/// node holds its label alone reads them here.
pub fn children_of(
    tree: &flui_protocol::tree::Tree,
    id: flui_protocol::tree::ElementId,
) -> Option<&[flui_protocol::tree::Node]> {
    fn search(
        nodes: &[flui_protocol::tree::Node],
        id: flui_protocol::tree::ElementId,
    ) -> Option<&[flui_protocol::tree::Node]> {
        nodes.iter().find_map(|node| {
            if node.id == id {
                Some(node.children.as_slice())
            } else {
                search(&node.children, id)
            }
        })
    }
    search(&tree.roots, id)
}

/// Every node of `tree` other than a window's root, in tree order (each node before its
/// children).
pub fn nodes_below_window(tree: &flui_protocol::tree::Tree) -> Vec<&flui_protocol::tree::Node> {
    fn walk<'a>(
        nodes: &'a [flui_protocol::tree::Node],
        out: &mut Vec<&'a flui_protocol::tree::Node>,
    ) {
        for node in nodes {
            if node.role != flui_protocol::wire::Role::Window {
                out.push(node);
            }
            walk(&node.children, out);
        }
    }
    let mut out = Vec::new();
    walk(&tree.roots, &mut out);
    out
}
