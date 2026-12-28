//! Events an agent streams after `events.subscribe`, as `{"event": <name>, "params": {…}}`
//! (ADR-0238 §2).
//!
//! An event is named as a method is, `group.name` (ADR-0403 §5): the group is the one whose read
//! returns the state the event reports.
//!
//! A subscription is one hold of one window's lease (ADR-0421 §1), and its events join that lease's
//! one stream, which is bounded: one that overflows gets an `events.gap` saying how many events it
//! missed, never a silently shortened stream. A subscription to the app's events holds nothing
//! in a window: it is the conversation's cursor in the app's log.

use crate::act::JournalSpan;
use crate::dialog::DialogEvent;
use crate::input::JournalEntry;
use crate::log::LogEntryAdded;
use crate::record::{RecordEvent, RecordNativeEvent};
use crate::reload::{CodeVersion, ProcessOutcome};
use crate::trail::TrailSpan;
use crate::tree::{TreeRevision, WindowId};

vocabulary! {
    /// The events a subscriber can ask for; the name is the event's `event` field.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum EventName {
        /// A frame presented, or was skipped.
        #[cfg_attr(feature = "serde", serde(rename = "window.frame"))]
        WindowFrame => "window.frame",
        /// A window opened.
        #[cfg_attr(feature = "serde", serde(rename = "window.opened"))]
        WindowOpened => "window.opened",
        /// A window closed.
        #[cfg_attr(feature = "serde", serde(rename = "window.closed"))]
        WindowClosed => "window.closed",
        /// The tree `window.snapshot` reads has a new revision.
        #[cfg_attr(feature = "serde", serde(rename = "window.snapshot_changed"))]
        WindowSnapshotChanged => "window.snapshot_changed",
        /// An announcement joined the journal `window.announcements` reads.
        #[cfg_attr(feature = "serde", serde(rename = "window.announcement_added"))]
        WindowAnnouncementAdded => "window.announcement_added",
        /// A dialog of the window opened (`window.dialog`).
        #[cfg_attr(feature = "serde", serde(rename = "window.dialog_opened"))]
        WindowDialogOpened => "window.dialog_opened",
        /// A dialog of the window ended.
        #[cfg_attr(feature = "serde", serde(rename = "window.dialog_closed"))]
        WindowDialogClosed => "window.dialog_closed",
        /// An entry joined the journal `window.log` reads: a panic in a view or a callback, or a
        /// dropped frame.
        #[cfg_attr(feature = "serde", serde(rename = "window.log_entry_added"))]
        WindowLogEntryAdded => "window.log_entry_added",
        /// An entry joined the journal `input.journal` reads: one delivered input.
        #[cfg_attr(feature = "serde", serde(rename = "input.entry_added"))]
        InputEntryAdded => "input.entry_added",
        /// The subscriber's queue overflowed. Sent unasked.
        #[cfg_attr(feature = "serde", serde(rename = "events.gap"))]
        EventsGap => "events.gap",
        /// One row of a recording, of its input layer. Sent unasked to the connection that
        /// started it (`recording.start`).
        #[cfg_attr(feature = "serde", serde(rename = "recording.row"))]
        RecordingRow => "recording.row",
        /// One line of a recording's native layer. Sent unasked, as its rows are.
        #[cfg_attr(feature = "serde", serde(rename = "recording.native_line"))]
        RecordingNativeLine => "recording.native_line",
        /// The process applied a version of the code, or failed to (ADR-0393 §5). The
        /// application's, not a window's: a filter that names a window selects none, and a
        /// wait, which watches one window, never sees one.
        #[cfg_attr(feature = "serde", serde(rename = "app.reloaded"))]
        AppReloaded => "app.reloaded",
    }
}

impl EventName {
    /// Whether a conversation is sent the event without asking: a filter that names it selects
    /// nothing, and is refused (ADR-0421 §8).
    #[must_use]
    pub const fn is_sent_unasked(self) -> bool {
        matches!(
            self,
            Self::EventsGap | Self::RecordingRow | Self::RecordingNativeLine
        )
    }
}

