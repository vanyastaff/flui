//! The work of a window's owners in the order it ran, for a perf span that asked for the time line
//! (ADR-0603).
//!
//! A [`WorkTrack`] is a ring of [`WorkEvent`]s: one for each build of a view, each layout and each
//! paint of a render object, one around each pass over the tree, and one for a whole run of the
//! owners. Whoever measures makes one and gives a `Weak` of it to what writes; the writers write
//! while a strong handle lives.
//!
//! The track is cut into segments, a segment being one run of the owners in a frame. A segment's
//! events are closed as [`WorkEntry`]s, which never change once closed and go whole when the ring
//! takes their memory back.
//!
//! The track belongs to one thread. No code of an application runs while it is borrowed: an event
//! is made of numbers, and a subject of a name and a place the program's text fixes.

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::panic::Location;

use rustc_hash::FxHashMap;
use web_time::{Duration, Instant};

/// The most events one [`WorkEntry`] holds: a longer segment is closed as several entries, so that
/// each fits one answer of the development protocol.
pub const ENTRY_EVENTS: usize = 8192;

/// What an event timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum WorkKind {
    /// The build of a view.
    Build = 0,
    /// The layout of a render object, its children's included; and the pass around all of them.
    Layout = 1,
    /// The paint of a render object's own content: its children paint after it, as events of
    /// their own. And the pass around all of them.
    Paint = 2,
    /// The whole of a window's run for a frame, over all the others.
    Phase = 3,
    /// The assembly of what an accessibility reader is told of the tree.
    Semantics = 4,
    /// What was painted made the scene that is shown: its patch applied, and the version published.
    Scene = 5,
}

/// The index of a [`Subject`] in its track's table, the same for the life of the track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubjectId(u32);

impl SubjectId {
    /// The index.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// What an event is about: a type, and for a view the place that created it, where its build keeps
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    /// The `type_name` of the view, the kind the render object says it is, or the name of the phase.
    pub name: &'static str,
    /// Where the view was created.
    pub created_at: Option<&'static Location<'static>>,
}

/// How a writer names a subject before the track has an index for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SubjectKey {
    /// A view: its type, and where it was created.
    Type(TypeId, Option<&'static Location<'static>>),
    /// A phase of the frame, by its name.
    Phase(&'static str),
    /// A render object, by the kind it says it is.
    Kind(&'static str),
}

/// One piece of work: 16 bytes, so that a ring of them is small and a write is one store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct WorkEvent {
    /// Microseconds from the track's making to the start of the work, in 48 bits, low byte first.
    began: [u8; 6],
    depth: u8,
    kind: WorkKind,
    /// The time the work took, in units of 100 ns.
    spent: u32,
    subject: SubjectId,
}

const _: () = assert!(size_of::<WorkEvent>() == 16);

/// The largest `began` an event holds, in microseconds: 8.9 years.
const BEGAN_MAX_US: u64 = (1 << 48) - 1;

impl WorkEvent {
    fn new(
        began: Duration,
        spent: Duration,
        kind: WorkKind,
        depth: u32,
        subject: SubjectId,
    ) -> Self {
        let began_us = u64::try_from(began.as_micros())
            .unwrap_or(BEGAN_MAX_US)
            .min(BEGAN_MAX_US);
        let [b0, b1, b2, b3, b4, b5, _, _] = began_us.to_le_bytes();
        Self {
            began: [b0, b1, b2, b3, b4, b5],
            depth: u8::try_from(depth).unwrap_or(u8::MAX),
            kind,
            spent: u32::try_from(spent.as_nanos() / 100).unwrap_or(u32::MAX),
            subject,
        }
    }

    /// Microseconds from the track's making to the start of the work.
    #[must_use]
    pub const fn began_us(&self) -> u64 {
        let [b0, b1, b2, b3, b4, b5] = self.began;
        u64::from_le_bytes([b0, b1, b2, b3, b4, b5, 0, 0])
    }

    /// The time the work took, in units of 100 ns; `u32::MAX` for seven minutes and more.
    #[must_use]
    pub const fn spent_100ns(&self) -> u32 {
        self.spent
    }

    /// What was timed.
    #[must_use]
    pub const fn kind(&self) -> WorkKind {
        self.kind
    }

    /// How many events of the track were open when this one began; 255 for that many and more.
    #[must_use]
    pub const fn depth(&self) -> u8 {
        self.depth
    }

    /// What the work was about.
    #[must_use]
    pub const fn subject(&self) -> SubjectId {
        self.subject
    }
}

