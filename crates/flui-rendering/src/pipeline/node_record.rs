//! The nodes of one pipeline that read one presentation input: the text context
//! (ADR-0416 §3) or the device pixel ratio (ADR-0425 §5).
//!
//! A walk notes a node when a context it lends reads the input for that node, and
//! the pipeline marks the noted nodes for layout when the input changes. A render
//! object needs no code for this: reading through its context is the opt-in.

use std::cell::RefCell;
use std::fmt;

use flui_foundation::RenderId;
use rustc_hash::FxHashSet;

/// The nodes of one pipeline that read one input.
///
/// Owned by the pipeline, since render ids are per pipeline; one `insert` per
/// read. A removed node's id is never reused (ids are generational), so
/// [`Self::prune`] drops the dead ones once they outnumber the live tree:
/// without it an app whose input never changes would keep the id of every
/// node that ever read it.
#[derive(Default)]
pub(crate) struct NodeRecord(RefCell<FxHashSet<RenderId>>);

/// The record size below which [`NodeRecord::prune`] never walks it.
const PRUNE_FLOOR: usize = 64;

impl NodeRecord {
    pub(crate) fn note(&self, node: RenderId) {
        self.0.borrow_mut().insert(node);
    }

    /// Every recorded node, leaving the record empty.
    pub(crate) fn take(&self) -> FxHashSet<RenderId> {
        std::mem::take(&mut *self.0.borrow_mut())
    }

    /// Every recorded node, leaving the record as it is.
    pub(crate) fn nodes(&self) -> Vec<RenderId> {
        self.0.borrow().iter().copied().collect()
    }

    /// Drops every recorded node `is_live` rejects, once the record holds
    /// more than twice `live_nodes` (and more than a small floor).
    ///
    /// Amortized: a walk halves the record at least, so the next one waits
    /// until as many ids were added again. The record stays within twice the
    /// live tree plus what one frame reads.
    pub(crate) fn prune(&self, live_nodes: usize, is_live: impl Fn(RenderId) -> bool) {
        let mut set = self.0.borrow_mut();
        if set.len() > PRUNE_FLOOR.max(live_nodes.saturating_mul(2)) {
            set.retain(|id| is_live(*id));
        }
    }

    /// How many nodes are recorded.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.0.borrow().len()
    }
}

impl fmt::Debug for NodeRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NodeRecord")
            .field(&self.0.try_borrow().map(|set| set.len()).ok())
            .finish()
    }
}