/// Which events a wait or a subscription selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EventFilter {
    /// The event.
    pub event: EventName,
    /// The window whose events it selects; absent, the window of the lease the subscription is
    /// asked through.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
}

impl EventFilter {
    /// `event` from the window of the lease the subscription is asked through.
    #[must_use]
    pub const fn new(event: EventName) -> Self {
        Self {
            event,
            window: None,
        }
    }
}

/// `events.subscribe`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SubscribeParams {
    /// The events to stream.
    pub events: Vec<EventFilter>,
}

impl SubscribeParams {
    /// A subscription to the events `events` select.
    #[must_use]
    pub fn new(events: Vec<EventFilter>) -> Self {
        Self { events }
    }
}

hold_number! {
    /// The number of a subscription among those its window took, or among those to the app's
    /// events.
    pub struct SubscriptionNumber;
}

/// A live subscription, which `events.unsubscribe` ends: the window whose events it selects and
/// its number there, or the app's events and its number among the subscriptions to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Subscription {
    /// The window whose events it selects; absent for one that selects the app's events.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
    /// The subscription's number: the window's for a window's subscription, the app's for one to
    /// the app's events.
    pub subscription: SubscriptionNumber,
}

impl Subscription {
    /// Subscription number `subscription` of `window`, or of the app's events when `None`.
    #[must_use]
    pub const fn new(window: Option<WindowId>, subscription: SubscriptionNumber) -> Self {
        Self {
            window,
            subscription,
        }
    }
}

/// `window.frame`: a frame presented, or was skipped. One that was told as presented is told again
/// under its number, as one that was not, where the GPU reports after it that the frame was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FrameEvent {
    /// The window.
    pub window: WindowId,
    /// The frame's number in the window.
    pub frame: u64,
    /// Whether it reached the screen.
    pub presented: bool,
    /// When the backend answered that it presented, or did not, in microseconds of the runtime's
    /// clock; absent where a lost frame is told of. The time since the end of its paint is no part
    /// of its `work`: where the backend's present blocks, it holds the wait for the next vsync.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub time_us: Option<u64>,
    /// What it took: next to nothing for one that shows again what its surface withheld before.
    /// Absent where a lost frame is told of.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub work: Option<FrameWork>,
    /// The entries of the window's input journal that were delivered since the last frame that
    /// presented, and before this one was painted; absent when there are none. A pointer's input
    /// that waits for a frame to show the tree it is for, and all that comes after it, led to the
    /// frame that is painted once it was delivered.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub inputs: Option<JournalSpan>,
    /// The part of the application's trail that was written in that time, by every window: code of
    /// the framework's own may be all there is in it. Absent when nothing was written, and in a
    /// build of the app that keeps no trail.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub trail: Option<TrailSpan>,
}

impl FrameEvent {
    /// Frame `frame` of `window`, with nothing known of what it took or what led to it.
    #[must_use]
    pub const fn new(window: WindowId, frame: u64, presented: bool) -> Self {
        Self {
            window,
            frame,
            presented,
            time_us: None,
            work: None,
            inputs: None,
            trail: None,
        }
    }
}

/// What a frame took on the thread that builds, lays out and paints it, in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FrameWork {
    /// When its build began, on the clock of [`JournalEntry::time_us`].
    pub began_us: u64,
    /// The whole of it, from the start of build to the end of paint: the frame time that
    /// `perf.stop` reports.
    pub took_us: u64,
    /// Its build, animation ticks included.
    pub build_us: u64,
    /// Its layout.
    pub layout_us: u64,
    /// Its paint.
    pub paint_us: u64,
    /// The time to the window's next frame, which one that took longer missed: the display's
    /// refresh period, or several of them where the host saves energy. Absent while the display's
    /// rate is unknown.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub period_us: Option<u64>,
}

impl FrameWork {
    /// Work that began at `began_us` and took `took_us`, with nothing known of its phases.
    #[must_use]
    pub const fn new(began_us: u64, took_us: u64) -> Self {
        Self {
            began_us,
            took_us,
            build_us: 0,
            layout_us: 0,
            paint_us: 0,
            period_us: None,
        }
    }

