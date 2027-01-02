//! Who reads what: one ledger of edges for every source a reactive read names (ADR-0549 §1).
//!
//! A source is a signal, a model, or an element that publishes to its subtree, and it stands at
//! the index of its graph slot. A read is one [`Edge`] on two lists: its source's readers, in the
//! order each first read it, and its reader's edges. Every list is entered by a slot, a source's
//! or an element's, and none by a hash.
//!
//! A write marks its source and wakes nobody: the drain's fan-out walks each marked source once
//! before its next pop ([`Ledger::fan_out`]). `Source::marks` and `Edge::seen` tell a reader
//! that read before a mark from one that read after it, inside the window from a source's first
//! mark to its fan-out; outside it both are zero.
//!
//! A build half has one reader ([`Ledger::begin`], [`Ledger::end`]). A read is an edge from the
//! read on: it finds the edge of its reader and source, or adds it, and the end of the half only
//! drops what the build no longer reads. `edge_snapshots` holds what each edge the half read held
//! before, so a half that unwound gives it back.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::read_scope::FieldSet;
use flui_foundation::{ElementId, PagedVec, RebuildReason, RebuildReasons, SlotKey as _};

/// The value of a signal or a model: lent shared to a read and alone to a write.
pub(super) type SourceValue = Rc<RefCell<dyn Any>>;

/// Where an edge stands in the ledger, or [`Self::END`], which ends a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EdgeAt(u32);

impl EdgeAt {
    pub(super) const END: Self = Self(u32::MAX);

    /// # Panics
    ///
    /// Past `u32::MAX - 1` edges.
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

/// The source an edge names: the index of its slot, or one of three marks no slot carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceAt(u32);

impl SourceAt {
    /// A lookup that found no provider: on its reader's list alone.
    pub(super) const ABSENT: Self = Self(u32::MAX - 2);
    /// An edge whose source was released: a tombstone its reader frees when it passes it.
    pub(super) const RELEASED: Self = Self(u32::MAX - 1);
    /// A free place, and the end of an owner's list of sources.
    pub(super) const FREE: Self = Self(u32::MAX);

    /// The source at slot `index`.
    pub(super) const fn new(index: u32) -> Self {
        Self(index)
    }

    /// The slot of a source, `None` for the three marks.
    fn index(self) -> Option<usize> {
        (self.0 < Self::ABSENT.0).then_some(self.0 as usize)
    }
}

/// Whether an edge's latest build, and whether a lifecycle hook, looked a publishing element up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Lookups(u8);

impl Lookups {
    const BUILD: u8 = 1;
    const LIFECYCLE: u8 = 2;

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    fn set(&mut self, bit: u8, on: bool) {
        if on {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }
}

/// Per-source computed-graph status bits stored inside [`Source`]'s tail padding (`+0 B`).
const COMPUTED_NOT_CURRENT: u8 = 1 << 0;
const COMPUTED_PENDING_WAKE: u8 = 1 << 1;
const HAS_COMPUTED_READERS: u8 = 1 << 2;

/// A signal, a model, or an element that publishes to its subtree.
struct Source {
    /// `None` for a publishing element, whose values are its element's, and for a free slot.
    value: Option<SourceValue>,
    owner: Option<ElementId>,
    /// The fields some read names. It gains a field at the read, is made exact by a fan-out of
    /// this source, and is emptied when its last reader leaves: between those it may name a
    /// field nobody reads any more, never miss one.
    read: FieldSet,
    /// The fields marked since its last fan-out.
    dirty: FieldSet,
    /// Its readers, in the order each first read it.
    first: EdgeAt,
    last: EdgeAt,
    readers: u32,
    /// The marks it took since its last fan-out. Saturates.
    marks: u32,
    /// The edge the latest read of this source found or added, or the one a walk of its
    /// reader's list set: a guess, accepted only when the edge there names the reader and this
    /// source.
    hint: EdgeAt,
    /// Whether the dirty list holds this slot. A release leaves it set.
    listed: bool,
    /// Whether the slot holds a source.
    live: bool,
    /// Fast computed-graph flags (`COMPUTED_NOT_CURRENT`, `COMPUTED_PENDING_WAKE`,
    /// `HAS_COMPUTED_READERS`) eliminating hash probes on plain signals and heap allocations in
    /// `pending_reasons`.
    computed_flags: u8,
}

const _: () = assert!(size_of::<Source>() <= 64);

impl Source {
    const FREE: Self = Self {
        value: None,
        owner: None,
        read: FieldSet::NONE,
        dirty: FieldSet::NONE,
        first: EdgeAt::END,
        last: EdgeAt::END,
        readers: 0,
        marks: 0,
        hint: EdgeAt::END,
        listed: false,
        live: false,
        computed_flags: 0,
    };
}

/// What one reader reads from one source.
#[derive(Debug, Clone, Copy)]
struct Edge {
    /// [`SourceAt::ABSENT`] for a lookup that found no provider, [`SourceAt::RELEASED`] for an
    /// edge whose source was released, [`SourceAt::FREE`] for a free place.
    source: SourceAt,
    /// The source's `marks` when the reader's latest build half first read it.
    seen: u32,
    reader: ElementId,
    /// The fields its latest build read.
    build: FieldSet,
    /// The fields a lifecycle hook read.
    lifecycle: FieldSet,
    /// The reader's next edge, or the next free place of a free one.
    next_of_reader: EdgeAt,
    previous_of_source: EdgeAt,
    next_of_source: EdgeAt,
    /// For a lookup of a publishing element, found or not: whether the latest build, and whether
    /// a lifecycle hook, looked it up, whatever fields each then asked for. Empty for a signal
    /// or a model.
    looked: Lookups,
    /// Whether the build of the half in progress read it. [`Ledger::edge_snapshots`] then holds
    /// what it held before.
    in_half: bool,
}

const _: () = assert!(size_of::<Edge>() <= 48);

impl Edge {
    fn fields(&self) -> FieldSet {
        self.build | self.lifecycle
    }

    /// Whether the edge stands for anything but its build: a field or a lookup of a hook.
    fn keeps_older_read(&self) -> bool {
        !self.lifecycle.is_empty() || self.looked.has(Lookups::LIFECYCLE)
    }
}

/// The build half in progress. The ledger holds at most one.
#[derive(Debug, Clone, Copy)]
struct Half {
    reader: ElementId,
    /// The edge the last read found or added.
    found: EdgeAt,
    /// The edge after the last one a first read of this half found: where a build that reads
    /// what its last build read, in that order, finds its next edge.
    cursor: EdgeAt,
    /// The reader's edge of the lookups that found no provider, once a read or the walk met it.
    absent: EdgeAt,
    /// `Some` once the half walked the reader's list: its last edge, where a new one is added.
    last: Option<EdgeAt>,
    /// Whether some edge was first read in this half away from `cursor`: the completed end then
    /// links the reader's list again.
    relink: bool,
    /// Whether the reader had no edge when the half began, as in the first build of an element.
    /// Every edge it holds is then one this half added, in the order of its reads: nothing was
    /// held before for `edge_snapshots` to keep, and the end has nothing to drop, give back or
    /// link.
    first: bool,
}

/// What an edge held before the build of the half in progress first read it.
#[derive(Debug, Clone, Copy)]
struct EdgeSnapshot {
    edge: EdgeAt,
    build: FieldSet,
    seen: u32,
    looked: bool,
}

const _: () = assert!(size_of::<EdgeSnapshot>() <= 24);

/// What a mark left pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkOutcome {
    /// No read names a written field: nothing is pending.
    Unread,
    /// The source is on the dirty list. `fresh`: this mark put its slot there.
    Pending { fresh: bool },
}

/// Who reads, as the edge's entry recorded it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadBy {
    /// A build's read: a signal or a model through `read`, or a lookup.
    Build { lookup: bool },
    /// A lifecycle hook's lookup.
    Hook,
}

