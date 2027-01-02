//! The time line of a window's frames that a perf span asked for (ADR-0603): what `perf.read`
//! answers.
//!
//! A window keeps one time line while a span of it asked for one (`perf.start` with `timeline`).
//! It is read as three journals, each of entries that never change once written:
//!
//! - `work`: what the window's owners did, in the order it ran. A segment is one run of the
//!   owners in a frame, and its events come as entries of at most 8192 events.
//! - `frames`: what became of each segment's frame, in the order the app learned it.
//! - `subjects`: what the events are about.
//!
//! The app joins nothing: a reader joins a segment to its epoch by `submitted`, an epoch to its
//! frame number by `settled`, and lays the raster steps and GPU passes of an epoch on the axis by
//! their own times.
//!
//! Times are microseconds from the making of the time line, which the answer places on the
//! clock of `window.frame` with `origin_us`.

use crate::tree::WindowId;

vocabulary! {
    /// One of the journals of a window's time line.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum TimelineJournal {
        /// What the owners did.
        Work => "work",
        /// What became of each segment's frame.
        Frames => "frames",
        /// What the events are about.
        Subjects => "subjects",
    }
}

/// `perf.read`: the entries of one journal after `since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TimelineParams {
    /// The window.
    pub window: WindowId,
    /// The journal to read.
    pub journal: TimelineJournal,
    /// Entries after this sequence number; every entry still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<u64>,
    /// Entries to answer at most; 64 when absent, at most 256. An answer also ends before the
    /// entry that would take it past half of the protocol's longest line.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_entries: Option<u32>,
}

impl TimelineParams {
    /// Every entry `journal` of `window`'s time line still holds.
    #[must_use]
    pub const fn new(window: WindowId, journal: TimelineJournal) -> Self {
        Self {
            window,
            journal,
            since: None,
            max_entries: None,
        }
    }

    /// The entries after `since`.
    #[must_use]
    pub const fn since(mut self, since: u64) -> Self {
        self.since = Some(since);
        self
    }

    /// At most `max_entries` entries.
    #[must_use]
    pub const fn max_entries(mut self, max_entries: u32) -> Self {
        self.max_entries = Some(max_entries);
        self
    }
}

/// What `perf.read` answers: the entries of the journal asked for, oldest first, under the
/// journal's name. The last entry's `seq` is the next `since`.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Timeline {
    /// Entries of `work`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub work: Vec<WorkEntry>,
    /// Entries of `frames`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub frames: Vec<FrameFact>,
    /// Entries of `subjects`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub subjects: Vec<WorkSubject>,
    /// How many entries after `since` the journal no longer holds.
    pub dropped: u64,
    /// Whether the journal holds entries after these, left for the next read.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub has_more: bool,
    /// The making of the time line, in microseconds on the clock of `window.frame`'s times.
    pub origin_us: u64,
    /// The time to the window's next frame, in microseconds: the display's refresh period, or several of
    /// them where the host saves energy. Absent while the display's rate is unknown.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub period_us: Option<u64>,
}

impl Timeline {
    /// An answer with no entry, of a time line made at `origin_us`.
    #[must_use]
    pub fn new(origin_us: u64) -> Self {
        Self {
            origin_us,
            ..Self::default()
        }
    }
}