    /// Whether the frame took longer than `period_us`; `None` while that is unknown.
    #[must_use]
    pub fn is_late(&self) -> Option<bool> {
        self.period_us.map(|period| self.took_us > period)
    }
}

/// `input.entry_added`: one delivered input.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InputEvent {
    /// The window.
    pub window: WindowId,
    /// What was delivered.
    pub entry: JournalEntry,
}

impl InputEvent {
    /// `window` was delivered `entry`.
    #[must_use]
    pub const fn new(window: WindowId, entry: JournalEntry) -> Self {
        Self { window, entry }
    }
}

/// `window.snapshot_changed`: the tree has a new revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SemanticsEvent {
    /// The window.
    pub window: WindowId,
    /// The new revision.
    pub revision: TreeRevision,
}

impl SemanticsEvent {
    /// `window`'s tree published at `revision`.
    #[must_use]
    pub const fn new(window: WindowId, revision: TreeRevision) -> Self {
        Self { window, revision }
    }
}

/// `window.opened` and `window.closed`: a window opened or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WindowEvent {
    /// The window.
    pub window: WindowId,
}

impl WindowEvent {
    /// `window` opened or closed, as the event's name says.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self { window }
    }
}

/// `events.gap`: the subscriber's queue overflowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GapEvent {
    /// Events dropped.
    pub missed: u64,
}

impl GapEvent {
    /// `missed` events dropped.
    #[must_use]
    pub const fn new(missed: u64) -> Self {
        Self { missed }
    }
}

/// One event line: `{"event": "window.frame", "params": {…}}`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "event", content = "params")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Event {
    /// A frame presented, or was skipped; boxed, since what it says of one is larger than most
    /// other events.
    #[cfg_attr(feature = "serde", serde(rename = "window.frame"))]
    WindowFrame(Box<FrameEvent>),
    /// A window opened.
    #[cfg_attr(feature = "serde", serde(rename = "window.opened"))]
    WindowOpened(WindowEvent),
    /// A window closed.
    #[cfg_attr(feature = "serde", serde(rename = "window.closed"))]
    WindowClosed(WindowEvent),
    /// The tree was published.
    #[cfg_attr(feature = "serde", serde(rename = "window.snapshot_changed"))]
    WindowSnapshotChanged(SemanticsEvent),
    /// An announcement was spoken.
    #[cfg_attr(feature = "serde", serde(rename = "window.announcement_added"))]
    WindowAnnouncementAdded(AnnouncementEvent),
    /// A dialog opened.
    #[cfg_attr(feature = "serde", serde(rename = "window.dialog_opened"))]
    WindowDialogOpened(DialogEvent),
    /// A dialog ended.
    #[cfg_attr(feature = "serde", serde(rename = "window.dialog_closed"))]
    WindowDialogClosed(DialogEvent),
    /// An entry joined the window's log journal.
    #[cfg_attr(feature = "serde", serde(rename = "window.log_entry_added"))]
    WindowLogEntryAdded(Box<LogEntryAdded>),
    /// Input was delivered.
    #[cfg_attr(feature = "serde", serde(rename = "input.entry_added"))]
    InputEntryAdded(InputEvent),
    /// The queue overflowed.
    #[cfg_attr(feature = "serde", serde(rename = "events.gap"))]
    EventsGap(GapEvent),
    /// A recording's row, boxed: a row is larger than every other event.
    #[cfg_attr(feature = "serde", serde(rename = "recording.row"))]
    RecordingRow(Box<RecordEvent>),
    /// A line of a recording's native stream, boxed as a row is.
    #[cfg_attr(feature = "serde", serde(rename = "recording.native_line"))]
    RecordingNativeLine(Box<RecordNativeEvent>),
    /// The process applied a version of the code, or failed to.
    #[cfg_attr(feature = "serde", serde(rename = "app.reloaded"))]
    AppReloaded(ReloadEvent),
}