/// An element's two lists: its edges as a reader, and the sources it owns.
#[derive(Debug, Clone, Copy)]
struct ElementLists {
    first_edge: EdgeAt,
    first_source: SourceAt,
}

impl ElementLists {
    const EMPTY: Self = Self {
        first_edge: EdgeAt::END,
        first_source: SourceAt::FREE,
    };
}

/// The reads of one reactive graph: its sources, their edges, and what a build half holds.
pub(super) struct Ledger {
    sources: Vec<Source>,
    /// Beside each source slot: the previous and the next source of its owner.
    owned: Vec<[SourceAt; 2]>,
    /// In pages of 256, so the empty room is less than a page and growing copies no edge.
    edges: PagedVec<Edge>,
    /// The first free place of `edges`, the others linked through `next_of_reader`.
    free: EdgeAt,
    /// By element slot: its first edge and its first owned source. The edge names its reader and
    /// the source its owner, so a slot another element took since is no answer (ADR-0313).
    elements: Vec<ElementLists>,
    /// The sources marked since the last fan-out, in the order first marked.
    dirty: Vec<SourceAt>,
    /// Inline for the few sources most readers name, so that the first rebuild of a graph, which is
    /// its first half that needs it, asks nothing of the heap.
    edge_snapshots: smallvec::SmallVec<[EdgeSnapshot; 8]>,
    half: Option<Half>,
    /// The walks of a reader's list that set hints, and the relinks of one, counted for the unit
    /// tests that hold a build in the order of its last to neither.
    #[cfg(test)]
    walks: usize,
    #[cfg(test)]
    relinks: usize,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            owned: Vec::new(),
            edges: PagedVec::new(),
            free: EdgeAt::END,
            elements: Vec::new(),
            dirty: Vec::new(),
            edge_snapshots: smallvec::SmallVec::new(),
            half: None,
            #[cfg(test)]
            walks: 0,
            #[cfg(test)]
            relinks: 0,
        }
    }
}

impl Ledger {
    // ---------------------------------------------------------------- sources

    /// Puts a source in slot `index`, which holds none: the next slot, or a free one.
    ///
    /// A slot a released source left on the dirty list stays there, and the fan-out serves the
    /// new source if it is marked by then.
    pub(super) fn mint(
        &mut self,
        index: u32,
        value: Option<SourceValue>,
        owner: Option<ElementId>,
    ) {
        let at = index as usize;
        if at == self.sources.len() {
            self.sources.push(Source::FREE);
            self.owned.push([SourceAt::FREE; 2]);
        }
        let source = &mut self.sources[at];
        debug_assert!(!source.live, "BUG: a source is minted into a free slot");
        let listed = source.listed;
        *source = Source {
            value,
            owner,
            listed,
            live: true,
            ..Source::FREE
        };
        if let Some(owner) = owner {
            self.link_owned(owner, SourceAt::new(index));
        }
    }

    /// Whether slot `index` holds a computed value whose state is not `Current`.
    #[inline]
    pub(super) fn is_computed_not_current(&self, index: u32) -> bool {
        self.sources
            .get(index as usize)
            .is_some_and(|s| s.live && (s.computed_flags & COMPUTED_NOT_CURRENT) != 0)
    }

    /// Sets whether slot `index` holds a computed value whose state is not `Current`.
    #[inline]
    pub(super) fn set_computed_not_current(&mut self, index: u32, not_current: bool) {
        if let Some(source) = self.sources.get_mut(index as usize).filter(|s| s.live) {
            if not_current {
                source.computed_flags |= COMPUTED_NOT_CURRENT;
            } else {
                source.computed_flags &= !COMPUTED_NOT_CURRENT;
            }
        }
    }

    /// Sets whether slot `index` holds a listed computed value waiting to settle on the next
    /// fan-out.
    #[inline]
    pub(super) fn set_computed_pending_wake(&mut self, index: u32, pending: bool) {
        if let Some(source) = self.sources.get_mut(index as usize).filter(|s| s.live) {
            if pending {
                source.computed_flags |= COMPUTED_PENDING_WAKE;
            } else {
                source.computed_flags &= !COMPUTED_PENDING_WAKE;
            }
        }
    }

    /// Whether any computed value currently depends on the source at `index`.
    #[inline]
    pub(super) fn has_computed_readers(&self, index: u32) -> bool {
        self.sources
            .get(index as usize)
            .is_some_and(|s| s.live && (s.computed_flags & HAS_COMPUTED_READERS) != 0)
    }

    /// Sets whether any computed value currently depends on the source at `index`.
    #[inline]
    pub(super) fn set_has_computed_readers(&mut self, index: u32, has: bool) {
        if let Some(source) = self.sources.get_mut(index as usize).filter(|s| s.live) {
            if has {
                source.computed_flags |= HAS_COMPUTED_READERS;
            } else {
                source.computed_flags &= !HAS_COMPUTED_READERS;
            }
        }
    }

    /// Whether slot `index` holds a source.
    pub(super) fn is_live(&self, index: u32) -> bool {
        self.sources
            .get(index as usize)
            .is_some_and(|source| source.live)
    }

    /// The value of the source at `index`, if it holds one.
    pub(super) fn value(&self, index: u32) -> Option<&SourceValue> {
        self.sources
            .get(index as usize)
            .filter(|source| source.live)
            .and_then(|source| source.value.as_ref())
    }

    /// Puts `value` in place of what the source at `index` holds, which the caller drops outside
    /// the graph borrow.
    pub(super) fn replace_value(&mut self, index: u32, value: SourceValue) -> Option<SourceValue> {
        self.sources
            .get_mut(index as usize)
            .filter(|source| source.live)
            .and_then(|source| source.value.replace(value))
    }

    /// The owner of the source at `index`.
    pub(super) fn owner(&self, index: u32) -> Option<ElementId> {
        self.sources
            .get(index as usize)
            .filter(|source| source.live)
            .and_then(|source| source.owner)
    }

    /// How many readers hold an edge to the source at `index`, whatever field each reads.
    pub(super) fn readers(&self, index: u32) -> usize {
        self.sources
            .get(index as usize)
            .filter(|source| source.live)
            .map_or(0, |source| source.readers as usize)
    }

