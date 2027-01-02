//! Which of the leaders somebody watches a new version may draw elsewhere (ADR-0304 §7).
//!
//! Where a leader is drawn is read over its chain: the nodes from the one that publishes it up
//! to the root, their placements, and the effects over it in their contents. A frame changes a
//! few of them, and most watched leaders stand under none. [`WatchedLeaders`] keeps the nodes
//! that stand over a watched leader in the version last read, each with the entries of its
//! content that lead to one, and walks down from what a new version changes: a node placed
//! elsewhere, an effect replaced, an entry painted under other effects. A leader under nothing
//! of the kind is not visited.

use std::collections::hash_map::Entry;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};

use super::content::{BoundaryContent, EntryIndex};
use super::geometry::Geometry;
use super::id::{NodeKey, SceneVersionId};
use super::version::{Address, LinkUsers, NodeRecord, SceneVersion, VersionInner};
use crate::link::LayerLink;

/// The leaders somebody watches, and which of them each new version may draw elsewhere
/// ([`Self::moved`]).
#[derive(Debug, Default)]
pub struct WatchedLeaders {
    leaders: Leaders,
    /// Every node that stands over a leader [`Place::Under`] one.
    nodes: FxHashMap<NodeKey, Over>,
    /// The leaders [`Place::ReadEachTime`].
    each_time: FxHashSet<LayerLink>,
    /// The version the places are of; `None` where there is none, or its reading did not end.
    read: Option<SceneVersionId>,
    /// The nodes whose leaders are yet to be marked, kept for its room.
    walk: Vec<NodeKey>,
}

/// The watched leaders, and those of them the next version may draw elsewhere or that were
/// not read yet.
#[derive(Debug, Default)]
struct Leaders {
    /// Where the version last read has each.
    watched: FxHashMap<LayerLink, Place>,
    moved: FxHashSet<LayerLink>,
}

/// Where the version last read has a watched leader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// No node publishes it.
    Nowhere,
    /// At this entry, which the root reaches through no follower: the nodes and effects over
    /// it tell where it is drawn.
    Under(Address),
    /// Where more than what stands over it tells: several nodes publish it, the root does not
    /// reach it, or it is drawn where a follower of another leader is.
    ReadEachTime,
}

/// Inline sorted `(EntryIndex, WatchedPathEntry)` map for one node on the way to watched leaders.
/// Most nodes stand over one or two watched leaders, so holding two entries inline avoids the
/// 208-byte `BTreeMap` root allocation per ancestor node.
type WatchedHolds = SmallVec<[(EntryIndex, WatchedPathEntry); 2]>;

/// A node over a watched leader.
#[derive(Debug)]
struct Over {
    /// The slot that names it in its parent's content; `None` for the root.
    slot: Option<Address>,
    /// What its content holds on the way to a watched leader, sorted ascending by entry.
    holds: WatchedHolds,
}

impl Over {
    #[inline]
    fn insert(&mut self, entry: EntryIndex, item: WatchedPathEntry) {
        match self.holds.binary_search_by_key(&entry, |&(e, _)| e) {
            Ok(idx) => self.holds[idx].1 = item,
            Err(idx) => self.holds.insert(idx, (entry, item)),
        }
    }

    #[inline]
    fn remove_if_eq(&mut self, entry: EntryIndex, item: WatchedPathEntry) {
        if let Ok(idx) = self.holds.binary_search_by_key(&entry, |&(e, _)| e)
            && self.holds[idx].1 == item
        {
            self.holds.remove(idx);
        }
    }
}

/// What an entry on the way to a watched leader is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatchedPathEntry {
    /// The leader.
    Leader(LayerLink),
    /// The slot of a node over one.
    Child(NodeKey),
}

impl WatchedLeaders {
    /// Watches the leader publishing `link`, whether one does yet or not. The next
    /// [`Self::moved`] names it.
    pub fn watch(&mut self, link: LayerLink) {
        if let Entry::Vacant(entry) = self.leaders.watched.entry(link) {
            entry.insert(Place::Nowhere);
            self.leaders.moved.insert(link);
        }
    }

    /// Watches the leader publishing `link` no more.
    pub fn unwatch(&mut self, link: LayerLink) {
        if let Some(place) = self.leaders.watched.remove(&link) {
            self.leaders.moved.remove(&link);
            self.leave(link, place);
            if self.leaders.watched.is_empty() {
                self.leaders.watched = FxHashMap::default();
                self.leaders.moved = FxHashSet::default();
                self.each_time = FxHashSet::default();
            } else if self.leaders.watched.capacity() > 4 * self.leaders.watched.len() {
                self.leaders.watched.shrink_to_fit();
            }
        }
    }

