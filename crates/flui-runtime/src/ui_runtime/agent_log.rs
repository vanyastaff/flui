//! A window's log as an agent reads it (`log.journal`, the `log.entry_added` event): the failures
//! the window contained.
//!
//! Once an agent has been handed the window ([`UiRuntime::dev_agent_window`]), every
//! [`FrameFailureReport`] the runtime delivers for it is journaled where it is delivered, before
//! the application's handler runs, so a handler that panics does not keep the failure from the
//! agent. Each entry takes the next sequence number, from 1, and goes out to the window's
//! subscribers as a `log.entry_added` event. The journal holds the last [`ENTRIES_HELD`] and
//! counts, for a reader, the ones it no longer holds.
//!
//! The text an entry carries is the text the runtime's [`FrameFailureDetail`] keeps: what
//! `tracing` reports, never more.

use std::collections::VecDeque;

use flui_protocol::events::Event;
use flui_protocol::log::{LogEntry, LogEntryAdded, LogEntryKind, LogJournal, LogParams};

use crate::frame_failure::{
    FailureDisposition, FrameFailureDetail, FrameFailureKind, FrameFailureReport, PanicText,
    SamplingStage, SegmentPhase,
};
use crate::presentation::PresentationState;

/// The most entries a window's journal holds. A failure that repeats every frame fills it in
/// a few seconds; the reader learns how many it missed (`dropped`) and the latest ones are kept.
pub(crate) const ENTRIES_HELD: usize = 256;

/// A window's log journal: the entries it still holds, oldest first.
#[derive(Debug, Default)]
pub(crate) struct WindowLog {
    held: VecDeque<LogEntry>,
    /// The sequence number the last entry took; 0 before the first.
    last: u64,
}

impl WindowLog {
    /// Journals `report` as the next entry.
    fn note(&mut self, report: &FrameFailureReport, detail: FrameFailureDetail) -> LogEntry {
        self.last = self
            .last
            .checked_add(1)
            .expect("BUG: a window journals fewer than 2^64 entries");
        let entry = entry_of(self.last, report, detail);
        if self.held.len() == ENTRIES_HELD {
            self.held.pop_front();
        }
        self.held.push_back(entry.clone());
        entry
    }

    /// The entries after `since`, at most `max_entries`, oldest first, with how many after
    /// `since` it no longer holds.
    fn read(&self, since: Option<u64>, max_entries: Option<u32>) -> LogJournal {
        let since = since.unwrap_or(0);
        let first_held = self
            .held
            .front()
            .map_or(self.last.saturating_add(1), |entry| entry.seq);
        let dropped = first_held.saturating_sub(since.saturating_add(1));
        let max = max_entries.map_or(usize::MAX, |max| usize::try_from(max).unwrap_or(usize::MAX));
        // Sequence numbers are consecutive, so the first entry after `since` is found by its
        // offset from the first one held.
        let skip = usize::try_from(since.saturating_add(1).saturating_sub(first_held))
            .unwrap_or(usize::MAX);
        LogJournal::new(
            self.held.iter().skip(skip).take(max).cloned().collect(),
            dropped,
        )
    }
}

/// The wire record of `report`, numbered `seq`, with the text `detail` keeps.
fn entry_of(seq: u64, report: &FrameFailureReport, detail: FrameFailureDetail) -> LogEntry {
    let frame_dropped = matches!(report.disposition, FailureDisposition::FrameDropped);
    let (kind, message, site, path, internal_invariant) = match &report.kind {
        FrameFailureKind::RecoveredPanic {
            hook,
            message,
            internal_invariant,
            context,
            ..
        } => (
            LogEntryKind::ViewPanic,
            kept(message),
            Some(hook.to_string()),
            kept(&detail.context_text(context)).filter(|path| !path.is_empty()),
            *internal_invariant,
        ),
        FrameFailureKind::CallbackPanic {
            message,
            internal_invariant,
        } => (
            LogEntryKind::CallbackPanic,
            kept(message),
            None,
            None,
            *internal_invariant,
        ),
        FrameFailureKind::SegmentPanic {
            message,
            phase,
            internal_invariant,
        } => (
            LogEntryKind::FramePanic,
            kept(message),
            Some(segment_name(*phase).to_owned()),
            None,
            *internal_invariant,
        ),
        FrameFailureKind::SamplingPanic {
            first,
            message,
            internal_invariant,
            ..
        } => (
            LogEntryKind::SamplingPanic,
            kept(message),
            Some(sampling_name(first.stage).to_owned()),
            None,
            *internal_invariant,
        ),
        FrameFailureKind::Pipeline { error } => (
            LogEntryKind::PipelineError,
            kept(&detail.pipeline_text(error)),
            None,
            None,
            false,
        ),
        FrameFailureKind::DeviceLost { .. } => (LogEntryKind::DeviceLost, None, None, None, false),
    };
    let mut entry = LogEntry::new(seq, kind, frame_dropped)
        .internal_invariant(internal_invariant)
        .consecutive_failures(report.consecutive_failures);
    if let Some(message) = message {
        entry = entry.message(message);
    }
    if let Some(site) = site {
        entry = entry.site(site);
    }
    if let Some(path) = path {
        entry = entry.path(path);
    }
    entry
}

/// The text a policy kept; `None` where it kept none.
fn kept(text: &PanicText) -> Option<String> {
    match text {
        PanicText::Verbatim(text) => Some(text.to_string()),
        PanicText::Redacted => None,
    }
}

/// The wire name of a frame segment.
const fn segment_name(phase: SegmentPhase) -> &'static str {
    match phase {
        SegmentPhase::Build => "build",
        SegmentPhase::Finalize => "finalize",
        SegmentPhase::Pipeline => "pipeline",
        SegmentPhase::Tail => "tail",
        SegmentPhase::Scene => "scene",
    }
}

/// The wire name of a sampling stage.
const fn sampling_name(stage: SamplingStage) -> &'static str {
    match stage {
        SamplingStage::Preparation => "preparation",
        SamplingStage::Animation => "animation",
        SamplingStage::GestureDeadline => "gesture_deadline",
        SamplingStage::DeadlineDiscovery => "deadline_discovery",
        SamplingStage::HapticDelivery => "haptic_delivery",
    }
}

/// Journals `report` for `state`'s agent, once one has been handed the window, and sends the
/// entry to the window's subscribers.
pub(super) fn journal(
    state: &PresentationState,
    report: &FrameFailureReport,
    detail: FrameFailureDetail,
) {
    let entry = {
        let mut slot = state.dev_agent.borrow_mut();
        let Some(slot) = slot.as_mut() else {
            return;
        };
        slot.log.note(report, detail)
    };
    let window = super::agent::window_of(state.id());
    state.emit_agent_event(Event::LogEntryAdded(LogEntryAdded::new(window, entry)));
}

/// What `log.journal` answers for `state`.
pub(super) fn read(state: &PresentationState, params: &LogParams) -> LogJournal {
    state
        .dev_agent
        .borrow()
        .as_ref()
        .map_or_default(|slot| slot.log.read(params.since, params.max_entries))
}
