//! Dropping what the owner records about nodes that left the tree.
//!
//! Most records are sparse: a tree of thousands of nodes holds a handful of
//! repaint boundaries, poisoned nodes or children painted out of order. A
//! removal therefore costs each table the cheaper of two ways, a walk over the
//! table or one lookup for each removed node, so taking out a page does not
//! look every one of its nodes up in every table.

use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;

/// The buckets a hash table skips at once when it walks past empty ones.
const BUCKET_GROUP: usize = 16;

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
    // A table that was large once keeps its buckets, and a walk passes them all.
    let walk = records.len() + records.capacity() / BUCKET_GROUP;
    if walk <= removed.len() {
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