/// A closed run of a segment's events, in the order they were written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkEntry {
    /// The entry's number in the journal, from 1.
    pub seq: u64,
    /// The segment the events belong to, counted by the track from 1.
    pub segment: u64,
    /// Whether this is the last entry of its segment.
    pub is_last: bool,
    /// Events of the segment written before this entry's and lost: the segment alone outran the
    /// ring.
    pub lost: u32,
    /// The Rust heap held as the segment ended, on its last entry, where the process counts it.
    pub heap_bytes: Option<u64>,
    /// The events.
    pub events: Vec<WorkEvent>,
}

/// What a read of the work journal answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkRead {
    /// The entries after the one asked from, oldest first.
    pub entries: Vec<WorkEntry>,
    /// How many entries after the one asked from the ring took back before this read.
    pub dropped: u64,
    /// Whether entries after these were left for the next read.
    pub has_more: bool,
}

/// A closed entry as the ring keeps it: where its events are, not the events.
#[derive(Debug)]
struct ClosedEntry {
    seq: u64,
    segment: u64,
    is_last: bool,
    lost: u32,
    heap_bytes: Option<u64>,
    events: usize,
}

#[derive(Debug)]
struct Ring {
    capacity: usize,
    /// Closed entries' events, oldest first, then the open segment's.
    events: VecDeque<WorkEvent>,
    closed_entries: VecDeque<ClosedEntry>,
    /// Sum of `entry.events` across `closed_entries`, kept in `O(1)` so `end_segment` does not
    /// scan `closed_entries` linearly.
    closed_events: usize,
    /// The number the last closed entry took; 0 before the first.
    last_seq: u64,
    /// The number the last ended segment took.
    last_segment: u64,
    /// Events of the open segment the ring took back.
    open_lost: u32,
    subjects: Vec<Subject>,
    subject_ids: FxHashMap<SubjectKey, SubjectId>,
}

impl Ring {
    /// How many events at the back of the ring belong to the open segment.
    fn open_events(&self) -> usize {
        self.events.len().saturating_sub(self.closed_events)
    }

    fn push(&mut self, event: WorkEvent) {
        // An entry of no events frees nothing, so the next goes too.
        while self.events.len() >= self.capacity {
            if let Some(oldest) = self.closed_entries.pop_front() {
                // The oldest entry goes whole, so that none is read in part.
                self.events.drain(..oldest.events);
                self.closed_events -= oldest.events;
            } else {
                self.events.pop_front();
                self.open_lost = self.open_lost.saturating_add(1);
            }
        }
        self.events.push_back(event);
    }
}

/// The ring of a window's work, its subjects and its entries.
#[derive(Debug)]
pub struct WorkTrack {
    origin: Instant,
    /// How many events are open now.
    depth: Cell<u32>,
    ring: RefCell<Ring>,
}

