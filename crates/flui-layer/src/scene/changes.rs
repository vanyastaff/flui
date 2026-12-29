//! What a patch changed above an entry: a node placed or republished on the way from it to the
//! root, or an effect replaced over it (ADR-0304 §4).
//!
//! An update of effects names the node whose content they stand in, as a new recording does, but
//! leaves every entry beside them where it was.

use super::content::{BoundaryContent, EntryIndex};
use super::footprint::PatchFacts;
use super::id::NodeKey;
use super::version::{Address, NodeRecord, VersionInner};

/// The effects a patch replaced in contents whose entries it kept, by the table key of the node
/// and by entry, ascending. Kept between patches for its room.
#[derive(Debug, Default)]
pub(super) struct ReplacedEffects(Vec<(u64, EntryIndex)>);

/// What a patch from `base` to `next` changed.
pub(super) struct Changes<'p> {
    base: &'p VersionInner,
    next: &'p VersionInner,
    pub(super) facts: &'p PatchFacts<'p>,
    replaced: &'p [(u64, EntryIndex)],
}

impl<'p> Changes<'p> {
    pub(super) fn new(
        base: &'p VersionInner,
        next: &'p VersionInner,
        facts: &'p PatchFacts<'p>,
        ReplacedEffects(replaced): &'p mut ReplacedEffects,
    ) -> Self {
        replaced.clear();
        for &node in facts.touched.as_slice() {
            if let Some((before, after)) = updated(base, next, node) {
                replaced.extend(
                    (before.changed_effects(after))
                        .map(|at| (node.table_key(), after.effect_scope(at).entry)),
                );
            }
        }
        replaced.sort_unstable();
        Self {
            base,
            next,
            facts,
            replaced,
        }
    }

    /// Whether the patch placed the node of `at`, recorded its content anew, or replaced the entry
    /// or an effect over it there. What stands above the node is not read.
    pub(super) fn at(&self, Address { node, entry }: Address) -> bool {
        if self.facts.placed.contains(node) {
            return true;
        }
        if !self.facts.touched.contains(node) {
            return false;
        }
        let Some((_, content)) = updated(self.base, self.next, node) else {
            return true;
        };
        let entries = content.entries();
        !self.replaced.is_empty()
            && std::iter::successors(Some(entry), |at| entries[at.get()].parent())
                .any(|at| self.replaced.binary_search(&(node.table_key(), at)).is_ok())
    }

    /// Whether the patch changed anything on the way from `at` to the top of `version`, one of the
    /// two.
    pub(super) fn above(&self, version: &VersionInner, at: Address) -> bool {
        std::iter::successors(Some(at), |at| version.slot_of(at.node)).any(|at| self.at(at))
    }
}

/// The contents of `node` before the patch and after it, where they hold the same entries.
fn updated<'p>(
    base: &'p VersionInner,
    next: &'p VersionInner,
    node: NodeKey,
) -> Option<(&'p BoundaryContent, &'p BoundaryContent)> {
    let content = |version: &'p VersionInner| version.record(node).map(NodeRecord::content);
    let (before, after) = (content(base)?, content(next)?);
    before.shares_stream(after).then_some((&**before, &**after))
}

/// Whether the patch did no more than replace effects that hold no leader, no follower and no
/// child boundary and are neither of the first two: no follower can have moved. Reads the replaced
/// effects and not the followers.
pub(super) fn replaced_beside_links(
    base: &VersionInner,
    next: &VersionInner,
    facts: &PatchFacts<'_>,
) -> bool {
    facts.placed.as_slice().is_empty()
        && facts.touched.as_slice().iter().all(|&node| {
            updated(base, next, node).is_some_and(|(before, after)| {
                before.shares_lists(after)
                    && before.changed_effects(after).all(|at| {
                        let effect = after.effect_scope(at);
                        !effect.holds_slot() && !after.holds_link(effect)
                    })
            })
        })
}
