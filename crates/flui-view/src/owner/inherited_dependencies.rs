//! Which element reads which inherited value: one ledger for both directions.
//!
//! A provider that changed asks who reads it, in the order they first did. An
//! element that builds again, or leaves, asks what it reads. A read is one
//! [`Edge`] on both lists, so the two answers cannot disagree and an edge leaves
//! both without a search. A page of a thousand texts puts thousands of edges on
//! the few providers above it and takes them all off when it goes, so no edge is
//! hashed: a list is entered by its element's slot, or by a lookup in the small
//! table of the providers something reads.
//!
//! A read is recorded with the fields it named. Those of a build stand until the
//! element's next build; those of a lifecycle hook stand until it leaves
//! (ADR-0074 §5.5).

use flui_foundation::{ElementId, PagedVec, SlotKey as _};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::context::DependentRecord;
use crate::view::FieldSet;

/// Where an edge stands in the ledger, or [`Self::END`], which ends a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EdgeAt(u32);

impl EdgeAt {
    const END: Self = Self(u32::MAX);

    /// # Panics
    ///
    /// Panics past `u32::MAX - 1` edges.
    fn new(position: usize) -> Self {
        let at = u32::try_from(position).map_or(Self::END, Self);
        assert!(
            at != Self::END,
            "BUG: a tree holds fewer than u32::MAX reads"
        );
        at
    }

    fn position(self) -> Option<usize> {
        (self != Self::END).then_some(self.0 as usize)
    }
}

/// What one element reads from one provider.
#[derive(Debug, Clone, Copy)]
struct Edge {
    /// `None` for the lookups of the element that found no provider: what they
    /// find depends on where the element stands.
    provider: Option<ElementId>,
    dependent: ElementId,
    /// The fields its latest build read.
    build: FieldSet,
    /// The fields a lifecycle hook read.
    lifecycle: FieldSet,
    /// The dependent's depth in the element tree, for the dirty heap.
    depth: u32,
    /// The dependent's next edge, or the next free place of a free one.
    next_of_dependent: EdgeAt,
    previous_of_provider: EdgeAt,
    next_of_provider: EdgeAt,
}

// A text reads three values: this times three is what a page keeps for each.
const _: () = assert!(size_of::<Edge>() <= 48);

impl Edge {
    fn fields(&self) -> FieldSet {
        self.build | self.lifecycle
    }
}

/// The ends of a provider's list, which is in the order its dependents came.
#[derive(Debug, Clone, Copy)]
struct ProviderEdges {
    first: EdgeAt,
    last: EdgeAt,
}

/// One dependent of a provider, as [`InheritedDependencies::dependent_at`] reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Dependent {
    pub(super) id: ElementId,
    pub(super) depth: usize,
    pub(super) fields: FieldSet,
    pub(super) next: EdgeAt,
}

/// The reads of one element tree.
#[derive(Debug)]
pub(crate) struct InheritedDependencies {
    edges: PagedVec<Edge>,
    /// The first free place of `edges`.
    free: EdgeAt,
    /// Each element's first edge, by its slot. The edge names the element, so a
    /// slot that another element took since is no answer for it (ADR-0313).
    of_dependent: PagedVec<EdgeAt>,
    /// Only the providers something reads.
    of_provider: FxHashMap<ElementId, ProviderEdges>,
    /// The deactivated elements that had read something: `did_change_dependencies`
    /// runs when one is activated again, wherever it then stands.
    inactive: FxHashSet<ElementId>,
}

impl Default for InheritedDependencies {
    fn default() -> Self {
        Self {
            edges: PagedVec::new(),
            free: EdgeAt::END,
            of_dependent: PagedVec::new(),
            of_provider: FxHashMap::default(),
            inactive: FxHashSet::default(),
        }
    }
}

impl InheritedDependencies {
    /// Record one read. The caller has checked that its provider is in the tree.
    ///
    /// A second read of the same provider adds its fields to the first and
    /// takes its depth, which a move of the element changes.
    pub(crate) fn record(&mut self, read: &DependentRecord) {
        let known = self
            .edges_of(read.dependent)
            .find(|&at| self.edges[at].provider == read.provider);
        let at = match known {
            Some(at) => at,
            None => self.add_edge(read.dependent, read.provider),
        };
        let edge = &mut self.edges[at];
        edge.depth = u32::try_from(read.depth).unwrap_or(u32::MAX);
        let fields = match read.provider {
            Some(_) => read.mask,
            None => FieldSet::ALL,
        };
        if read.lifecycle {
            edge.lifecycle |= fields;
        } else {
            edge.build |= fields;
        }
    }