impl WorkTrack {
    /// A track that keeps `capacity` events, whose memory it takes now. At least two entries' worth,
    /// so that a closed entry can stay while the next is written.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(2 * ENTRY_EVENTS);
        Self {
            origin: Instant::now(),
            depth: Cell::new(0),
            ring: RefCell::new(Ring {
                capacity,
                events: VecDeque::with_capacity(capacity),
                closed_entries: VecDeque::new(),
                closed_events: 0,
                last_seq: 0,
                last_segment: 0,
                open_lost: 0,
                subjects: Vec::new(),
                subject_ids: FxHashMap::default(),
            }),
        }
    }

    /// When the track was made: the zero of its events' `began`.
    #[must_use]
    pub const fn origin(&self) -> Instant {
        self.origin
    }

    /// The index of the subject `key` names, which is `name` at `created_at` when the track sees it
    /// first.
    pub fn subject(
        &self,
        key: SubjectKey,
        name: &'static str,
        created_at: Option<&'static Location<'static>>,
    ) -> SubjectId {
        let mut ring = self.ring.borrow_mut();
        if let Some(id) = ring.subject_ids.get(&key) {
            return *id;
        }
        // An index past `u32` would need four billion types in one program: the last one is shared.
        let id = SubjectId(u32::try_from(ring.subjects.len()).unwrap_or(u32::MAX));
        if id.0 != u32::MAX {
            ring.subjects.push(Subject { name, created_at });
            ring.subject_ids.insert(key, id);
        }
        id
    }

    /// Opens an event that is written when the guard drops, an unwind included.
    #[must_use = "the event is written when the guard drops"]
    pub fn open(&self, kind: WorkKind, subject: SubjectId) -> OpenWork<'_> {
        let depth = self.depth.get();
        self.depth.set(depth.saturating_add(1));
        OpenWork {
            track: self,
            kind,
            subject,
            depth,
            began: Instant::now(),
        }
    }

    /// Opens the event of a pass over the tree, which holds those of the nodes it visits: `name` is
    /// what a reader is shown.
    #[must_use = "the event is written when the guard drops"]
    pub fn open_pass(&self, kind: WorkKind, name: &'static str) -> OpenWork<'_> {
        self.open(kind, self.subject(SubjectKey::Phase(name), name, None))
    }

    /// Writes an event for work a caller timed itself: it began at `began` and took `spent`.
    pub fn record(&self, kind: WorkKind, subject: SubjectId, began: Instant, spent: Duration) {
        self.write(kind, subject, self.depth.get(), began, spent);
    }

    fn write(
        &self,
        kind: WorkKind,
        subject: SubjectId,
        depth: u32,
        began: Instant,
        spent: Duration,
    ) {
        let began = began.saturating_duration_since(self.origin);
        self.ring
            .borrow_mut()
            .push(WorkEvent::new(began, spent, kind, depth, subject));
    }

    /// Ends the segment: its events since the last end are closed as entries, and `heap_bytes` is
    /// kept on the last. Answers the segment's number, from 1. A segment that wrote nothing still
    /// has one entry, so that a reader sees it ran.
    pub fn end_segment(&self, heap_bytes: Option<u64>) -> u64 {
        let mut ring = self.ring.borrow_mut();
        let segment = ring.last_segment.saturating_add(1);
        ring.last_segment = segment;
        let mut open = ring.open_events();
        let mut lost = std::mem::take(&mut ring.open_lost);
        loop {
            let events = open.min(ENTRY_EVENTS);
            open -= events;
            let is_last = open == 0;
            let seq = ring.last_seq.saturating_add(1);
            ring.last_seq = seq;
            ring.closed_events += events;
            ring.closed_entries.push_back(ClosedEntry {
                seq,
                segment,
                is_last,
                lost: std::mem::take(&mut lost),
                heap_bytes: if is_last { heap_bytes } else { None },
                events,
            });
            if is_last {
                return segment;
            }
        }
    }

    /// The number of the oldest segment the ring still holds an entry of, or of the next one where it
    /// holds none.
    #[must_use]
    pub fn oldest_segment(&self) -> u64 {
        let ring = self.ring.borrow();
        ring.closed_entries
            .front()
            .map_or(ring.last_segment.saturating_add(1), |entry| entry.segment)
    }

    /// The closed entries after `since`, oldest first: at most `max_entries` of them, and no more
    /// than hold `max_events` together, though always one where one is there.
    #[must_use]
    pub fn read_work(&self, since: u64, max_entries: usize, max_events: usize) -> WorkRead {
        let ring = self.ring.borrow();
        let first_held = ring
            .closed_entries
            .front()
            .map_or(ring.last_seq.saturating_add(1), |entry| entry.seq);
        let mut read = WorkRead {
            entries: Vec::new(),
            dropped: first_held.saturating_sub(since.saturating_add(1)),
            has_more: false,
        };
        let mut start = 0_usize;
        let mut taken = 0_usize;
        for entry in &ring.closed_entries {
            let end = start + entry.events;
            if entry.seq > since {
                let fits = taken + entry.events <= max_events || read.entries.is_empty();
                if read.entries.len() == max_entries || !fits {
                    read.has_more = true;
                    break;
                }
                taken += entry.events;
                read.entries.push(WorkEntry {
                    seq: entry.seq,
                    segment: entry.segment,
                    is_last: entry.is_last,
                    lost: entry.lost,
                    heap_bytes: entry.heap_bytes,
                    events: ring.events.range(start..end).copied().collect(),
                });
            }
            start = end;
        }
        read
    }

    /// The subjects from the index `since` on, at most `max` of them.
    #[must_use]
    pub fn read_subjects(&self, since: u32, max: usize) -> Vec<Subject> {
        let ring = self.ring.borrow();
        let since = usize::try_from(since).unwrap_or(usize::MAX);
        ring.subjects
            .iter()
            .skip(since)
            .take(max)
            .copied()
            .collect()
    }
}

/// An event that is being timed. Dropping it writes the event.
#[derive(Debug)]
pub struct OpenWork<'a> {
    track: &'a WorkTrack,
    kind: WorkKind,
    subject: SubjectId,
    depth: u32,
    began: Instant,
}

impl Drop for OpenWork<'_> {
    fn drop(&mut self) {
        let spent = self.began.elapsed();
        self.track.depth.set(self.depth);
        self.track
            .write(self.kind, self.subject, self.depth, self.began, spent);
    }
}
