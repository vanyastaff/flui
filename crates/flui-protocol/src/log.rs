//! The application's log as an agent reads it: the failures a window contained (`window.log`,
//! the `window.log_entry_added` event; a journal of the `window` subject, ADR-0403 §1 rule 4).
//!
//! A FLUI application keeps running through a panic in a view, a callback or a frame: the UI
//! runtime contains it, drops the frame, fills the box of a render object whose paint panicked
//! (ADR-0478) or substitutes an error view, and reports it (ADR-0281,
//! ADR-0287). Once an agent has been handed the window, each report also takes the next sequence
//! number of the window's log journal, from 1, and goes out to the window's subscribers as a
//! `window.log_entry_added` event. The journal holds a bounded number of the latest entries and
//! counts, for a reader, the ones it no longer holds; a reader passes the last `seq` it read as
//! `since` to read only what is new (ADR-0403 §4, "Journals").
//!
//! An entry's `message` and `path` follow the application's failure-detail policy: the panic's
//! text and the element path in a debug build, absent in a release build unless the application
//! asked for them; `site` names a step of the framework or a type of the program and is always
//! kept.

use crate::overlay::SourceLocation;
use crate::tree::WindowId;

vocabulary! {
    /// What an entry records.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum LogEntryKind {
        /// A view's lifecycle hook (`build`, `init_state`, `dispose`, …) panicked; the runtime
        /// recovered at the nearest boundary (an error view in place of a built one) and the
        /// frame went on.
        ViewPanic => "view_panic",
        /// An application callback (a press, a gesture, a post-frame callback, a command)
        /// panicked outside a frame, or the destructor of a view or render object that a frame
        /// removed; the runtime went on.
        CallbackPanic => "callback_panic",
        /// A panic escaped a frame's build, layout, paint or scene step; the frame was dropped.
        FramePanic => "frame_panic",
        /// Sampling the window's input or animation state panicked.
        SamplingPanic => "sampling_panic",
        /// Layout or paint refused the frame with an error; the frame was dropped.
        PipelineError => "pipeline_error",
        /// The GPU device was lost; the frame was dropped while the device is rebuilt.
        DeviceLost => "device_lost",
        /// The GPU refused the frame's work; the frame was dropped and is tried again. `site`
        /// is what it refused: `out_of_memory`, `validation` or `internal`.
        GpuFault => "gpu_fault",
        /// A render object's paint panicked; the frame went on with its box filled and without
        /// its subtree, until the render object is marked again. `site` is `paint` or
        /// `layer_update`, `path` the render object and its ancestors.
        PaintPanic => "paint_panic",
        /// An entry this reader's protocol version does not name.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// One entry of a window's log.
///
/// `{"seq": 3, "kind": "callback_panic", "frame_dropped": false, "message": "count overflowed"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LogEntry {
    /// The entry's number in the window's journal, from 1.
    pub seq: u64,
    /// What it records.
    pub kind: LogEntryKind,
    /// Whether the window's frame was dropped; otherwise the frame went on with the failure
    /// contained.
    pub frame_dropped: bool,
    /// The panic's text or the error's, when the application's failure-detail policy keeps it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub message: Option<String>,
    /// Where it happened: the lifecycle hook (`build`), the frame step (`pipeline`), the paint
    /// site (`layer_update`), the sampling stage (`animation`), what the GPU refused
    /// (`out_of_memory`) or the removed view or render object whose destructor panicked
    /// (`destructor of app::Row`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub site: Option<String>,
    /// For a view's panic, the element path from the view that failed outwards, and where the
    /// view was created; for a render object's paint panic, the render object and its ancestors.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub path: Option<String>,
    /// For a panic, where it was raised, when the application's failure-detail policy keeps it
    /// and the application's debug build could tell.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub panic_location: Option<SourceLocation>,
    /// Whether the panic's text starts with `BUG:`: a framework invariant broke, not the
    /// application's code.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub internal_invariant: bool,
    /// Frames the window has dropped in a row, this one included when it was dropped.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub consecutive_failures: u32,
}

impl LogEntry {
    /// Entry number `seq`, of `kind`, with nothing else known.
    #[must_use]
    pub const fn new(seq: u64, kind: LogEntryKind, frame_dropped: bool) -> Self {
        Self {
            seq,
            kind,
            frame_dropped,
            message: None,
            site: None,
            path: None,
            panic_location: None,
            internal_invariant: false,
            consecutive_failures: 0,
        }
    }

    /// The same entry, with `message`.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// The same entry, at `site`.
    #[must_use]
    pub fn site(mut self, site: impl Into<String>) -> Self {
        self.site = Some(site.into());
        self
    }

    /// The same entry, at the element `path`.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// The same entry, for a panic raised at `location`.
    #[must_use]
    pub fn panic_location(mut self, location: SourceLocation) -> Self {
        self.panic_location = Some(location);
        self
    }

    /// The same entry, a framework invariant's when `internal_invariant`.
    #[must_use]
    pub const fn internal_invariant(mut self, internal_invariant: bool) -> Self {
        self.internal_invariant = internal_invariant;
        self
    }

    /// The same entry, after `consecutive_failures` dropped frames in a row.
    #[must_use]
    pub const fn consecutive_failures(mut self, consecutive_failures: u32) -> Self {
        self.consecutive_failures = consecutive_failures;
        self
    }
}

/// `window.log`: the entries after `since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LogParams {
    /// The window.
    pub window: WindowId,
    /// Entries after this sequence number; every entry still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<u64>,
    /// Entries to answer at most, the oldest first; every entry after `since` the journal still
    /// holds when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_entries: Option<u32>,
}

impl LogParams {
    /// Every entry `window`'s journal still holds.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            since: None,
            max_entries: None,
        }
    }
}

/// What `window.log` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LogJournal {
    /// The entries, oldest first; the last one's `seq` is the next `since`.
    pub entries: Vec<LogEntry>,
    /// Entries after `since` the bounded journal no longer holds.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub dropped: u64,
}

impl LogJournal {
    /// `entries`, oldest first, after `dropped` the journal no longer holds.
    #[must_use]
    pub const fn new(entries: Vec<LogEntry>, dropped: u64) -> Self {
        Self { entries, dropped }
    }
}

/// `window.log_entry_added`: an entry joined the journal `window.log` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LogEntryAdded {
    /// The window.
    pub window: WindowId,
    /// The entry, as the journal holds it.
    pub entry: LogEntry,
}

impl LogEntryAdded {
    /// `entry` joined `window`'s journal.
    #[must_use]
    pub const fn new(window: WindowId, entry: LogEntry) -> Self {
        Self { window, entry }
    }
}
