//! The followers a patch cannot have moved, found without resolving them (ADR-0304 §4).
//!
//! A follower stands where the chain above it and its leader's chain put it. A patch that changes
//! nothing on either leaves it where it was, though it names the node both stand in. The chains of a scene share most of their nodes, so each
//! node found unchanged is kept for the followers after it: a patch climbs from each such node once,
//! and reads for each follower only the effects over it in its own content.

use flui_foundation::SlotSet;

use super::changes::Changes;
use super::content::BoundaryContent;
use super::id::NodeKey;
use super::version::{Address, NodeRecord, VersionInner};
use crate::layer::Layer;

/// The working sets of [`UnmovedCheck`], kept between patches.
#[derive(Debug, Default)]
pub(super) struct UnmovedScratch {
    /// The nodes the patch left where they were, with what stands over them, under no follower.
    still: SlotSet<NodeKey>,
    /// The nodes of the chain being read.
    chain: Vec<NodeKey>,
}

/// Tells the followers of `next` that `changes` cannot have moved.
pub(super) struct UnmovedCheck<'p> {
    base: &'p VersionInner,
    next: &'p VersionInner,
    changes: &'p Changes<'p>,
    scratch: &'p mut UnmovedScratch,
}

impl<'p> UnmovedCheck<'p> {
    pub(super) fn new(
        base: &'p VersionInner,
        next: &'p VersionInner,
        changes: &'p Changes<'p>,
        scratch: &'p mut UnmovedScratch,
    ) -> Self {
        scratch.still.clear();
        Self {
            base,
            next,
            changes,
            scratch,
        }
    }

    /// Whether the follower at `at` stands in `next` where it stood in the base, hidden or shown as
    /// it was. `false` may be wrong: a follower under another one or beside a second leader of its
    /// link, one whose leader is under a follower, and one the root does not reach, itself or its
    /// leader, are not told apart from a moved one.
    pub(super) fn holds(&mut self, at: Address) -> bool {
        let content = self.next.record(at.node).map(NodeRecord::content);
        let Some(Layer::Follower(follower)) =
            content.and_then(|content| content.effect_layer(at.entry))
        else {
            return false;
        };
        if !self.stands(at) {
            return false;
        }
        let link = follower.link().id();
        let leaders = |version: &'p VersionInner| {
            version
                .links
                .get(link)
                .map_or(&[][..], |users| users.leaders.as_slice())
        };
        let now = leaders(self.next);
        leaders(self.base) == now
            && match *now {
                [] => true,
                [leader] => self.stands(leader),
                _ => false,
            }
    }

    /// Whether the patch left `at` and all on the way from it to the root, and `at` stands under no
    /// follower.
    fn stands(&mut self, at: Address) -> bool {
        let UnmovedScratch { still, chain } = &mut *self.scratch;
        chain.clear();
        let mut at = Some(at);
        while let Some(Address { node, entry }) = at {
            let Some(record) = self.next.record(node) else {
                return false;
            };
            if self.changes.at(Address { node, entry })
                || under_follower(record.content(), entry.get())
            {
                return false;
            }
            if still.contains(node) {
                break;
            }
            chain.push(node);
            at = self.next.slot_of(node);
            if at.is_none() && node != self.next.root {
                return false;
            }
        }
        for node in chain.drain(..) {
            still.insert(node);
        }
        true
    }
}

/// Whether the entry at `position` of `content` sits under a follower.
fn under_follower(content: &BoundaryContent, position: usize) -> bool {
    let entries = content.entries();
    std::iter::successors(entries[position].parent(), |effect| {
        entries[effect.get()].parent()
    })
    .any(|effect| matches!(content.effect_layer(effect), Some(Layer::Follower(_))))
}
