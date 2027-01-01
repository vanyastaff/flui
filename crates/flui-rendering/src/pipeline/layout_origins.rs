//! The nodes the layouts of the next batch were asked for.
//!
//! The layout queue holds the relayout boundary each mark ended at. This holds where each began, so
//! that the batch can lay out from there and stop where a size stays
//! ([`PipelineOwner::lay_out_from_origins`](super::owner::PipelineOwner)).

use flui_foundation::{RenderId, SlotSet};
use smallvec::SmallVec;

/// The most nodes listed. Past it the batch lays out its boundaries whole, as it does for a page of
/// changes: the search for a size that stays costs a climb from each.
pub(super) const MOST_ORIGINS: usize = 16;

/// Every node that asked for a layout since the last batch was taken, or nothing where they are
/// too many or one of the asks did not come through a mark.
#[derive(Debug, Default)]
pub(super) struct LayoutOrigins {
    ids: SmallVec<[RenderId; MOST_ORIGINS]>,
    /// The batch holds a layout `ids` does not tell of.
    is_incomplete: bool,
}

impl LayoutOrigins {
    pub(super) fn push(&mut self, id: RenderId) {
        if self.is_incomplete || self.ids.contains(&id) {
            return;
        }
        if self.ids.len() == MOST_ORIGINS {
            self.give_up();
        } else {
            self.ids.push(id);
        }
    }

    /// The batch now holds a layout that began at no listed node.
    pub(super) fn give_up(&mut self) {
        self.ids.clear();
        self.is_incomplete = true;
    }

    /// Nodes leave the tree, and with an origin goes the way up from it.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        if self.ids.iter().any(|&id| removed.contains(id)) {
            self.give_up();
        }
    }

    /// All of them, none where some are not known. Empties the list for the next batch.
    pub(super) fn take(&mut self) -> SmallVec<[RenderId; MOST_ORIGINS]> {
        self.is_incomplete = false;
        std::mem::take(&mut self.ids)
    }
}
