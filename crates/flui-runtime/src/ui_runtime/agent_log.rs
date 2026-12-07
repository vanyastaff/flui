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

#[cfg(test)]
mod tests {
    use std::panic::AssertUnwindSafe;

    use flui_foundation::PresentationAddress;
    use flui_protocol::log::{LogEntryKind, LogJournal, LogParams};

    use super::ENTRIES_HELD;
    use crate::frame_failure::{FrameFailureDetail, FrameFailureHandler};
    use crate::ui_runtime::UiRuntime;

    /// A test runtime whose failures keep their text, and the address of its window.
    fn runtime() -> (UiRuntime, PresentationAddress) {
        let ui_runtime = UiRuntime::for_test();
        ui_runtime.set_frame_failure_detail(FrameFailureDetail::Verbatim);
        let address = PresentationAddress {
            ui_runtime_id: ui_runtime.id(),
            presentation_id: ui_runtime.presentation_id(),
        };
        (ui_runtime, address)
    }

    /// What `log.journal` answers for the runtime's window, after `since`, at most `max`.
    fn read(ui_runtime: &UiRuntime, since: Option<u64>, max: Option<u32>) -> LogJournal {
        let id = ui_runtime.presentation_id();
        let state = ui_runtime
            .presentations
            .get(id)
            .expect("the runtime's window is open");
        let mut params = LogParams::new(super::super::agent::window_of(id));
        params.since = since;
        params.max_entries = max;
        super::read(state, &params)
    }

    /// The host reports a callback panic it contained: once an agent holds the window, the log
    /// holds it with its text; before, nothing is kept for an agent that comes later.
    #[test]
    fn a_contained_callback_panic_is_an_entry_once_an_agent_holds_the_window() {
        let (ui_runtime, address) = runtime();
        ui_runtime.report_contained_panic(address, &"before the agent");
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id)
            .expect("the window is open");
        assert_eq!(read(&ui_runtime, None, None), LogJournal::default());

        ui_runtime.report_contained_panic(address, &"the press failed");

        let journal = read(&ui_runtime, None, None);
        assert_eq!(journal.dropped, 0);
        let [entry] = journal.entries.as_slice() else {
            panic!("one entry: {journal:?}");
        };
        assert_eq!(
            (entry.seq, entry.kind, entry.frame_dropped),
            (1, LogEntryKind::CallbackPanic, false)
        );
        assert_eq!(entry.message.as_deref(), Some("the press failed"));
        assert_eq!(entry.site, None);
        assert_eq!(entry.path, None);
        assert!(!entry.internal_invariant);
    }

    /// The text of a redacting runtime stays out of the entry, and a `BUG:` panic is a broken
    /// invariant.
    #[test]
    fn an_entry_keeps_only_the_text_the_runtime_keeps() {
        let (ui_runtime, address) = runtime();
        ui_runtime.set_frame_failure_detail(FrameFailureDetail::Redacted);
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id)
            .expect("the window is open");

        ui_runtime.report_contained_panic(address, &"BUG: a secret invariant");

        let journal = read(&ui_runtime, None, None);
        let [entry] = journal.entries.as_slice() else {
            panic!("one entry: {journal:?}");
        };
        assert_eq!(entry.message, None);
        assert!(entry.internal_invariant);
    }

    /// The entry is written before the application's handler runs: a handler that panics does
    /// not keep it from the agent.
    #[test]
    fn a_handler_that_panics_does_not_keep_the_entry_from_the_agent() {
        let (ui_runtime, address) = runtime();
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(|_| {
            panic!("the handler failed")
        })));
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id)
            .expect("the window is open");

        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the test catches the handler's panic the report resumes"
        )]
        let reported = std::panic::catch_unwind(AssertUnwindSafe(|| {
            ui_runtime.report_contained_panic(address, &"the press failed");
        }));
        if let Err(payload) = reported {
            flui_foundation::panic::discard_payload(payload);
        }

        let journal = read(&ui_runtime, None, None);
        assert_eq!(
            journal
                .entries
                .iter()
                .map(|entry| entry.message.as_deref())
                .collect::<Vec<_>>(),
            [Some("the press failed")]
        );
    }

    /// The journal keeps the latest entries and counts the ones it let go; `since` and
    /// `max_entries` page through what it holds.
    #[test]
    fn the_journal_holds_the_latest_entries_and_counts_the_rest() {
        let (ui_runtime, address) = runtime();
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id)
            .expect("the window is open");
        let reported = ENTRIES_HELD + 2;
        for _ in 0..reported {
            ui_runtime.report_contained_panic(address, &"again");
        }
        let last = u64::try_from(reported).expect("a small count");

        let journal = read(&ui_runtime, None, None);
        assert_eq!(journal.dropped, 2, "the two oldest went");
        assert_eq!(journal.entries.len(), ENTRIES_HELD);
        assert_eq!(journal.entries[0].seq, 3);
        assert_eq!(journal.entries[ENTRIES_HELD - 1].seq, last);

        let seqs = |journal: &LogJournal| {
            journal
                .entries
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<u64>>()
        };
        let behind = read(&ui_runtime, Some(1), Some(1));
        assert_eq!((behind.dropped, seqs(&behind)), (1, vec![3]));
        let page = read(&ui_runtime, Some(last - 3), Some(2));
        assert_eq!((page.dropped, seqs(&page)), (0, vec![last - 2, last - 1]));
        let caught_up = read(&ui_runtime, Some(last), None);
        assert_eq!(caught_up, LogJournal::default());
        let ahead = read(&ui_runtime, Some(last + 5), None);
        assert_eq!(ahead, LogJournal::default());
    }
}