    /// The watched leaders `after` may draw elsewhere than `before`, the version last given
    /// here as `after`, or at another size or under another clip: each one once, in no order.
    /// What [`SceneVersion::leader_placement`], [`leader_origin`](SceneVersion::leader_origin)
    /// and [`leader`](SceneVersion::leader) answer for the others is the same in both.
    ///
    /// Without `before`, or with another version than the last, it is every one of them. So a
    /// caller that did not come to read what a call named gives the version before it once more.
    pub fn moved(
        &mut self,
        before: Option<&SceneVersion>,
        after: &SceneVersion,
    ) -> impl Iterator<Item = LayerLink> {
        // Put back once `after` is read to the end: a panic on the way leaves the places of
        // neither version, and the next call reads them all.
        let read = self.read.take();
        let last = before.filter(|before| {
            read == Some(before.id())
                && before.id().lineage() == after.id().lineage()
                && before.inner().root == after.inner().root
        });
        match last {
            Some(before) => self.compare(before.inner(), after.inner()),
            None => self.forget_places(),
        }
        let moved = std::mem::take(&mut self.leaders.moved);
        for &link in &moved {
            let Some(stands) = self.leaders.watched.get_mut(&link) else {
                continue;
            };
            let place = Place::of(link, after.inner());
            let left = std::mem::replace(stands, place);
            if left != place {
                self.leave(link, left);
                self.enter(link, place, after.inner());
            }
        }
        self.leaders.moved = moved;
        self.read = Some(after.id());
        self.leaders.moved.drain()
    }

    /// Marks what may be drawn elsewhere in `after` than in `before`, and keeps the entries of
    /// what stands where it did.
    fn compare(&mut self, before: &VersionInner, after: &VersionInner) {
        if self.leaders.watched.is_empty() {
            return;
        }
        for &link in &self.each_time {
            self.leaders.mark(link);
        }
        before.links.changes(&after.links, &mut |id, was, is| {
            let published_there_still = match (leaders_of(was), leaders_of(is)) {
                // What stands over it there tells: its node's content is another.
                ([was], [is]) => was.node == is.node,
                (was, is) => was == is,
            };
            if !published_there_still && let Some(link) = LayerLink::from_id(id) {
                self.leaders.mark(link);
            }
        });
        if !self.nodes.is_empty() {
            before.nodes.changes(&after.nodes, &mut |_, was, is| {
                if let Some(was) = was {
                    self.node_changed(was, is, after);
                }
            });
        }
    }

    /// Marks the leaders the node `was`, which `after` has as `is`, may draw elsewhere.
    fn node_changed(&mut self, was: &NodeRecord, is: Option<&NodeRecord>, after: &VersionInner) {
        let node = was.key();
        let Some(over) = self.nodes.get(&node) else {
            return;
        };
        let Some(is) = is.filter(|is| is.is(node) && is.parent() == was.parent()) else {
            // Its subtree stands elsewhere or nowhere, and with it every node of it kept here.
            self.uproot(node);
            return;
        };
        let (old, new) = (was.content(), is.content());
        let moved = is.placement() != was.placement();
        if moved {
            self.walk.push(node);
        } else if Arc::ptr_eq(old, new) {
            return;
        } else if old.shares_stream(new) {
            let mut end = 0;
            for at in old.changed_effects(new) {
                let effect = old.effect_scope(at);
                if effect.entry.get() >= end {
                    end = effect.end();
                    let start = over.holds.partition_point(|&(e, _)| e < effect.entry);
                    for &(_, held) in over.holds[start..]
                        .iter()
                        .take_while(|&&(e, _)| e.get() < end)
                    {
                        held.mark(&mut self.leaders, &mut self.walk);
                    }
                }
            }
        } else {
            for &(entry, held) in &over.holds {
                if !(held.entry_in(node, new, after))
                    .is_some_and(|to| same_way(old, entry, new, to))
                {
                    held.mark(&mut self.leaders, &mut self.walk);
                }
            }
        }
        self.mark_walked();
        if !old.shares_stream(new) {
            self.follow_entries(node, new, after);
        }
    }

