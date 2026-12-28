//! Dropping what the owner records about nodes that left the tree.
//!
//! Most records are sparse: a tree of thousands of nodes holds a handful of
//! repaint boundaries, poisoned nodes or children painted out of order. A
//! removal therefore costs each table the cheaper of two ways, a walk over the
//! table or one lookup for each removed node, so taking out a page does not
//! look every one of its nodes up in every table.

use flui_foundation::{RenderId, SlotSet};
use rustc_hash::{FxHashMap, FxHashSet};

/// The buckets a hash table skips at once when it walks past empty ones.
const BUCKET_GROUP: usize = 16;

/// Whether a walk over a table of `len` entries costs no more than a lookup for each of
/// `removed`. A table that was large once keeps its buckets, and a walk passes them all.
fn walk_costs_less(len: usize, capacity: usize, removed: &SlotSet<RenderId>) -> bool {
    len + capacity / BUCKET_GROUP <= removed.len()
}

/// Takes the `removed` nodes out of `nodes`.
pub(super) fn evict_nodes(nodes: &mut FxHashSet<RenderId>, removed: &SlotSet<RenderId>) {
    if nodes.is_empty() {
        return;
    }
    if walk_costs_less(nodes.len(), nodes.capacity(), removed) {
        nodes.retain(|id| !removed.contains(*id));
    } else {
        for id in removed.as_slice() {
            nodes.remove(id);
        }
    }
}

/// Takes the `removed` nodes out of `members`.
pub(super) fn evict_members(members: &mut SlotSet<RenderId>, removed: &SlotSet<RenderId>) {
    if removed.len() < members.len() {
        for &id in removed.as_slice() {
            members.remove(id);
        }
        return;
    }
    let mut at = 0;
    while let Some(&id) = members.as_slice().get(at) {
        if removed.contains(id) {
            // The last member takes its place, and is looked at next.
            members.remove(id);
        } else {
            at += 1;
        }
    }
}

/// Takes the records of the `removed` nodes out of `records` and hands each
/// to `dropped`, in no particular order.
pub(super) fn evict_records<R>(
    records: &mut FxHashMap<RenderId, R>,
    removed: &SlotSet<RenderId>,
    mut dropped: impl FnMut(RenderId, R),
) {
    if records.is_empty() {
        return;
    }
    if walk_costs_less(records.len(), records.capacity(), removed) {
        for (id, record) in records.extract_if(|id, _| removed.contains(*id)) {
            dropped(id, record);
        }
    } else {
        for &id in removed.as_slice() {
            if let Some(record) = records.remove(&id) {
                dropped(id, record);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table loses the removed nodes and keeps the others whether fewer nodes leave than it
    /// holds, so each is looked up, or more, so the table is walked.
    #[test]
    fn a_table_loses_the_removed_nodes_and_no_other_by_either_way() {
        let held = || (1..=100).map(RenderId::new);
        for removed in [90..=93, 90..=1_000] {
            let leaves = |id: &RenderId| removed.clone().map(RenderId::new).any(|gone| gone == *id);
            let gone: SlotSet<RenderId> = removed.clone().map(RenderId::new).collect();
            let stay: Vec<_> = held().filter(|id| !leaves(id)).collect();

            let mut nodes: FxHashSet<_> = held().collect();
            evict_nodes(&mut nodes, &gone);
            let mut kept: Vec<_> = nodes.into_iter().collect();
            kept.sort_unstable();
            assert_eq!(kept, stay, "the nodes, {removed:?} leave");

            let mut records: FxHashMap<_, _> = held().map(|id| (id, id)).collect();
            let mut dropped = Vec::new();
            evict_records(&mut records, &gone, |id, record| {
                assert_eq!(id, record);
                dropped.push(id);
            });
            dropped.sort_unstable();
            assert_eq!(dropped, held().filter(leaves).collect::<Vec<_>>());
            let mut kept: Vec<_> = records.into_keys().collect();
            kept.sort_unstable();
            assert_eq!(kept, stay, "the records, {removed:?} leave");
        }
    }
}
