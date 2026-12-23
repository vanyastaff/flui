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