    /// Gives what `node` holds the entries `content`, its stream in `after`, has it at. What it
    /// holds no more goes: that is marked, or its own change takes it out of the tree.
    fn follow_entries(&mut self, node: NodeKey, content: &BoundaryContent, after: &VersionInner) {
        let Some(over) = self.nodes.get_mut(&node) else {
            return;
        };
        let to = |watched_path_entry: WatchedPathEntry| {
            watched_path_entry.entry_in(node, content, after)
        };
        if over
            .holds
            .iter()
            .all(|&(at, watched_path_entry)| to(watched_path_entry) == Some(at))
        {
            return;
        }
        let mut holds = std::mem::take(&mut over.holds);
        let mut write = 0;
        for idx in 0..holds.len() {
            let watched_path_entry = holds[idx].1;
            if let Some(new_entry) = to(watched_path_entry) {
                holds[write] = (new_entry, watched_path_entry);
                write += 1;
            }
        }
        holds.truncate(write);
        holds.sort_unstable_by_key(|&(entry, _)| entry);
        for &(entry, held) in &holds {
            let at = Address { node, entry };
            match held {
                WatchedPathEntry::Leader(link) => {
                    if let Some(place) = self.leaders.watched.get_mut(&link) {
                        *place = Place::Under(at);
                    }
                }
                WatchedPathEntry::Child(child) => {
                    if let Some(child) = self.nodes.get_mut(&child) {
                        child.slot = Some(at);
                    }
                }
            }
        }
        if let Some(over) = self.nodes.get_mut(&node) {
            over.holds = holds;
        }
    }

    /// Marks every leader, each standing nowhere until it is read.
    fn forget_places(&mut self) {
        self.nodes.clear();
        self.each_time.clear();
        self.walk.clear();
        let Leaders { watched, moved } = &mut self.leaders;
        for place in watched.values_mut() {
            *place = Place::Nowhere;
        }
        moved.extend(watched.keys());
    }

    /// Marks the leaders under each node of the walk.
    fn mark_walked(&mut self) {
        while let Some(node) = self.walk.pop() {
            let Some(over) = self.nodes.get(&node) else {
                continue;
            };
            for &(_, watched_path_entry) in &over.holds {
                watched_path_entry.mark(&mut self.leaders, &mut self.walk);
            }
        }
    }

    /// Takes `node` and every node under it out of the tree, their leaders marked and standing
    /// nowhere.
    fn uproot(&mut self, node: NodeKey) {
        let slot = self.nodes.get(&node).and_then(|over| over.slot);
        self.walk.push(node);
        while let Some(node) = self.walk.pop() {
            let Some(over) = self.nodes.remove(&node) else {
                continue;
            };
            for (_, watched_path_entry) in over.holds {
                watched_path_entry.mark(&mut self.leaders, &mut self.walk);
                if let WatchedPathEntry::Leader(link) = watched_path_entry
                    && let Some(place) = self.leaders.watched.get_mut(&link)
                {
                    *place = Place::Nowhere;
                }
            }
        }
        if let Some(slot) = slot {
            self.let_go(slot, WatchedPathEntry::Child(node));
        }
    }

    /// Puts the leader publishing `link` where `version` has it.
    fn enter(&mut self, link: LayerLink, place: Place, version: &VersionInner) {
        let (mut at, mut watched_path_entry) = match place {
            Place::Nowhere => return,
            Place::ReadEachTime => {
                self.each_time.insert(link);
                return;
            }
            Place::Under(at) => (at, WatchedPathEntry::Leader(link)),
        };
        loop {
            let entry = match self.nodes.entry(at.node) {
                Entry::Occupied(over) => {
                    over.into_mut().insert(at.entry, watched_path_entry);
                    return;
                }
                Entry::Vacant(entry) => entry,
            };
            let slot = version.slot_of(at.node);
            entry.insert(Over {
                slot,
                holds: smallvec![(at.entry, watched_path_entry)],
            });
            let Some(slot) = slot else {
                return;
            };
            watched_path_entry = WatchedPathEntry::Child(at.node);
            at = slot;
        }
    }

    /// Takes the leader publishing `link` from `place`.
    fn leave(&mut self, link: LayerLink, place: Place) {
        match place {
            Place::Nowhere => {}
            Place::ReadEachTime => {
                self.each_time.remove(&link);
            }
            Place::Under(at) => self.let_go(at, WatchedPathEntry::Leader(link)),
        }
    }