    /// `dependent` built: the reads of its earlier build no longer count. Its new
    /// ones are recorded next, then [`Self::drop_unread`] ends what stayed unread.
    pub(crate) fn forget_build_reads(&mut self, dependent: ElementId) {
        let mut at = self.first_edge(dependent);
        while let Some(position) = at.position() {
            let edge = &mut self.edges[position];
            edge.build = FieldSet::NONE;
            at = edge.next_of_dependent;
        }
    }

    /// Drop the edges of `dependent` that name no field.
    pub(crate) fn drop_unread(&mut self, dependent: ElementId) {
        let mut before = EdgeAt::END;
        let mut at = self.first_edge(dependent);
        while let Some(position) = at.position() {
            let Edge {
                next_of_dependent, ..
            } = self.edges[position];
            if self.edges[position].fields().is_empty() {
                self.link_after(dependent, before, next_of_dependent);
                self.leave_provider(position);
                self.free_edge(position);
            } else {
                before = at;
            }
            at = next_of_dependent;
        }
    }

    /// Whether `dependent` looked an inherited value up, found or not: what it
    /// finds depends on what its ancestors publish.
    pub(crate) fn reads_inherited(&self, dependent: ElementId) -> bool {
        self.first_edge(dependent) != EdgeAt::END
    }

    /// `dependent` left the tree for now: no provider notifies it, and
    /// [`Self::activate`] answers that it had read something.
    pub(crate) fn deactivate(&mut self, dependent: ElementId) {
        if self.drop_edges_of(dependent) {
            self.inactive.insert(dependent);
        }
    }

    /// Whether `dependent`, active again, had read something before it was
    /// deactivated.
    pub(crate) fn activate(&mut self, dependent: ElementId) -> bool {
        self.inactive.remove(&dependent)
    }

    /// `dependent` left the tree for good.
    pub(crate) fn unmount(&mut self, dependent: ElementId) {
        self.inactive.remove(&dependent);
        self.drop_edges_of(dependent);
    }

    /// `provider` left the tree, or publishes no more: nothing reads it. Returns
    /// how many elements did.
    pub(crate) fn release_provider(&mut self, provider: ElementId) -> usize {
        let Some(ProviderEdges { first, .. }) = self.of_provider.remove(&provider) else {
            return 0;
        };
        let mut released = 0;
        let mut at = first;
        while let Some(position) = at.position() {
            let Edge {
                dependent,
                next_of_dependent,
                next_of_provider,
                ..
            } = self.edges[position];
            let before = self
                .edges_of(dependent)
                .take_while(|&other| other != position)
                .last()
                .map_or(EdgeAt::END, EdgeAt::new);
            self.link_after(dependent, before, next_of_dependent);
            self.free_edge(position);
            released += 1;
            at = next_of_provider;
        }
        released
    }

    /// The first dependent of `provider`, for [`Self::dependent_at`].
    pub(super) fn first_dependent(&self, provider: ElementId) -> EdgeAt {
        self.of_provider
            .get(&provider)
            .map_or(EdgeAt::END, |edges| edges.first)
    }

    /// The dependent at `at`, or `None` past the last one of its provider.
    pub(super) fn dependent_at(&self, at: EdgeAt) -> Option<Dependent> {
        let edge = &self.edges[at.position()?];
        Some(Dependent {
            id: edge.dependent,
            depth: edge.depth as usize,
            fields: edge.fields(),
            next: edge.next_of_provider,
        })
    }