vocabulary! {
    /// What an event of the time line timed.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum WorkKind {
        /// The build of a view.
        Build => "build",
        /// The layout of a render object, its children's included; and the pass around all of them.
        Layout => "layout",
        /// The paint of a render object's own content; and the pass around all of them.
        Paint => "paint",
        /// The whole of a window's run for a frame, over all the others.
        Phase => "phase",
        /// The assembly of what an accessibility reader is told of the tree.
        Semantics => "semantics",
        /// What was painted made the scene that is shown.
        Scene => "scene",
        /// A kind this vocabulary has no name for. One a newer schema added reads as this one.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// Events of one segment, in the order they were written: an event is written as its work ends.
/// The five lists have one length, and the n-th of each is one event.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkEntry {
    /// The entry's number in the journal.
    pub seq: u64,
    /// The segment the events belong to, counted by the time line from 1.
    pub segment: u64,
    /// Whether this is the last entry of its segment.
    pub last: bool,
    /// Events of the segment written before this entry's that the time line no longer holds.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub lost: u32,
    /// The Rust heap held as the segment ended, on its last entry, where the app counts it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub heap_bytes: Option<u64>,
    /// When each event's work began.
    pub began_us: Vec<u64>,
    /// How long each took, to a tenth of a microsecond.
    pub spent_us: Vec<f64>,
    /// What each timed.
    pub kind: Vec<WorkKind>,
    /// How many events were open when each began; 255 for that many and more.
    pub depth: Vec<u8>,
    /// What each was about: the `seq` of an entry of `subjects`.
    pub subject: Vec<u64>,
}

impl WorkEntry {
    /// The entry `seq` of `segment`, with no event yet.
    #[must_use]
    pub fn new(seq: u64, segment: u64, last: bool) -> Self {
        Self {
            seq,
            segment,
            last,
            ..Self::default()
        }
    }

    /// The same entry with one more event.
    pub fn push(&mut self, began_us: u64, spent_us: f64, kind: WorkKind, depth: u8, subject: u64) {
        self.began_us.push(began_us);
        self.spent_us.push(spent_us);
        self.kind.push(kind);
        self.depth.push(depth);
        self.subject.push(subject);
    }
}

/// What an event is about: a view or a render object by its type, or a phase by its name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkSubject {
    /// The entry's number in the journal, which events name it by.
    pub seq: u64,
    /// The type's name, or the phase's.
    pub name: String,
    /// Where a view was created, as `file:line:column`, where its build keeps that.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
}

impl WorkSubject {
    /// The subject `seq`, named `name`.
    #[must_use]
    pub fn new(seq: u64, name: impl Into<String>, created_at: Option<String>) -> Self {
        Self {
            seq,
            name: name.into(),
            created_at,
        }
    }
}

vocabulary! {
    /// What a fact of the `frames` journal says.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum FrameFactKind {
        /// A segment's frame was handed to its sink under an epoch.
        Submitted => "submitted",
        /// The frame of an epoch was counted, under the number `window.frame` tells it by.
        Settled => "settled",
        /// The steps of the raster of an epoch's frame.
        Steps => "steps",
        /// The GPU passes of an epoch's frame.
        Passes => "passes",
    }
}

/// One fact about a frame, written when the app learned it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FrameFact {
    /// The entry's number in the journal.
    pub seq: u64,
    /// What the fact says.
    pub kind: FrameFactKind,
    /// The epoch of the frame. Two sets of steps or passes of one epoch are the frame and its
    /// redraw at a tick of its motion tracks.
    pub epoch: u64,
    /// `submitted`: the segment whose frame it is.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub segment: Option<u64>,
    /// `settled`: the frame's number.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<u64>,
    /// `steps` and `passes`: each step or pass with its times.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub spans: Vec<TimedSpan>,
    /// `passes`: whether every pass of the frame is among them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub complete: Option<bool>,
}

impl FrameFact {
    /// A fact of `kind` about the frame of `epoch`.
    #[must_use]
    pub const fn new(seq: u64, kind: FrameFactKind, epoch: u64) -> Self {
        Self {
            seq,
            kind,
            epoch,
            segment: None,
            frame: None,
            spans: Vec::new(),
            complete: None,
        }
    }
}

/// A raster step or a GPU pass on the time line's axis.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TimedSpan {
    /// The step's name, or the pass's label.
    pub name: String,
    /// When it began.
    pub began_us: u64,
    /// How long it took.
    pub spent_us: u64,
}

impl TimedSpan {
    /// `name` from `began_us` for `spent_us`.
    #[must_use]
    pub fn new(name: impl Into<String>, began_us: u64, spent_us: u64) -> Self {
        Self {
            name: name.into(),
            began_us,
            spent_us,
        }
    }
}