    /// The readers of the source at `index`, in the order each first read it.
    pub(super) fn readers_of(&self, index: u32) -> Vec<ElementId> {
        let Some(source) = self.sources.get(index as usize).filter(|s| s.live) else {
            return Vec::new();
        };
        let mut readers = Vec::with_capacity(source.readers as usize);
        let mut at = source.first;
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            readers.push(edge.reader);
            at = edge.next_of_source;
        }
        readers
    }

    /// Releases the source at `index`: each of its edges becomes a tombstone, one store an
    /// edge, and the slot is cleared, all but `listed`. Returns its value.
    pub(super) fn release(&mut self, index: u32) -> Option<SourceValue> {
        let at = index as usize;
        let source = self.sources.get_mut(at).filter(|s| s.live)?;
        let mut edge = source.first;
        let owner = source.owner;
        let listed = source.listed;
        let value = source.value.take();
        *source = Source {
            listed,
            ..Source::FREE
        };
        while let Some(position) = edge.position() {
            let tombstone = &mut self.edges[position];
            tombstone.source = SourceAt::RELEASED;
            edge = tombstone.next_of_source;
        }
        if let Some(owner) = owner {
            self.unlink_owned(owner, SourceAt::new(index));
        }
        value
    }

    /// The live sources `owner` owns, first minted first.
    pub(super) fn owned_by(&self, owner: ElementId) -> smallvec::SmallVec<[u32; 4]> {
        let mut owned = smallvec::SmallVec::new();
        let mut at = self.first_owned(owner);
        while let Some(index) = at.index() {
            owned.push(u32::try_from(index).expect("BUG: a source slot fits u32"));
            at = self.owned[index][1];
        }
        // The list holds the newest first.
        owned.reverse();
        owned
    }

    /// Whether `owner` owns a source, which most elements do not.
    pub(super) fn owns_any(&self, owner: ElementId) -> bool {
        self.first_owned(owner) != SourceAt::FREE
    }

    /// The source `owner` publishes through: its one owned source with no value.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn published_by(&self, owner: ElementId) -> Option<u32> {
        let mut at = self.first_owned(owner);
        while let Some(index) = at.index() {
            if self.sources[index].value.is_none() {
                return Some(u32::try_from(index).expect("BUG: a source slot fits u32"));
            }
            at = self.owned[index][1];
        }
        None
    }

    fn first_owned(&self, owner: ElementId) -> SourceAt {
        self.elements
            .get(owner.slot())
            .map(|lists| lists.first_source)
            .filter(|at| {
                at.index().is_some_and(|index| {
                    let source = &self.sources[index];
                    source.live && source.owner == Some(owner)
                })
            })
            .unwrap_or(SourceAt::FREE)
    }

    fn lists_mut(&mut self, element: ElementId) -> &mut ElementLists {
        let slot = element.slot();
        if self.elements.len() <= slot {
            self.elements.resize(slot + 1, ElementLists::EMPTY);
        }
        &mut self.elements[slot]
    }

    /// Puts `source` first on the list of what `owner` owns.
    fn link_owned(&mut self, owner: ElementId, source: SourceAt) {
        let head = self.first_owned(owner);
        let index = source.index().expect("BUG: an owned source has a slot");
        self.owned[index] = [SourceAt::FREE, head];
        if let Some(head) = head.index() {
            self.owned[head][0] = source;
        }
        self.lists_mut(owner).first_source = source;
    }

    /// Takes `source` off the list of what `owner` owns. Called before the source's own fields
    /// are cleared would make no difference: the list is read by its links alone.
    fn unlink_owned(&mut self, owner: ElementId, source: SourceAt) {
        let index = source.index().expect("BUG: an owned source has a slot");
        let [previous, next] = std::mem::replace(&mut self.owned[index], [SourceAt::FREE; 2]);
        if let Some(next) = next.index() {
            self.owned[next][0] = previous;
        }
        match previous.index() {
            Some(previous) => self.owned[previous][1] = next,
            None => {
                if let Some(lists) = self.elements.get_mut(owner.slot())
                    && lists.first_source == source
                {
                    lists.first_source = next;
                }
            }
        }
    }

    // ----------------------------------------------------------------- halves

    /// Opens the build half of `reader`. Returns whether a half was found open, which it ends
    /// first as one that unwound.
    #[inline]
    pub(super) fn begin(&mut self, reader: ElementId) -> bool {
        let found_open = self.end_left_open();
        let cursor = self.first_edge(reader);
        self.half = Some(Half {
            reader,
            found: EdgeAt::END,
            cursor,
            absent: EdgeAt::END,
            last: (cursor == EdgeAt::END).then_some(EdgeAt::END),
            relink: false,
            first: cursor == EdgeAt::END,
        });
        found_open
    }

    /// Ends a half that was left open as one that unwound; whether there was one.
    #[inline]
    fn end_left_open(&mut self) -> bool {
        let open = self.half.is_some();
        if open {
            self.end(false);
        }
        open
    }

    /// Ends the half in progress, if any.
    ///
    /// Completed: one walk of the reader's list keeps what the build read, drops what it no
    /// longer reads and frees the tombstones, and links the list again in the order of the reads
    /// when a first read was away from the cursor. Unwound: each edge the half read gets back
    /// what it held, added to what the build wrote; nothing is reset and nothing dropped. The
    /// half of a reader that had no edge ends with the edges it added, completed or not.
    #[inline]
    pub(super) fn end(&mut self, completed: bool) {
        let Some(half) = self.half.take() else {
            return;
        };
        if half.first {
            return;
        }
        self.end_reads(half, completed);
    }

    #[inline(never)]
    fn end_reads(&mut self, half: Half, completed: bool) {
        if completed {
            self.end_completed(half);
        } else {
            for edge_snapshot in &self.edge_snapshots {
                let Some(position) = edge_snapshot.edge.position() else {
                    continue;
                };
                let edge = &mut self.edges[position];
                if !edge.in_half {
                    continue;
                }
                edge.in_half = false;
                edge.build |= edge_snapshot.build;
                if edge_snapshot.looked {
                    edge.looked.set(Lookups::BUILD, true);
                }
                if !edge_snapshot.build.is_empty() || edge_snapshot.looked {
                    edge.seen = edge_snapshot.seen;
                }
            }
        }
        self.edge_snapshots.clear();
    }

    fn end_completed(&mut self, half: Half) {
        let reader = half.reader;
        // The edges that stay in list order: all of them, or with a relink those the build did
        // not read.
        let mut kept_first = EdgeAt::END;
        let mut kept_last = EdgeAt::END;
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = &mut self.edges[position];
            let next = edge.next_of_reader;
            let stays = if edge.source == SourceAt::RELEASED {
                false
            } else if edge.in_half {
                true
            } else {
                edge.build = FieldSet::NONE;
                edge.looked.set(Lookups::BUILD, false);
                !edge.lifecycle.is_empty() || !edge.looked.is_empty()
            };
            if !stays {
                self.leave_source(position);
                self.free_edge(position);
            } else if !(half.relink && self.edges[position].in_half) {
                match kept_last.position() {
                    Some(last) => self.edges[last].next_of_reader = at,
                    None => kept_first = at,
                }
                kept_last = at;
            }
            at = next;
        }
        if let Some(last) = kept_last.position() {
            self.edges[last].next_of_reader = EdgeAt::END;
        }
        let mut first = kept_first;
        if half.relink {
            #[cfg(test)]
            {
                self.relinks += 1;
            }
            let mut read_first = EdgeAt::END;
            let mut read_last = EdgeAt::END;
            for edge_snapshot in &self.edge_snapshots {
                let Some(position) = edge_snapshot.edge.position() else {
                    continue;
                };
                if !self.edges[position].in_half {
                    continue;
                }
                match read_last.position() {
                    Some(last) => self.edges[last].next_of_reader = edge_snapshot.edge,
                    None => read_first = edge_snapshot.edge,
                }
                read_last = edge_snapshot.edge;
            }
            if let Some(last) = read_last.position() {
                self.edges[last].next_of_reader = kept_first;
                first = read_first;
            }
        }
        for edge_snapshot in &self.edge_snapshots {
            if let Some(position) = edge_snapshot.edge.position() {
                self.edges[position].in_half = false;
            }
        }
        self.set_first_edge(reader, first);
    }

    // ------------------------------------------------------------------ reads

    /// A read of the source at `index` by `reader`: a signal or a model, read in a build. A read
    /// with no half open, or by another element than the half's reader, records nothing.
    pub(super) fn read(&mut self, reader: ElementId, index: u32, fields: FieldSet) {
        self.record(
            reader,
            SourceAt::new(index),
            fields,
            ReadBy::Build { lookup: false },
        );
    }

    /// A lookup of a publishing element by `reader`. `None`: no provider answered. `hook`: a
    /// lifecycle hook looked it up.
    pub(super) fn look_up(
        &mut self,
        reader: ElementId,
        index: Option<u32>,
        fields: FieldSet,
        hook: bool,
    ) {
        let by = if hook {
            ReadBy::Hook
        } else {
            ReadBy::Build { lookup: true }
        };
        self.record(
            reader,
            index.map_or(SourceAt::ABSENT, SourceAt::new),
            fields,
            by,
        );
    }

    /// Records a read of `source` in the half in progress, which is taken out once and put back
    /// once. Nothing when no half is open or its reader is another element.
    fn record(&mut self, reader: ElementId, source: SourceAt, fields: FieldSet, by: ReadBy) {
        let Some(mut half) = self.half.filter(|half| half.reader == reader) else {
            return;
        };
        let found = self.find_or_add(&mut half, source);
        self.note_read(&mut half, found, source, fields, by);
        self.half = Some(half);
    }

    /// The edge of the half's reader and `source`: at the cursor, at the edge just read, at the
    /// source's hint, or new. A hint that misses is tried again after one walk of the reader's
    /// list, which sets the hint of every source it names; a miss after the walk proves that
    /// the reader has no edge to the source.
    fn find_or_add(&mut self, half: &mut Half, source: SourceAt) -> (EdgeAt, bool) {
        let reader = half.reader;
        while let Some(position) = half.cursor.position() {
            if self.edges[position].source != SourceAt::RELEASED {
                break;
            }
            half.cursor = self.edges[position].next_of_reader;
        }
        let found = if self.names(half.cursor, reader, source) {
            Some(half.cursor)
        } else if self.names(half.found, reader, source) {
            Some(half.found)
        } else if let Some(at) = self.hinted(half, reader, source) {
            Some(at)
        } else if half.last.is_none() {
            self.walk_hints(half);
            self.hinted(half, reader, source)
        } else {
            None
        };
        match found {
            Some(at) => (at, false),
            None => (self.add_edge(half, source), true),
        }
    }

    /// Whether the edge at `at` is the edge of `reader` and `source`.
    fn names(&self, at: EdgeAt, reader: ElementId, source: SourceAt) -> bool {
        at.position()
            .and_then(|position| self.edges.get(position))
            .is_some_and(|edge| edge.source == source && edge.reader == reader)
    }

    fn hinted(&self, half: &Half, reader: ElementId, source: SourceAt) -> Option<EdgeAt> {
        let hint = match source.index() {
            Some(index) => self.sources[index].hint,
            None => half.absent,
        };
        self.names(hint, reader, source).then_some(hint)
    }

    /// One walk of the half's reader's list: the hint of every source it names, the reader's
    /// `ABSENT` edge, and its last edge.
    fn walk_hints(&mut self, half: &mut Half) {
        #[cfg(test)]
        {
            self.walks += 1;
        }
        let mut last = EdgeAt::END;
        let mut at = self.first_edge(half.reader);
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            match edge.source.index() {
                Some(index) => self.sources[index].hint = at,
                None if edge.source == SourceAt::ABSENT => half.absent = at,
                None => {}
            }
            last = at;
            at = edge.next_of_reader;
        }
        half.last = Some(last);
    }

    /// A new edge of the half's reader and `source`, after `Half::last` on the reader's list and
    /// last on the source's.
    fn add_edge(&mut self, half: &mut Half, source: SourceAt) -> EdgeAt {
        let reader = half.reader;
        let previous = half
            .last
            .expect("BUG: an edge is added only after the walk proved there was none");
        let previous_of_source = source
            .index()
            .map_or(EdgeAt::END, |index| self.sources[index].last);
        let edge = Edge {
            source,
            seen: 0,
            reader,
            build: FieldSet::NONE,
            lifecycle: FieldSet::NONE,
            next_of_reader: EdgeAt::END,
            previous_of_source,
            next_of_source: EdgeAt::END,
            looked: Lookups::default(),
            in_half: false,
        };
        let at = if let Some(position) = self.free.position() {
            self.free = self.edges[position].next_of_reader;
            self.edges[position] = edge;
            EdgeAt::new(position)
        } else {
            self.edges.push(edge);
            EdgeAt::new(self.edges.len() - 1)
        };
        if let Some(index) = source.index() {
            match previous_of_source.position() {
                Some(before) => self.edges[before].next_of_source = at,
                None => self.sources[index].first = at,
            }
            let entry = &mut self.sources[index];
            entry.last = at;
            entry.readers += 1;
        }
        match previous.position() {
            Some(before) => self.edges[before].next_of_reader = at,
            None => self.set_first_edge(reader, at),
        }
        half.last = Some(at);
        at
    }

    /// Writes what the read at `at` recorded. `new`: the read added the edge.
    fn note_read(
        &mut self,
        half: &mut Half,
        (at, new): (EdgeAt, bool),
        source: SourceAt,
        fields: FieldSet,
        by: ReadBy,
    ) {
        let position = at.position().expect("BUG: a read finds or adds an edge");
        let marks = source.index().map_or(0, |index| self.sources[index].marks);
        let edge = &mut self.edges[position];
        match by {
            ReadBy::Build { lookup } => {
                if edge.in_half || half.first {
                    if new {
                        edge.seen = marks;
                    }
                    edge.build |= fields;
                    if lookup {
                        edge.looked.set(Lookups::BUILD, true);
                    }
                } else {
                    self.edge_snapshots.push(EdgeSnapshot {
                        edge: at,
                        build: edge.build,
                        seen: edge.seen,
                        looked: edge.looked.has(Lookups::BUILD),
                    });
                    let older = edge.keeps_older_read();
                    edge.in_half = true;
                    edge.build = fields;
                    edge.looked.set(Lookups::BUILD, lookup);
                    if !older {
                        edge.seen = marks;
                    }
                    // A new edge joins the list after its last edge: at the cursor when the
                    // reads of the half have reached the end.
                    let at_cursor = half.cursor == at || (new && half.cursor == EdgeAt::END);
                    if !at_cursor {
                        half.relink = true;
                    }
                    half.cursor = edge.next_of_reader;
                }
            }
            ReadBy::Hook => {
                if new {
                    edge.seen = marks;
                }
                edge.lifecycle |= fields;
                edge.looked.set(Lookups::LIFECYCLE, true);
            }
        }
        match source.index() {
            Some(index) => {
                let entry = &mut self.sources[index];
                entry.read |= fields;
                entry.hint = at;
            }
            None => half.absent = at,
        }
        half.found = at;
    }

    // ----------------------------------------------------------------- writes

    /// `fields` of the source at `index` changed.
    pub(super) fn mark(&mut self, index: u32, fields: FieldSet) -> MarkOutcome {
        let Some(entry) = self.sources.get_mut(index as usize).filter(|s| s.live) else {
            return MarkOutcome::Unread;
        };
        if !entry.read.intersects(fields) {
            return MarkOutcome::Unread;
        }
        entry.dirty |= fields;
        entry.marks = entry.marks.saturating_add(1);
        let fresh = !entry.listed;
        if fresh {
            entry.listed = true;
            self.dirty.push(SourceAt::new(index));
        }
        MarkOutcome::Pending { fresh }
    }

    /// Walks each marked source's edges once, in the order the sources were first marked, and
    /// appends each reader it wakes with its reason to `landed`: a reader whose fields meet the
    /// marked ones and that read before the last mark, or every reader of the marked fields once
    /// the count of marks saturated. Returns whether a half was found open, which it ends first
    /// as one that unwound.
    pub(super) fn fan_out(&mut self, landed: &mut Vec<(ElementId, RebuildReasons)>) -> bool {
        let found_open = self.end_left_open();
        for listed in 0..self.dirty.len() {
            let index = self.dirty[listed]
                .index()
                .expect("BUG: the dirty list holds source slots");
            let source = &mut self.sources[index];
            source.listed = false;
            if source.dirty.is_empty() {
                continue;
            }
            let (dirty, marks) = (source.dirty, source.marks);
            let saturated = marks == u32::MAX;
            let mut read = FieldSet::NONE;
            let mut at = source.first;
            while let Some(position) = at.position() {
                let edge = &mut self.edges[position];
                let fields = edge.fields();
                if fields.intersects(dirty) && (saturated || edge.seen < marks) {
                    let reason = if edge.looked.is_empty() {
                        RebuildReason::SignalChange
                    } else {
                        RebuildReason::DependencyChange
                    };
                    landed.push((edge.reader, RebuildReasons::from_reason(reason)));
                }
                edge.seen = 0;
                read |= fields;
                at = edge.next_of_source;
            }
            let source = &mut self.sources[index];
            source.read = read;
            source.dirty = FieldSet::NONE;
            source.marks = 0;
        }
        self.dirty.clear();
        found_open
    }

    /// The reasons a fan-out would wake `reader` for, through the edges of the sources now on the
    /// dirty list or computed values waiting to settle.
    pub(super) fn pending_reasons(&self, reader: ElementId) -> Option<RebuildReasons> {
        let mut reasons: Option<RebuildReasons> = None;
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            at = edge.next_of_reader;
            let Some(index) = edge.source.index() else {
                continue;
            };
            let source = &self.sources[index];
            let fields = edge.fields();
            let direct_dirty = source.listed
                && fields.intersects(source.dirty)
                && (source.marks == u32::MAX || edge.seen < source.marks);
            let pending_computed =
                (source.computed_flags & COMPUTED_PENDING_WAKE) != 0 && !fields.is_empty();
            if !direct_dirty && !pending_computed {
                continue;
            }
            let reason = if direct_dirty && !edge.looked.is_empty() {
                RebuildReason::DependencyChange
            } else {
                RebuildReason::SignalChange
            };
            match &mut reasons {
                Some(reasons) => reasons.insert(reason),
                None => reasons = Some(RebuildReasons::from_reason(reason)),
            }
        }
        reasons
    }

    // -------------------------------------------------------------- departures

    /// `element` left the tree for good: each of its edges leaves its source's list, O(1) an
    /// edge, and its tombstones are freed. Returns whether a half was found open.
    pub(super) fn unmount(&mut self, element: ElementId) -> bool {
        let found_open = self.end_left_open();
        let mut at = self.first_edge(element);
        if at == EdgeAt::END {
            return found_open;
        }
        while let Some(position) = at.position() {
            at = self.edges[position].next_of_reader;
            self.leave_source(position);
            self.free_edge(position);
        }
        self.set_first_edge(element, EdgeAt::END);
        found_open
    }

    /// `reader` left the tree for now: what it finds from a publishing element depends on where
    /// it stands next, so each edge with a lookup ends, and so does each tombstone. Returns
    /// whether an edge with a lookup ended, and whether a half was found open.
    pub(super) fn deactivate(&mut self, reader: ElementId) -> (bool, bool) {
        let found_open = self.end_left_open();
        let mut ended = false;
        let mut before = EdgeAt::END;
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = self.edges[position];
            let lookup = !edge.looked.is_empty() && edge.source != SourceAt::RELEASED;
            if lookup || edge.source == SourceAt::RELEASED {
                ended |= lookup;
                match before.position() {
                    Some(before) => self.edges[before].next_of_reader = edge.next_of_reader,
                    None => self.set_first_edge(reader, edge.next_of_reader),
                }
                self.leave_source(position);
                self.free_edge(position);
            } else {
                before = at;
            }
            at = edge.next_of_reader;
        }
        (ended, found_open)
    }

    /// Whether an edge of `reader` holds a lookup of a publishing element, found or not.
    pub(super) fn looks_up_a_provider(&self, reader: ElementId) -> bool {
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            if !edge.looked.is_empty() && edge.source != SourceAt::RELEASED {
                return true;
            }
            at = edge.next_of_reader;
        }
        false
    }

    /// Gives back the room the arenas, the dirty list and `edge_snapshots` grew beyond what they
    /// hold: each edge past the count of those held moves into a free place before it, and the
    /// order of no list changes. Returns whether a half was found open, which it ends first.
    pub(super) fn release_room(&mut self) -> bool {
        let found_open = self.end_left_open();
        // The tombstones go first: they are on no source's list, so a reader's list is all
        // there is to take them off.
        for slot in 0..self.elements.len() {
            let mut before = EdgeAt::END;
            let mut at = self.elements[slot].first_edge;
            if !at.position().is_some_and(|position| {
                let edge = &self.edges[position];
                edge.source != SourceAt::FREE && edge.reader.slot() == slot
            }) {
                continue;
            }
            while let Some(position) = at.position() {
                let next = self.edges[position].next_of_reader;
                if self.edges[position].source == SourceAt::RELEASED {
                    match before.position() {
                        Some(before) => self.edges[before].next_of_reader = next,
                        None => self.elements[slot].first_edge = next,
                    }
                    self.free_edge(position);
                } else {
                    before = at;
                }
                at = next;
            }
        }
        let free = std::iter::successors(self.free.position(), |&place| {
            self.edges[place].next_of_reader.position()
        });
        let held = self.edges.len() - free.count();
        for slot in 0..self.elements.len() {
            let mut before = EdgeAt::END;
            let mut at = self.elements[slot].first_edge;
            if !at.position().is_some_and(|position| {
                let edge = &self.edges[position];
                edge.source != SourceAt::FREE && edge.reader.slot() == slot
            }) {
                self.elements[slot].first_edge = EdgeAt::END;
                continue;
            }
            while let Some(mut position) = at.position() {
                if position >= held {
                    let place = self.take_place_before(held);
                    self.move_edge(slot, position, before, place);
                    position = place;
                }
                before = EdgeAt::new(position);
                at = self.edges[position].next_of_reader;
            }
        }
        self.edges.truncate(held);
        self.free = EdgeAt::END;
        let listed_up_to = self
            .elements
            .iter()
            .rposition(|lists| {
                lists.first_edge != EdgeAt::END || lists.first_source != SourceAt::FREE
            })
            .map_or(0, |last| last + 1);
        self.elements.truncate(listed_up_to);
        self.edges.shrink_to_fit();
        // A source keeps its slot, so the arenas of sources give back only their spare room.
        self.sources.shrink_to_fit();
        self.owned.shrink_to_fit();
        self.elements.shrink_to_fit();
        self.dirty.shrink_to_fit();
        self.edge_snapshots.shrink_to_fit();
        found_open
    }

    /// Take the next free place before `held` off the free list, and every one past it on the
    /// way.
    fn take_place_before(&mut self, held: usize) -> usize {
        loop {
            let place = self
                .free
                .position()
                .expect("BUG: as many places are free before `held` as edges stand past it");
            self.free = self.edges[place].next_of_reader;
            if place < held {
                return place;
            }
        }
    }

    /// Move the edge at `from`, which follows `before` on the list of the reader at `slot`, to
    /// `place`, which no list names.
    fn move_edge(&mut self, slot: usize, from: usize, before: EdgeAt, place: usize) {
        let edge = self.edges[from];
        self.edges[place] = edge;
        let to = EdgeAt::new(place);
        match before.position() {
            Some(before) => self.edges[before].next_of_reader = to,
            None => self.elements[slot].first_edge = to,
        }
        let Some(index) = edge.source.index() else {
            return;
        };
        match edge.previous_of_source.position() {
            Some(previous) => self.edges[previous].next_of_source = to,
            None => self.sources[index].first = to,
        }
        match edge.next_of_source.position() {
            Some(next) => self.edges[next].previous_of_source = to,
            None => self.sources[index].last = to,
        }
    }

    // ----------------------------------------------------------------- lists

    /// The first edge of `reader`.
    #[inline]
    fn first_edge(&self, reader: ElementId) -> EdgeAt {
        self.elements
            .get(reader.slot())
            .map(|lists| lists.first_edge)
            .filter(|at| {
                at.position().is_some_and(|position| {
                    let edge = &self.edges[position];
                    edge.reader == reader && edge.source != SourceAt::FREE
                })
            })
            .unwrap_or(EdgeAt::END)
    }

    fn set_first_edge(&mut self, reader: ElementId, at: EdgeAt) {
        if at == EdgeAt::END && self.elements.len() <= reader.slot() {
            return;
        }
        self.lists_mut(reader).first_edge = at;
    }

    /// Take the edge at `position` off the list of its source, if it is on one.
    fn leave_source(&mut self, position: usize) {
        let Edge {
            source,
            previous_of_source: previous,
            next_of_source: next,
            ..
        } = self.edges[position];
        let Some(index) = source.index() else {
            return;
        };
        match previous.position() {
            Some(before) => self.edges[before].next_of_source = next,
            None => self.sources[index].first = next,
        }
        match next.position() {
            Some(after) => self.edges[after].previous_of_source = previous,
            None => self.sources[index].last = previous,
        }
        let entry = &mut self.sources[index];
        entry.readers -= 1;
        if entry.readers == 0 {
            entry.read = FieldSet::NONE;
        }
    }

    /// Give the place of an edge that is on no list to the next one.
    fn free_edge(&mut self, position: usize) {
        let edge = &mut self.edges[position];
        edge.source = SourceAt::FREE;
        edge.in_half = false;
        edge.next_of_reader = self.free;
        self.free = EdgeAt::new(position);
    }

    // ------------------------------------------------------------------ probes

    /// The bytes the edges and the element table hold, used or not.
    #[cfg(test)]
    pub(super) fn room_bytes(&self) -> usize {
        self.edges.capacity() * size_of::<Edge>()
            + self.elements.capacity() * size_of::<ElementLists>()
    }

    /// The walks that set hints and the relinks since the ledger was made.
    #[cfg(test)]
    pub(super) fn walks_and_relinks(&self) -> (usize, usize) {
        (self.walks, self.relinks)
    }

    /// The sources `reader` holds an edge to, in the order of its list, with `None` for a
    /// lookup that found no provider; tombstones are left out.
    #[cfg(test)]
    pub(super) fn sources_of(&self, reader: ElementId) -> Vec<Option<u32>> {
        let mut sources = Vec::new();
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            if edge.source != SourceAt::RELEASED {
                sources.push(
                    edge.source
                        .index()
                        .map(|index| u32::try_from(index).expect("BUG: a source slot fits u32")),
                );
            }
            at = edge.next_of_reader;
        }
        sources
    }

    /// The tombstones the ledger holds: edges of released sources no reader has passed yet.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn tombstones(&self) -> usize {
        self.edges
            .iter()
            .filter(|edge| edge.source == SourceAt::RELEASED)
            .count()
    }

    /// The tombstones `reader` holds.
    #[cfg(test)]
    pub(super) fn tombstones_of(&self, reader: ElementId) -> usize {
        let mut count = 0;
        let mut at = self.first_edge(reader);
        while let Some(position) = at.position() {
            let edge = &self.edges[position];
            count += usize::from(edge.source == SourceAt::RELEASED);
            at = edge.next_of_reader;
        }
        count
    }

    /// Whether any edge is left with `in_half` while no half is open.
    #[cfg(test)]
    pub(super) fn any_in_half(&self) -> bool {
        self.edges.iter().any(|edge| edge.in_half)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(raw: u64) -> ElementId {
        ElementId::new(usize::try_from(raw).expect("a test id fits usize"))
    }

    /// A ledger with `count` value-less sources at slots `0..count`.
    fn with_sources(count: u32) -> Ledger {
        let mut ledger = Ledger::default();
        for index in 0..count {
            ledger.mint(index, None, None);
        }
        ledger
    }

    /// One completed build of `reader` that reads `sources`, whole, in that order.
    fn build(ledger: &mut Ledger, reader: ElementId, sources: &[u32]) {
        assert!(!ledger.begin(reader), "no half was left open");
        for &source in sources {
            ledger.read(reader, source, FieldSet::ALL);
        }
        ledger.end(true);
    }

    fn woken(ledger: &mut Ledger) -> Vec<ElementId> {
        let mut landed = Vec::new();
        ledger.fan_out(&mut landed);
        landed.into_iter().map(|(reader, _)| reader).collect()
    }

    /// The sources `reader` holds an edge to, in the order of its list.
    fn list(ledger: &Ledger, reader: ElementId) -> Vec<u32> {
        ledger.sources_of(reader).into_iter().flatten().collect()
    }

    #[test]
    fn a_build_in_the_order_of_its_last_takes_no_walk() {
        let mut ledger = with_sources(8);
        let reader = element(1);
        let order: Vec<u32> = (0..8).collect();
        build(&mut ledger, reader, &order);
        let after_first = ledger.walks_and_relinks();
        for _ in 0..3 {
            build(&mut ledger, reader, &order);
        }
        assert_eq!(
            ledger.walks_and_relinks(),
            after_first,
            "every later build finds each edge at its cursor"
        );
        assert_eq!(list(&ledger, reader), order);
        assert!(!ledger.any_in_half());
    }

    #[test]
    fn a_source_read_again_after_another_takes_no_walk() {
        let mut ledger = with_sources(2);
        let reader = element(1);
        build(&mut ledger, reader, &[0, 1, 0]);
        let after_first = ledger.walks_and_relinks();
        for _ in 0..2 {
            build(&mut ledger, reader, &[0, 1, 0]);
        }
        assert_eq!(
            ledger.walks_and_relinks(),
            after_first,
            "the second read of 0 is found at the hint its first read set"
        );
        assert_eq!(list(&ledger, reader), [0, 1]);
    }

    #[test]
    fn a_reader_that_read_out_of_order_keeps_one_edge_a_source() {
        let mut ledger = with_sources(4);
        let reader = element(1);
        build(&mut ledger, reader, &[0, 1, 2, 3]);
        build(&mut ledger, reader, &[3, 2, 1, 0]);
        assert_eq!(list(&ledger, reader), [3, 2, 1, 0]);
        build(&mut ledger, reader, &[0, 1, 0, 2, 3, 2]);
        assert_eq!(list(&ledger, reader), [0, 1, 2, 3]);
        for source in 0..4 {
            assert_eq!(ledger.readers_of(source), [reader], "source {source}");
        }
    }

    #[test]
    fn a_reader_that_changed_its_read_order_finds_its_edges_in_order_again() {
        let mut ledger = with_sources(3);
        let reader = element(1);
        build(&mut ledger, reader, &[0, 2]);
        build(&mut ledger, reader, &[0, 1, 2]);
        assert_eq!(list(&ledger, reader), [0, 1, 2]);
        let before = ledger.walks_and_relinks();
        build(&mut ledger, reader, &[0, 1, 2]);
        assert_eq!(
            ledger.walks_and_relinks(),
            before,
            "the build after the change takes no walk and no relink"
        );
    }

    #[test]
    fn two_readers_built_in_one_drain_keep_their_own_edges() {
        let mut ledger = with_sources(3);
        let (first, second) = (element(1), element(2));
        build(&mut ledger, first, &[0, 1]);
        // The second reader reads 1 for the first time, out of order, after the first reader's
        // read of it set its hint; then the first reader reads out of order too.
        build(&mut ledger, second, &[2, 1]);
        build(&mut ledger, first, &[1, 0]);
        assert_eq!(list(&ledger, first), [1, 0]);
        assert_eq!(list(&ledger, second), [2, 1]);
        assert_eq!(ledger.readers_of(1), [first, second]);
    }

    /// The half of a reader that held no edge keeps no record of what it held, so what it meets
    /// must come out right by the edges alone: a source read twice, one marked before and one
    /// after its read, and one released between two reads.
    ///
    /// Red-check: treat its edges as those of a later half, and they stay in a half that ended.
    /// ```diff
    /// src/reactive/ledger.rs
    /// -if edge.in_half || half.first {
    /// +if edge.in_half {
    /// ```
    #[test]
    fn a_first_build_records_one_edge_a_source_and_what_it_read_before_a_mark() {
        for completed in [true, false] {
            let mut ledger = with_sources(4);
            let (reader, earlier) = (element(1), element(2));
            build(&mut ledger, earlier, &[0]);
            ledger.mark(0, FieldSet::ALL);
            ledger.begin(reader);
            ledger.read(reader, 0, FieldSet::ALL);
            ledger.read(reader, 1, FieldSet::ALL);
            ledger.read(reader, 2, FieldSet::ALL);
            ledger.read(reader, 0, FieldSet::ALL);
            ledger.release(2);
            ledger.read(reader, 3, FieldSet::ALL);
            ledger.end(completed);
            assert_eq!(list(&ledger, reader), [0, 1, 3], "completed: {completed}");
            assert_eq!(ledger.readers_of(0), [earlier, reader]);
            assert_eq!(
                woken(&mut ledger),
                [earlier],
                "the reader read after the mark"
            );
            ledger.mark(1, FieldSet::ALL);
            assert_eq!(woken(&mut ledger), [reader]);
            // The next build drops what it no longer reads, the released source's edge with it.
            build(&mut ledger, reader, &[3, 0]);
            assert_eq!(list(&ledger, reader), [3, 0]);
            assert_eq!(ledger.readers_of(1), []);
        }
    }

    #[test]
    fn a_read_with_no_half_open_records_nothing() {
        let mut ledger = with_sources(1);
        let (reader, other) = (element(1), element(2));
        ledger.read(reader, 0, FieldSet::ALL);
        assert_eq!(ledger.readers_of(0), [] as [flui_foundation::ElementId; 0]);
        ledger.begin(reader);
        ledger.read(other, 0, FieldSet::ALL);
        ledger.end(true);
        assert!(
            ledger.readers_of(0).is_empty(),
            "a read through another element's sink records nothing"
        );
    }

    /// Ends a half its `BuildHalf` forgot, by every entry that may meet one.
    #[test]
    fn a_build_half_left_open_is_ended_as_a_half_that_unwound() {
        type Ender = fn(&mut Ledger, ElementId, ElementId) -> bool;
        let enders: [(&str, Ender); 6] = [
            ("begin", |ledger, _, other| ledger.begin(other)),
            ("fan-out", |ledger, _, _| ledger.fan_out(&mut Vec::new())),
            ("release_room", |ledger, _, _| ledger.release_room()),
            ("deactivate", |ledger, reader, _| {
                ledger.deactivate(reader).1
            }),
            ("unmount of another", |ledger, _, other| {
                ledger.unmount(other)
            }),
            ("deactivate of another", |ledger, _, other| {
                ledger.deactivate(other).1
            }),
        ];
        for (name, end) in enders {
            let mut ledger = with_sources(4);
            let (reader, other) = (element(1), element(2));
            build(&mut ledger, reader, &[0, 1]);
            // Room that `release_room` gives back by moving the reader's edges.
            build(&mut ledger, other, &[2, 3]);
            ledger.unmount(other);
            ledger.begin(reader);
            ledger.read(reader, 2, FieldSet::ALL);
            // A write between the read and the end wakes the reader.
            assert_eq!(
                ledger.mark(2, FieldSet::ALL),
                MarkOutcome::Pending { fresh: true }
            );
            assert!(
                end(&mut ledger, reader, other),
                "{name} found the half open"
            );
            assert!(!ledger.any_in_half(), "{name}: no edge is left in a half");
            assert_eq!(
                list(&ledger, reader),
                [0, 1, 2],
                "{name}: the reads it held and the one it made stand"
            );
            if name != "fan-out" {
                assert_eq!(woken(&mut ledger), [reader], "{name}");
            }
        }
    }

    #[test]
    fn a_reader_that_built_after_the_mark_is_not_woken_again() {
        let mut ledger = with_sources(1);
        let (before, after) = (element(1), element(2));
        build(&mut ledger, before, &[0]);
        build(&mut ledger, after, &[0]);
        assert_eq!(
            ledger.mark(0, FieldSet::ALL),
            MarkOutcome::Pending { fresh: true }
        );
        // Both read the source again after the mark: `after` in a build that completes,
        // `before` not at all, so only `before` read before the mark.
        build(&mut ledger, after, &[0]);
        assert_eq!(woken(&mut ledger), [before]);
    }

    #[test]
    fn a_source_marked_to_saturation_wakes_every_reader_of_the_marked_fields() {
        let mut ledger = with_sources(1);
        let reader = element(1);
        build(&mut ledger, reader, &[0]);
        ledger.mark(0, FieldSet::ALL);
        ledger.sources[0].marks = u32::MAX - 1;
        ledger.mark(0, FieldSet::ALL);
        // A read after every mark: its `seen` equals the saturated count.
        build(&mut ledger, reader, &[0]);
        assert_eq!(ledger.sources[0].marks, u32::MAX);
        assert_eq!(
            woken(&mut ledger),
            [reader],
            "a saturated count cannot tell a read after the last mark from one before it"
        );
        assert_eq!(ledger.sources[0].marks, 0, "the fan-out zeroes the count");
    }

    #[test]
    fn a_source_released_while_marked_wakes_nobody() {
        let mut ledger = with_sources(1);
        let reader = element(1);
        build(&mut ledger, reader, &[0]);
        ledger.mark(0, FieldSet::ALL);
        assert!(ledger.release(0).is_none());
        assert_eq!(woken(&mut ledger), [] as [flui_foundation::ElementId; 0]);
        assert_eq!(ledger.tombstones_of(reader), 1);
        build(&mut ledger, reader, &[]);
        assert_eq!(ledger.tombstones_of(reader), 0, "its next build frees it");
    }

    #[test]
    fn a_slot_released_minted_and_marked_in_one_turn_is_listed_once() {
        let mut ledger = with_sources(1);
        let (old, new) = (element(1), element(2));
        build(&mut ledger, old, &[0]);
        for _ in 0..3 {
            ledger.mark(0, FieldSet::ALL);
            ledger.release(0);
            ledger.mint(0, None, None);
            build(&mut ledger, new, &[0]);
            // `new` read before this mark.
            assert_eq!(
                ledger.mark(0, FieldSet::ALL),
                MarkOutcome::Pending { fresh: false }
            );
        }
        assert_eq!(
            ledger.dirty.len(),
            1,
            "the slot stands on the dirty list once"
        );
        assert_eq!(
            woken(&mut ledger),
            [new],
            "only the edges read from the new source"
        );
    }

    #[test]
    fn an_edge_place_is_taken_again_only_after_its_reader_dropped_it() {
        for departure in 0..4 {
            let mut ledger = with_sources(6);
            let reader = element(1);
            build(&mut ledger, reader, &[0, 1, 2]);
            ledger.release(0);
            ledger.release(1);
            // New readers take places; the tombstones are not free.
            for (raw, source) in [(2, 3), (3, 4)] {
                build(&mut ledger, element(raw), &[source]);
            }
            for (raw, source) in [(2, 3), (3, 4)] {
                assert_eq!(list(&ledger, element(raw)), [source]);
            }
            assert_eq!(ledger.tombstones_of(reader), 2);
            match departure {
                0 => build(&mut ledger, reader, &[2]),
                1 => drop(ledger.deactivate(reader)),
                2 => drop(ledger.unmount(reader)),
                _ => drop(ledger.release_room()),
            }
            assert_eq!(ledger.tombstones_of(reader), 0, "departure {departure}");
            build(&mut ledger, element(4), &[5]);
            for (raw, source) in [(2, 3), (3, 4), (4, 5)] {
                assert_eq!(
                    list(&ledger, element(raw)),
                    [source],
                    "departure {departure}"
                );
                assert_eq!(ledger.readers_of(source), [element(raw)]);
            }
            if departure != 2 {
                assert_eq!(list(&ledger, reader), [2], "departure {departure}");
            }
        }
    }

    #[test]
    fn releasing_an_owned_source_takes_it_off_its_owners_list() {
        let owner = element(1);
        for released in [vec![0], vec![7], vec![15], vec![0, 7, 15]] {
            let mut ledger = Ledger::default();
            for index in 0..16 {
                ledger.mint(index, None, Some(owner));
            }
            for &index in &released {
                ledger.release(index);
            }
            let left: Vec<u32> = (0..16).filter(|index| !released.contains(index)).collect();
            assert_eq!(ledger.owned_by(owner).to_vec(), left, "{released:?}");
            for index in left {
                ledger.release(index);
            }
            assert!(ledger.owned_by(owner).is_empty(), "{released:?}");
            assert_eq!(ledger.first_owned(owner), SourceAt::FREE);
        }
    }

    #[test]
    fn a_field_whose_last_reader_left_costs_one_mark_and_then_none() {
        let mut ledger = with_sources(1);
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0549 §1: the ledger keeps untyped sets, and this test gives it two"
        )]
        let (name, email) = (FieldSet::from_bits(1), FieldSet::from_bits(2));
        let (a, b) = (element(1), element(2));
        for (reader, field) in [(a, name), (b, email)] {
            ledger.begin(reader);
            ledger.read(reader, 0, field);
            ledger.end(true);
        }
        build(&mut ledger, b, &[]);
        assert_eq!(ledger.readers_of(0), [a]);
        assert_eq!(
            ledger.mark(0, email),
            MarkOutcome::Pending { fresh: true },
            "the read set may name a field whose last reader left"
        );
        assert!(woken(&mut ledger).is_empty(), "nobody builds");
        assert_eq!(
            ledger.mark(0, email),
            MarkOutcome::Unread,
            "the fan-out made it exact"
        );
        assert_eq!(ledger.mark(0, name), MarkOutcome::Pending { fresh: true });
    }

    #[test]
    fn a_reader_of_a_marked_source_reports_its_pending_reason() {
        let mut ledger = with_sources(2);
        let reader = element(1);
        build(&mut ledger, reader, &[0]);
        assert_eq!(ledger.pending_reasons(reader), None);
        ledger.mark(1, FieldSet::ALL);
        assert_eq!(
            ledger.pending_reasons(reader),
            None,
            "a source it does not read"
        );
        ledger.mark(0, FieldSet::ALL);
        assert_eq!(
            ledger.pending_reasons(reader),
            Some(RebuildReasons::from_reason(RebuildReason::SignalChange))
        );
        woken(&mut ledger);
        assert_eq!(ledger.pending_reasons(reader), None);
    }

    /// The bytes the ledger keeps after `release_room` are the room of what it holds.
    #[test]
    fn release_room_keeps_the_order_of_every_list_and_the_room_of_its_edges() {
        let mut ledger = with_sources(4);
        for raw in 1..=40 {
            build(&mut ledger, element(raw), &[(raw % 3) as u32, 3]);
        }
        for raw in 1..=36 {
            ledger.unmount(element(raw));
        }
        ledger.release_room();
        for raw in 37..=40 {
            assert_eq!(list(&ledger, element(raw)), [(raw % 3) as u32, 3]);
        }
        assert_eq!(
            ledger.readers_of(3),
            (37..=40).map(element).collect::<Vec<_>>()
        );
        assert_eq!(
            ledger.room_bytes(),
            8 * size_of::<Edge>() + (element(40).slot() + 1) * size_of::<ElementLists>()
        );
    }

    /// One operation of the model check.
    #[derive(Debug, Clone, Copy)]
    enum Op {
        Build { reader: u64, completed: bool },
        Mark { source: u32 },
        FanOut,
        Release { source: u32 },
        Unmount { reader: u64 },
        Room,
    }

    /// A repeatable sequence of numbers.
    struct Sequence(u64);

    impl Sequence {
        fn below(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % bound
        }
    }

    /// The ledger answers as a plain model does after any sequence of builds that complete or
    /// unwind, marks, fan-outs, releases with the slot minted again, unmounts and memory notices:
    /// who reads each source in first-read order, what each reader reads, and whom a fan-out
    /// wakes.
    #[test]
    fn the_ledger_answers_as_a_model_of_its_reads_does() {
        const SOURCES: u32 = 5;
        const READERS: u64 = 6;
        let mut sequence = Sequence(7);
        let mut ledger = with_sources(SOURCES);
        // (reader, source) in first-read order, and the pairs a fan-out wakes: an edge that read
        // before a mark of its source and that its reader has not completed a build since.
        let mut edges: Vec<(u64, u32)> = Vec::new();
        let mut pending: Vec<(u64, u32)> = Vec::new();
        for step in 0..20_000 {
            let op = match sequence.below(12) {
                0..=4 => Op::Build {
                    reader: 1 + sequence.below(READERS),
                    completed: sequence.below(4) != 0,
                },
                5 | 6 => Op::Mark {
                    source: sequence.below(u64::from(SOURCES)) as u32,
                },
                7 | 8 => Op::FanOut,
                9 => Op::Release {
                    source: sequence.below(u64::from(SOURCES)) as u32,
                },
                10 => Op::Unmount {
                    reader: 1 + sequence.below(READERS),
                },
                _ => Op::Room,
            };
            match op {
                Op::Build { reader, completed } => {
                    let reads: Vec<u32> = (0..sequence.below(6))
                        .map(|_| sequence.below(u64::from(SOURCES)) as u32)
                        .collect();
                    ledger.begin(element(reader));
                    for &source in &reads {
                        ledger.read(element(reader), source, FieldSet::ALL);
                        if !edges.contains(&(reader, source)) {
                            edges.push((reader, source));
                        }
                    }
                    ledger.end(completed);
                    if completed {
                        edges.retain(|&(r, s)| r != reader || reads.contains(&s));
                        pending.retain(|&(r, _)| r != reader);
                    }
                }
                Op::Mark { source } => {
                    if let MarkOutcome::Pending { .. } = ledger.mark(source, FieldSet::ALL) {
                        for &edge in edges.iter().filter(|&&(_, s)| s == source) {
                            if !pending.contains(&edge) {
                                pending.push(edge);
                            }
                        }
                    } else {
                        assert!(
                            !edges.iter().any(|&(_, s)| s == source),
                            "step {step}: a source with readers is read"
                        );
                    }
                }
                Op::FanOut => {
                    let mut woke = woken(&mut ledger);
                    woke.sort_unstable();
                    woke.dedup();
                    let mut expected: Vec<ElementId> = pending
                        .drain(..)
                        .map(|(reader, _)| element(reader))
                        .collect();
                    expected.sort_unstable();
                    expected.dedup();
                    assert_eq!(woke, expected, "step {step}");
                }
                Op::Release { source } => {
                    ledger.release(source);
                    ledger.mint(source, None, None);
                    edges.retain(|&(_, s)| s != source);
                    pending.retain(|&(_, s)| s != source);
                }
                Op::Unmount { reader } => {
                    ledger.unmount(element(reader));
                    edges.retain(|&(r, _)| r != reader);
                    pending.retain(|&(r, _)| r != reader);
                }
                Op::Room => {
                    ledger.release_room();
                }
            }
            for source in 0..SOURCES {
                let readers: Vec<ElementId> = edges
                    .iter()
                    .filter(|&&(_, s)| s == source)
                    .map(|&(reader, _)| element(reader))
                    .collect();
                assert_eq!(
                    ledger.readers_of(source),
                    readers,
                    "step {step} {op:?}: source {source}"
                );
            }
            for reader in 1..=READERS {
                let mut reads: Vec<u32> = edges
                    .iter()
                    .filter(|&&(r, _)| r == reader)
                    .map(|&(_, source)| source)
                    .collect();
                let mut listed = list(&ledger, element(reader));
                reads.sort_unstable();
                listed.sort_unstable();
                assert_eq!(listed, reads, "step {step} {op:?}: reader {reader}");
            }
            assert!(!ledger.any_in_half(), "step {step}");
        }
    }
}