    /// The dependents of `provider`, in the order they first read it.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn dependents_of(&self, provider: ElementId) -> impl Iterator<Item = ElementId> {
        let mut at = self.first_dependent(provider);
        std::iter::from_fn(move || {
            let dependent = self.dependent_at(at)?;
            at = dependent.next;
            Some(dependent.id)
        })
    }

    /// Give back the room the ledger grew beyond the edges it holds, and ask
    /// for none to do it: each edge past the count of those held moves into a
    /// free place before it. The order of no list changes.
    pub(super) fn release_room(&mut self) {
        let free = std::iter::successors(self.free.position(), |&place| {
            self.edges[place].next_of_dependent.position()
        });
        let held = self.edges.len() - free.count();
        for slot in 0..self.of_dependent.len() {
            let mut before = EdgeAt::END;
            let mut at = self.of_dependent[slot];
            while let Some(mut position) = at.position() {
                if position >= held {
                    let place = self.take_place_before(held);
                    self.move_edge(position, before, place);
                    position = place;
                }
                before = EdgeAt::new(position);
                at = self.edges[position].next_of_dependent;
            }
        }
        self.edges.truncate(held);
        self.free = EdgeAt::END;
        let read_up_to = self
            .of_dependent
            .iter()
            .rev()
            .position(|&first| first != EdgeAt::END)
            .map_or(0, |unread| self.of_dependent.len() - unread);
        self.of_dependent.truncate(read_up_to);

        self.edges.shrink_to_fit();
        self.of_dependent.shrink_to_fit();
        self.of_provider.shrink_to_fit();
        self.inactive.shrink_to_fit();
    }

    /// Take the next free place before `held` off the free list, and every one
    /// past it on the way.
    fn take_place_before(&mut self, held: usize) -> usize {
        loop {
            let place = self
                .free
                .position()
                .expect("BUG: as many places are free before `held` as edges stand past it");
            self.free = self.edges[place].next_of_dependent;
            if place < held {
                return place;
            }
        }
    }

    /// Move the edge at `from`, which follows `before` on the list of its
    /// dependent, to `place`, which no list names.
    fn move_edge(&mut self, from: usize, before: EdgeAt, place: usize) {
        let edge = self.edges[from];
        self.edges[place] = edge;
        let to = EdgeAt::new(place);
        self.link_after(edge.dependent, before, to);
        let Some(provider) = edge.provider else {
            return;
        };
        match edge.previous_of_provider.position() {
            Some(previous) => self.edges[previous].next_of_provider = to,
            None => self.ends_of(provider).first = to,
        }
        match edge.next_of_provider.position() {
            Some(next) => self.edges[next].previous_of_provider = to,
            None => self.ends_of(provider).last = to,
        }
    }

    /// The ends of the list of `provider`, which something reads.
    fn ends_of(&mut self, provider: ElementId) -> &mut ProviderEdges {
        self.of_provider
            .get_mut(&provider)
            .expect("BUG: a provider with an edge has a list")
    }

    /// The bytes the edges and the table of each element's first one hold, used
    /// or not.
    #[cfg(test)]
    pub(super) fn room_bytes(&self) -> usize {
        self.edges.capacity() * size_of::<Edge>()
            + self.of_dependent.capacity() * size_of::<EdgeAt>()
    }

    /// The first edge of `dependent`.
    fn first_edge(&self, dependent: ElementId) -> EdgeAt {
        self.of_dependent
            .get(dependent.slot())
            .copied()
            .filter(|at| {
                at.position()
                    .is_some_and(|position| self.edges[position].dependent == dependent)
            })
            .unwrap_or(EdgeAt::END)
    }

    /// The positions of the edges of `dependent`.
    fn edges_of(&self, dependent: ElementId) -> impl Iterator<Item = usize> {
        std::iter::successors(self.first_edge(dependent).position(), |&position| {
            self.edges[position].next_of_dependent.position()
        })
    }

    /// An edge that names no field yet, last on the list of `provider`.
    fn add_edge(&mut self, dependent: ElementId, provider: Option<ElementId>) -> usize {
        let slot = dependent.slot();
        while self.of_dependent.len() <= slot {
            self.of_dependent.push(EdgeAt::END);
        }
        // An element unmounts before its slot is given away.
        debug_assert!(
            self.of_dependent[slot]
                .position()
                .is_none_or(|first| self.edges[first].dependent == dependent),
            "the slot of {dependent:?} still holds the reads of another element",
        );
        let at = match self.free {
            EdgeAt::END => EdgeAt::new(self.edges.len()),
            free => free,
        };
        let mut previous = EdgeAt::END;
        if let Some(provider) = provider {
            self.of_provider
                .entry(provider)
                .and_modify(|ends| previous = std::mem::replace(&mut ends.last, at))
                .or_insert(ProviderEdges {
                    first: at,
                    last: at,
                });
        }
        let edge = Edge {
            provider,
            dependent,
            build: FieldSet::NONE,
            lifecycle: FieldSet::NONE,
            depth: 0,
            next_of_dependent: self.first_edge(dependent),
            previous_of_provider: previous,
            next_of_provider: EdgeAt::END,
        };
        let position = if let Some(position) = self.free.position() {
            self.free = self.edges[position].next_of_dependent;
            self.edges[position] = edge;
            position
        } else {
            self.edges.push(edge);
            self.edges.len() - 1
        };
        self.of_dependent[slot] = at;
        if let Some(previous) = previous.position() {
            self.edges[previous].next_of_provider = at;
        }
        position
    }

    /// Drop every edge of `dependent`; whether it had one.
    fn drop_edges_of(&mut self, dependent: ElementId) -> bool {
        let mut at = self.first_edge(dependent);
        if at == EdgeAt::END {
            return false;
        }
        self.of_dependent[dependent.slot()] = EdgeAt::END;
        while let Some(position) = at.position() {
            at = self.edges[position].next_of_dependent;
            self.leave_provider(position);
            self.free_edge(position);
        }
        true
    }

    /// Make `next` follow `before` on the list of `dependent`, or start it.
    fn link_after(&mut self, dependent: ElementId, before: EdgeAt, next: EdgeAt) {
        match before.position() {
            Some(before) => self.edges[before].next_of_dependent = next,
            None => self.of_dependent[dependent.slot()] = next,
        }
    }

    /// Take the edge at `position` off the list of its provider.
    fn leave_provider(&mut self, position: usize) {
        let Edge {
            provider,
            previous_of_provider: previous,
            next_of_provider: next,
            ..
        } = self.edges[position];
        let Some(provider) = provider else {
            return;
        };
        match (previous.position(), next.position()) {
            (Some(before), Some(after)) => {
                self.edges[before].next_of_provider = next;
                self.edges[after].previous_of_provider = previous;
            }
            (None, None) => {
                self.of_provider.remove(&provider);
            }
            (Some(before), None) => {
                self.edges[before].next_of_provider = EdgeAt::END;
                self.ends_of(provider).last = previous;
            }
            (None, Some(after)) => {
                self.edges[after].previous_of_provider = EdgeAt::END;
                self.ends_of(provider).first = next;
            }
        }
    }

    /// Give the place of an edge that is on no list to the next one.
    fn free_edge(&mut self, position: usize) {
        self.edges[position].next_of_dependent = self.free;
        self.free = EdgeAt::new(position);
    }
}