    /// Takes `watched_path_entry` from the node that held it at `at`, and drops the node where no
    /// watched leader stands under it any more, and each node over it that is left so.
    fn let_go(&mut self, mut at: Address, mut watched_path_entry: WatchedPathEntry) {
        while let Entry::Occupied(mut entry) = self.nodes.entry(at.node) {
            let over = entry.get_mut();
            // Another may be at the entry since: the node's content was painted again.
            over.remove_if_eq(at.entry, watched_path_entry);
            if !over.holds.is_empty() {
                break;
            }
            let Some(slot) = entry.remove().slot else {
                break;
            };
            watched_path_entry = WatchedPathEntry::Child(at.node);
            at = slot;
        }
        if self.nodes.is_empty() {
            self.nodes = FxHashMap::default();
        } else if self.nodes.capacity() > 4 * self.nodes.len() {
            self.nodes.shrink_to_fit();
        }
    }
}

impl Leaders {
    /// Marks the leader publishing `link`, if somebody watches it.
    fn mark(&mut self, link: LayerLink) {
        if self.watched.contains_key(&link) {
            self.moved.insert(link);
        }
    }
}

impl WatchedPathEntry {
    /// Marks the leader, or puts the node in `walk`.
    fn mark(self, leaders: &mut Leaders, walk: &mut Vec<NodeKey>) {
        match self {
            Self::Leader(link) => leaders.mark(link),
            Self::Child(node) => walk.push(node),
        }
    }

    /// The entry `content`, that of `node` in `version`, has it at.
    fn entry_in(
        self,
        node: NodeKey,
        content: &BoundaryContent,
        version: &VersionInner,
    ) -> Option<EntryIndex> {
        match self {
            Self::Leader(link) => match leaders_of(version.links.get(link.id())) {
                [at] if at.node == node => Some(at.entry),
                _ => None,
            },
            Self::Child(child) => content.slot_entry(child),
        }
    }
}

impl Place {
    /// Where `version` has the leader publishing `link`.
    fn of(link: LayerLink, version: &VersionInner) -> Self {
        match leaders_of(version.links.get(link.id())) {
            [] => Self::Nowhere,
            &[at] if Geometry::shown(version).stands_by_its_chain(at) => Self::Under(at),
            _ => Self::ReadEachTime,
        }
    }
}

/// The entries that publish a link with `users`.
fn leaders_of(users: Option<&LinkUsers>) -> &[Address] {
    users.map_or_default(|users| &users.leaders[..])
}

/// Whether the effects over the entry `at` of `old`, its own included, are those over the
/// entry `to` of `new`.
fn same_way(old: &BoundaryContent, at: EntryIndex, new: &BoundaryContent, to: EntryIndex) -> bool {
    let (mut at, mut to) = (at, to);
    loop {
        let alike = match (old.effect_layer(at), new.effect_layer(to)) {
            (Some(was), Some(is)) => was.same_effect(is),
            (None, None) => true,
            _ => false,
        };
        if !alike {
            return false;
        }
        match (
            old.entries()[at.get()].parent(),
            new.entries()[to.get()].parent(),
        ) {
            (Some(over), Some(over_new)) => (at, to) = (over, over_new),
            (over, over_new) => return over == over_new,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_index_niche_and_over_sorted_holds_preserve_order_and_bounds() {
        let zero = EntryIndex::try_from(0).expect("0 fits");
        let five = EntryIndex::try_from(5).expect("5 fits");
        assert_eq!(zero.get(), 0);
        assert_eq!(five.get(), 5);
        assert_eq!(format!("{zero:?}"), "EntryIndex(0)");
        assert!(zero < five);
        assert_eq!(
            five.moved_up_past(&[EntryIndex::at(1), EntryIndex::at(3)])
                .get(),
            3
        );
        assert!(EntryIndex::try_from(u32::MAX as usize).is_err());

        let gen1 = flui_foundation::generation::Generation::try_from(std::num::NonZeroU32::MIN)
            .expect("generation 1");
        let child_a = NodeKey::new(1, gen1);
        let child_b = NodeKey::new(2, gen1);
        let mut over = Over {
            slot: None,
            holds: smallvec![],
        };
        over.insert(EntryIndex::at(9), WatchedPathEntry::Child(child_b));
        over.insert(EntryIndex::at(2), WatchedPathEntry::Child(child_a));
        assert!(!over.holds.spilled());
        assert_eq!(over.holds[0].0.get(), 2);
        assert_eq!(over.holds[1].0.get(), 9);

        // Removing with a non-matching entry leaves the slot intact.
        over.remove_if_eq(EntryIndex::at(2), WatchedPathEntry::Child(child_b));
        assert_eq!(over.holds.len(), 2);
        over.remove_if_eq(EntryIndex::at(2), WatchedPathEntry::Child(child_a));
        assert_eq!(over.holds.len(), 1);
        assert_eq!(over.holds[0].0.get(), 9);
    }
}