impl Event {
    /// Which event this is.
    #[must_use]
    pub const fn name(&self) -> EventName {
        match self {
            Self::WindowFrame(_) => EventName::WindowFrame,
            Self::WindowOpened(_) => EventName::WindowOpened,
            Self::WindowClosed(_) => EventName::WindowClosed,
            Self::WindowSnapshotChanged(_) => EventName::WindowSnapshotChanged,
            Self::WindowAnnouncementAdded(_) => EventName::WindowAnnouncementAdded,
            Self::WindowDialogOpened(_) => EventName::WindowDialogOpened,
            Self::WindowDialogClosed(_) => EventName::WindowDialogClosed,
            Self::WindowLogEntryAdded(_) => EventName::WindowLogEntryAdded,
            Self::InputEntryAdded(_) => EventName::InputEntryAdded,
            Self::EventsGap(_) => EventName::EventsGap,
            Self::RecordingRow(_) => EventName::RecordingRow,
            Self::RecordingNativeLine(_) => EventName::RecordingNativeLine,
            Self::AppReloaded(_) => EventName::AppReloaded,
        }
    }
}

/// `app.reloaded`: what the process did with a version of the code (ADR-0393 §5). It names no
/// window: the outcome is the application's.
///
/// `{"version": {"layout": 1, "revision": 2}, "outcome": {"kind": "reassembled"}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReloadEvent {
    /// The version the outcome is for.
    pub version: CodeVersion,
    /// What the process did with it.
    pub outcome: ProcessOutcome,
}

impl ReloadEvent {
    /// The process came to `outcome` with `version`.
    #[must_use]
    pub const fn new(version: CodeVersion, outcome: ProcessOutcome) -> Self {
        Self { version, outcome }
    }
}

vocabulary! {
    /// How an announcement interrupts what assistive technology is saying.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum AnnouncementUrgency {
        /// Spoken once the user is idle.
        Polite => "polite",
        /// Spoken at once, interrupting.
        Assertive => "assertive",
    }
}

/// One announcement the window delivered to assistive technology.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Announcement {
    /// Its place in the window's announcement journal, from 1.
    pub seq: u64,
    /// How it interrupts.
    pub urgency: AnnouncementUrgency,
    /// What was said.
    pub message: String,
    /// The revision of the tree whose publication delivered it.
    pub revision: TreeRevision,
}

impl Announcement {
    /// Announcement `seq`: `message` at `urgency`, delivered with `revision`.
    #[must_use]
    pub fn new(
        seq: u64,
        urgency: AnnouncementUrgency,
        message: impl Into<String>,
        revision: TreeRevision,
    ) -> Self {
        Self {
            seq,
            urgency,
            message: message.into(),
            revision,
        }
    }
}

/// `window.announcements`: the announcements after `since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnnouncementsParams {
    /// The window.
    pub window: WindowId,
    /// Announcements after this sequence number; every one still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<u64>,
    /// Announcements to answer at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_entries: Option<u32>,
}

impl AnnouncementsParams {
    /// Every announcement `window` still holds.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            since: None,
            max_entries: None,
        }
    }

    /// Only the announcements after `seq`.
    #[must_use]
    pub const fn since(mut self, seq: u64) -> Self {
        self.since = Some(seq);
        self
    }

    /// At most `max` announcements.
    #[must_use]
    pub const fn max_entries(mut self, max: u32) -> Self {
        self.max_entries = Some(max);
        self
    }
}

/// What `window.announcements` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnnouncementJournal {
    /// The announcements, oldest first.
    pub entries: Vec<Announcement>,
    /// Announcements after `since` the bounded journal no longer holds.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub dropped: u64,
}

impl AnnouncementJournal {
    /// `entries`, oldest first, after `dropped` the journal no longer holds.
    #[must_use]
    pub const fn new(entries: Vec<Announcement>, dropped: u64) -> Self {
        Self { entries, dropped }
    }
}

/// `window.announcement_added`: the window spoke an announcement.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnnouncementEvent {
    /// The window.
    pub window: WindowId,
    /// What it said.
    pub announcement: Announcement,
}

impl AnnouncementEvent {
    /// `window` spoke `announcement`.
    #[must_use]
    pub const fn new(window: WindowId, announcement: Announcement) -> Self {
        Self {
            window,
            announcement,
        }
    }
}