impl super::BuildOwner {
    /// The elements that read a value `provider` publishes, in the order they
    /// first did.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn inherited_dependents(&self, provider: ElementId) -> Vec<ElementId> {
        self.inherited_dependencies
            .dependents_of(provider)
            .collect()
    }

    /// After `id`'s build: if it published another set of types than the one
    /// its node's scope names (ADR-0322 §5), re-derive the scope there and
    /// down the subtree, and wake every descendant that read an inherited
    /// value, since the provider it resolves may have moved. A first build
    /// publishes before any child exists, so that one touches one node.
    pub(super) fn refresh_provided_scope(
        &mut self,
        tree: &mut crate::tree::ElementTree,
        id: ElementId,
    ) {
        let scope_stale = tree
            .get_mut(id)
            .is_some_and(|node| node.element_mut().take_provided_scope_stale());
        if !scope_stale {
            return;
        }
        for (descendant, depth) in tree.refresh_provided_scope(id, &self.child_manager_registry) {
            if self.inherited_dependencies.reads_inherited(descendant) {
                self.pending_dependency_changes.insert(descendant);
                self.schedule_build_for(descendant, depth, crate::RebuildReason::DependencyChange);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One read of the plain list the ledger is checked against.
    #[derive(Clone, Copy)]
    struct Read {
        provider: Option<ElementId>,
        dependent: ElementId,
        build: bool,
        lifecycle: bool,
    }

    /// A repeatable sequence of numbers.
    struct Sequence(u64);

    impl Sequence {
        /// The next number below `bound`.
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            usize::try_from(self.0 >> 33).expect("31 bits fit") % bound
        }
    }

    fn assert_agrees(ledger: &InheritedDependencies, reads: &[Read], step: usize) {
        let free = std::iter::successors(ledger.free.position(), |&position| {
            ledger.edges[position].next_of_dependent.position()
        });
        assert_eq!(
            ledger.edges.len(),
            reads.len() + free.count(),
            "step {step}: a place is read or free"
        );
        for raw in 1..=12 {
            let id = ElementId::new(raw);
            let dependents: Vec<_> = reads
                .iter()
                .filter(|read| read.provider == Some(id))
                .map(|read| read.dependent)
                .collect();
            assert_eq!(
                ledger.dependents_of(id).collect::<Vec<_>>(),
                dependents,
                "step {step}: who reads {id:?}"
            );
            assert_eq!(
                ledger.reads_inherited(id),
                reads.iter().any(|read| read.dependent == id),
                "step {step}: whether {id:?} reads"
            );
        }
    }

    /// The room `reads` need: a place each, and the first edge of every slot up to the last
    /// reader's.
    fn needed(reads: &[Read]) -> usize {
        let slots = reads.iter().map(|read| read.dependent.slot() + 1).max();
        reads.len() * size_of::<Edge>() + slots.unwrap_or(0) * size_of::<EdgeAt>()
    }

    /// The ledger answers as a plain list of the reads in the order they came does, after any
    /// sequence of builds, hooks, departures and memory notices, and a notice leaves it the room
    /// of the reads it holds.
    #[test]
    fn the_ledger_answers_as_a_list_of_the_reads_does() {
        let mut sequence = Sequence(1);
        let mut ledger = InheritedDependencies::default();
        let mut reads: Vec<Read> = Vec::new();
        let record = |ledger: &mut InheritedDependencies,
                      reads: &mut Vec<Read>,
                      dependent: ElementId,
                      provider: Option<ElementId>,
                      lifecycle: bool| {
            ledger.record(&DependentRecord {
                provider,
                dependent,
                depth: 1,
                mask: FieldSet::ALL,
                lifecycle,
            });
            let known = reads
                .iter()
                .position(|read| read.dependent == dependent && read.provider == provider);
            let at = known.unwrap_or_else(|| {
                reads.push(Read {
                    provider,
                    dependent,
                    build: false,
                    lifecycle: false,
                });
                reads.len() - 1
            });
            reads[at].lifecycle |= lifecycle;
            reads[at].build |= !lifecycle;
        };
        for step in 0..5_000 {
            // Four providers above eight dependents.
            let provider = ElementId::new(1 + sequence.below(4));
            let dependent = ElementId::new(5 + sequence.below(8));
            match sequence.below(10) {
                0 => {
                    let released = ledger.release_provider(provider);
                    let held = reads.len();
                    reads.retain(|read| read.provider != Some(provider));
                    assert_eq!(released, held - reads.len(), "step {step}");
                }
                1 => {
                    ledger.unmount(dependent);
                    reads.retain(|read| read.dependent != dependent);
                    assert!(!ledger.activate(dependent), "step {step}: it left for good");
                }
                2 => {
                    ledger.deactivate(dependent);
                    let had_read = reads.iter().any(|read| read.dependent == dependent);
                    reads.retain(|read| read.dependent != dependent);
                    assert_eq!(ledger.activate(dependent), had_read, "step {step}");
                }
                3 => record(&mut ledger, &mut reads, dependent, Some(provider), true),
                _ => {
                    ledger.forget_build_reads(dependent);
                    for read in reads.iter_mut().filter(|read| read.dependent == dependent) {
                        read.build = false;
                    }
                    for _ in 0..sequence.below(5) {
                        let read = match sequence.below(5) {
                            0 => None,
                            above => Some(ElementId::new(above)),
                        };
                        record(&mut ledger, &mut reads, dependent, read, false);
                    }
                    ledger.drop_unread(dependent);
                    reads.retain(|read| read.build || read.lifecycle);
                }
            }
            assert_agrees(&ledger, &reads, step);
            if sequence.below(8) == 0 {
                ledger.release_room();
                assert_eq!(ledger.room_bytes(), needed(&reads), "step {step}");
                assert_agrees(&ledger, &reads, step);
            }
        }
    }
}
