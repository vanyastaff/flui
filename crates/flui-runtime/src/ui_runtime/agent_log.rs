//! A window's log as an agent reads it (`window.log`, the `window.log_entry_added` event): the
//! failures the window contained.
//!
//! Once an agent has been handed the window ([`UiRuntime::dev_agent_window`](super::UiRuntime::dev_agent_window)), every
//! [`FrameFailureReport`] the runtime makes for it is journaled before the application's handler
//! sees it: a report the runtime delivers at once where it is delivered, and a sampling report
//! where the pass queues it. Each entry takes the next sequence number, from 1, as it is queued
//! for the window's subscribers as a `window.log_entry_added` event. Their wakers run where the
//! report is delivered: at once for an immediate report, and after the pass and the owner
//! checkout for a sampling report. The journal holds the last [`ENTRIES_HELD`] and counts, for a reader, the
//! ones it no longer holds.
//!
//! The text an entry carries is the text the runtime's [`FrameFailureDetail`] keeps: what
//! `tracing` reports, never more.

use std::collections::VecDeque;

use flui_protocol::events::Event;
use flui_protocol::log::{LogEntry, LogEntryAdded, LogEntryKind, LogJournal, LogParams};
use flui_protocol::overlay::SourceLocation;

use super::agent_events::ReaderWakes;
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
    /// The entry `report` makes, numbered next. Nothing is kept until [`Self::keep`] takes it,
    /// so an entry that fails to build or to be queued for the stream leaves no gap.
    fn next_entry(&self, report: &FrameFailureReport, detail: FrameFailureDetail) -> LogEntry {
        let seq = self
            .last
            .checked_add(1)
            .expect("BUG: a window journals fewer than 2^64 entries");
        entry_of(seq, report, detail)
    }

    /// Keeps `entry`, the one [`Self::next_entry`] built last.
    fn keep(&mut self, entry: LogEntry) {
        debug_assert_eq!(entry.seq, self.last + 1, "BUG: entries are kept in order");
        self.last = entry.seq;
        if self.held.len() == ENTRIES_HELD {
            self.held.pop_front();
        }
        self.held.push_back(entry);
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
            self.held
                .iter()
                .skip(skip)
                .take(max)
                .cloned()
                .collect::<Vec<LogEntry>>(),
            dropped,
        )
    }
}

/// The wire record of `report`, numbered `seq`, with the text `detail` keeps.
fn entry_of(seq: u64, report: &FrameFailureReport, detail: FrameFailureDetail) -> LogEntry {
    let frame_dropped = matches!(report.disposition, FailureDisposition::FrameDropped);
    let (kind, message, site, path, internal_invariant, panic_location) = match &report.kind {
        FrameFailureKind::RecoveredPanic {
            hook,
            message,
            internal_invariant,
            panic_location,
            context,
            ..
        } => (
            LogEntryKind::ViewPanic,
            kept(message),
            Some(hook.to_string()),
            kept(&detail.context_text(context)).filter(|path| !path.is_empty()),
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::PaintPanic {
            site,
            message,
            internal_invariant,
            panic_location,
            context,
            ..
        } => (
            LogEntryKind::PaintPanic,
            kept(message),
            Some(site.to_string()),
            kept(&detail.context_text(context)).filter(|path| !path.is_empty()),
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::CallbackPanic {
            message,
            internal_invariant,
            panic_location,
        } => (
            LogEntryKind::CallbackPanic,
            kept(message),
            None,
            None,
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::DestructorPanic {
            destroyed,
            message,
            internal_invariant,
            panic_location,
        } => (
            LogEntryKind::CallbackPanic,
            kept(message),
            Some(format!("destructor of {destroyed}")),
            None,
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::SegmentPanic {
            message,
            phase,
            internal_invariant,
            panic_location,
        } => (
            LogEntryKind::FramePanic,
            kept(message),
            Some(segment_name(*phase).to_owned()),
            None,
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::SamplingPanic {
            first,
            message,
            internal_invariant,
            panic_location,
            ..
        } => (
            LogEntryKind::SamplingPanic,
            kept(message),
            Some(sampling_name(first.stage).to_owned()),
            None,
            *internal_invariant,
            panic_location.as_ref(),
        ),
        FrameFailureKind::Pipeline { error } => (
            LogEntryKind::PipelineError,
            kept(&detail.pipeline_text(error)),
            None,
            None,
            false,
            None,
        ),
        FrameFailureKind::DeviceLost { .. } => {
            (LogEntryKind::DeviceLost, None, None, None, false, None)
        }
        FrameFailureKind::GpuFault { fault } => (
            LogEntryKind::GpuFault,
            None,
            Some(fault.name().to_owned()),
            None,
            false,
            None,
        ),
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
    // The report already applied the failure-detail policy to the location.
    if let Some(location) = panic_location {
        entry = entry.panic_location(SourceLocation::new(
            location.file().to_owned(),
            location.line(),
            location.column(),
        ));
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

/// Journals `report` for `state`'s agent, once one has been handed the window, and queues the
/// entry for the window's subscribers. The entry is kept only once its event is queued, so the
/// journal and the stream hold the same entries. Their wakers are left to the caller, which runs
/// them where a reader's code may run; `None` where no agent holds the window.
pub(super) fn journal(
    state: &PresentationState,
    report: &FrameFailureReport,
    detail: FrameFailureDetail,
) -> Option<ReaderWakes> {
    let entry = state
        .dev_agent
        .borrow()
        .as_ref()?
        .log
        .next_entry(report, detail);
    let window = super::agent::window_of(state.id());
    let wakes = state.publish_agent_event(&Event::WindowLogEntryAdded(Box::new(
        LogEntryAdded::new(window, entry.clone()),
    )));
    if let Some(slot) = state.dev_agent.borrow_mut().as_mut() {
        slot.log.keep(entry);
    }
    Some(wakes)
}

/// What `window.log` answers for `state`.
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
    use flui_foundation::panic::PanicLocation;
    use flui_foundation::testing::CountingWaker;
    use flui_foundation::trail::Trail;
    use flui_foundation::{TreeContext, TreeError};
    use flui_protocol::events::{Event, EventFilter, EventName};
    use flui_protocol::log::{LogEntryKind, LogJournal, LogParams};
    use flui_protocol::overlay::SourceLocation;
    use flui_rendering::error::RenderError;

    use super::ENTRIES_HELD;
    use crate::frame_failure::{
        DeviceRecovery, FailureDisposition, FrameFailureDetail, FrameFailureHandler,
        FrameFailureKind, FrameFailureReport, PaintPanicSite, PanicText, SamplingFailure,
        SamplingFailureOrigin, SamplingStage, SegmentPhase,
    };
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

    /// What `window.log` answers for the runtime's window, after `since`, at most `max`.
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
    /// holds it with its text and the line it was raised at; before, nothing is kept for an agent
    /// that comes later.
    #[test]
    fn a_contained_callback_panic_is_an_entry_once_an_agent_holds_the_window() {
        let (ui_runtime, address) = runtime();
        ui_runtime.report_contained_panic(address, &"before the agent", None);
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id, &Trail::new())
            .expect("the window is open");
        assert_eq!(read(&ui_runtime, None, None), LogJournal::default());

        let raised = PanicLocation::new("src/press.rs", 12, 5);
        ui_runtime.report_contained_panic(address, &"the press failed", Some(&raised));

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
        assert_eq!(
            entry.panic_location,
            Some(SourceLocation::new("src/press.rs".to_owned(), 12, 5))
        );
    }

    /// The text and the line of a redacting runtime stay out of the entry, and a `BUG:` panic is a
    /// broken invariant.
    #[test]
    fn an_entry_keeps_only_the_text_the_runtime_keeps() {
        let (ui_runtime, address) = runtime();
        ui_runtime.set_frame_failure_detail(FrameFailureDetail::Redacted);
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id, &Trail::new())
            .expect("the window is open");

        let raised = PanicLocation::new("src/secret.rs", 7, 9);
        ui_runtime.report_contained_panic(address, &"BUG: a secret invariant", Some(&raised));

        let journal = read(&ui_runtime, None, None);
        let [entry] = journal.entries.as_slice() else {
            panic!("one entry: {journal:?}");
        };
        assert_eq!(entry.message, None);
        assert!(entry.internal_invariant);
        assert_eq!(
            entry.panic_location, None,
            "a redacting runtime names no line"
        );
    }

    /// A handler that panics leaves the entry in the journal.
    #[test]
    fn a_handler_that_panics_does_not_keep_the_entry_from_the_agent() {
        let (ui_runtime, address) = runtime();
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(|_| {
            panic!("the handler failed")
        })));
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id, &Trail::new())
            .expect("the window is open");

        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the test catches the handler's panic the report resumes"
        )]
        let reported = std::panic::catch_unwind(AssertUnwindSafe(|| {
            ui_runtime.report_contained_panic(address, &"the press failed", None);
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
            .dev_agent_window(address.presentation_id, &Trail::new())
            .expect("the window is open");
        let reported = ENTRIES_HELD + 2;
        for _ in 0..reported {
            ui_runtime.report_contained_panic(address, &"again", None);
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

    /// A report for the runtime's window.
    fn report(
        address: PresentationAddress,
        kind: FrameFailureKind,
        disposition: FailureDisposition,
        consecutive_failures: u32,
    ) -> FrameFailureReport {
        FrameFailureReport {
            address,
            kind,
            disposition,
            consecutive_failures,
        }
    }

    /// A sampling failure of the haptic delivery stage.
    fn sampling_panic(message: &str) -> FrameFailureKind {
        FrameFailureKind::SamplingPanic {
            first: SamplingFailure {
                stage: SamplingStage::HapticDelivery,
                origin: SamplingFailureOrigin::Delivery,
            },
            blocking: None,
            admitted_attempt: false,
            message: PanicText::Verbatim(message.into()),
            internal_invariant: false,
            panic_location: None,
        }
    }

    /// Each kind of failure is an entry of its kind, naming the segment or stage that failed,
    /// with the frame it dropped and the streak it is part of; the text a pipeline error is
    /// formatted into is kept only where the runtime keeps text.
    #[test]
    fn each_kind_of_failure_is_an_entry_of_its_kind() {
        let (_ui_runtime, address) = runtime();
        let pipeline_error = || {
            TreeError::new(
                RenderError::InvalidConstraints {
                    render_object: "RenderProbeBox",
                    reason: "needs a bounded width",
                },
                TreeContext::default(),
            )
        };
        let pipeline_text = pipeline_error().to_string();
        let cases = [
            (
                FrameFailureKind::SegmentPanic {
                    message: PanicText::Verbatim("BUG: the scene broke".into()),
                    phase: SegmentPhase::Scene,
                    internal_invariant: true,
                    panic_location: None,
                },
                FrameFailureDetail::Verbatim,
                (
                    LogEntryKind::FramePanic,
                    Some("scene"),
                    Some("BUG: the scene broke"),
                    true,
                ),
            ),
            (
                sampling_panic("the haptic failed"),
                FrameFailureDetail::Verbatim,
                (
                    LogEntryKind::SamplingPanic,
                    Some("haptic_delivery"),
                    Some("the haptic failed"),
                    false,
                ),
            ),
            (
                FrameFailureKind::Pipeline {
                    error: pipeline_error(),
                },
                FrameFailureDetail::Verbatim,
                (
                    LogEntryKind::PipelineError,
                    None,
                    Some(pipeline_text.as_str()),
                    false,
                ),
            ),
            (
                FrameFailureKind::Pipeline {
                    error: pipeline_error(),
                },
                FrameFailureDetail::Redacted,
                (LogEntryKind::PipelineError, None, None, false),
            ),
            (
                FrameFailureKind::CallbackPanic {
                    message: PanicText::Verbatim("the press failed".into()),
                    internal_invariant: false,
                    panic_location: None,
                },
                FrameFailureDetail::Verbatim,
                (
                    LogEntryKind::CallbackPanic,
                    None,
                    Some("the press failed"),
                    false,
                ),
            ),
            (
                FrameFailureKind::DestructorPanic {
                    destroyed: "app::Row",
                    message: PanicText::Redacted,
                    internal_invariant: false,
                    panic_location: None,
                },
                FrameFailureDetail::Redacted,
                (
                    LogEntryKind::CallbackPanic,
                    Some("destructor of app::Row"),
                    None,
                    false,
                ),
            ),
            (
                FrameFailureKind::DeviceLost {
                    recovery: DeviceRecovery::Pending,
                },
                FrameFailureDetail::Verbatim,
                (LogEntryKind::DeviceLost, None, None, false),
            ),
            (
                FrameFailureKind::GpuFault {
                    fault: flui_foundation::GpuFault::OutOfMemory,
                },
                FrameFailureDetail::Verbatim,
                (LogEntryKind::GpuFault, Some("out_of_memory"), None, false),
            ),
        ];
        for (seq, (kind, detail, (entry_kind, site, message, invariant))) in (1_u64..).zip(cases) {
            let dropped = !matches!(
                kind,
                FrameFailureKind::SamplingPanic { .. }
                    | FrameFailureKind::CallbackPanic { .. }
                    | FrameFailureKind::DestructorPanic { .. }
            );
            let disposition = if dropped {
                FailureDisposition::FrameDropped
            } else {
                FailureDisposition::Contained
            };
            let entry = super::entry_of(seq, &report(address, kind, disposition, 3), detail);
            assert_eq!(
                (
                    entry.seq,
                    entry.kind,
                    entry.site.as_deref(),
                    entry.message.as_deref(),
                    entry.internal_invariant,
                    entry.frame_dropped,
                    entry.consecutive_failures,
                    entry.path.as_deref(),
                ),
                (seq, entry_kind, site, message, invariant, dropped, 3, None),
            );
        }

        // A render object's paint panic is contained in its node: the entry names its site and
        // its path, and keeps its text only where the runtime keeps text.
        let render_id = flui_foundation::RenderId::new(5);
        let context = TreeContext::new(
            [flui_foundation::PathEntry::new(
                "RenderTrip",
                render_id.into(),
            )],
            flui_foundation::CreationSite::here(),
        );
        let path = context.to_string();
        let paint_panic = |site, context: &TreeContext| FrameFailureKind::PaintPanic {
            render_object: "RenderTrip",
            render_id,
            site,
            message: PanicText::Verbatim("BUG: the trip failed".into()),
            internal_invariant: true,
            panic_location: None,
            context: context.clone(),
            unreported: 0,
        };
        let paint_cases = [
            (
                paint_panic(PaintPanicSite::Paint, &context),
                FrameFailureDetail::Verbatim,
                (
                    Some("paint"),
                    Some("BUG: the trip failed"),
                    Some(path.as_str()),
                ),
            ),
            (
                paint_panic(PaintPanicSite::LayerUpdate, &context),
                FrameFailureDetail::Verbatim,
                (
                    Some("layer_update"),
                    Some("BUG: the trip failed"),
                    Some(path.as_str()),
                ),
            ),
            (
                paint_panic(PaintPanicSite::Paint, &TreeContext::default()),
                FrameFailureDetail::Verbatim,
                (Some("paint"), Some("BUG: the trip failed"), None),
            ),
        ];
        for (seq, (kind, detail, (site, message, path))) in (1_u64..).zip(paint_cases) {
            let entry = super::entry_of(
                seq,
                &report(address, kind, FailureDisposition::Contained, 0),
                detail,
            );
            assert_eq!(
                (
                    entry.kind,
                    entry.site.as_deref(),
                    entry.message.as_deref(),
                    entry.internal_invariant,
                    entry.frame_dropped,
                    entry.path.as_deref(),
                ),
                (LogEntryKind::PaintPanic, site, message, true, false, path),
            );
        }
    }

    /// A sampling failure is an entry as the pass queues it, but the readers of its event are
    /// woken only as the report is delivered, after the pass and the owner checkout.
    #[test]
    fn a_queued_sampling_failure_wakes_its_readers_only_when_delivered() {
        let (ui_runtime, address) = runtime();
        let window = ui_runtime
            .leased_window(address.presentation_id)
            .expect("the window is open");
        let mut subscribed = window
            .call::<flui_protocol::method::EventsSubscribe>(
                flui_protocol::events::SubscribeParams::new(vec![EventFilter::new(
                    EventName::WindowLogEntryAdded,
                )]),
            )
            .expect("the inbox has room");
        let _report = ui_runtime.drain_commands();
        subscribed
            .try_take()
            .expect("the owner answered at the drain")
            .expect("the window admits the subscription");
        let events = window.stream();
        let woken = CountingWaker::new().shared();
        events.register(&woken.waker());
        let state = ui_runtime
            .presentations
            .get(address.presentation_id)
            .expect("the runtime's window is open");

        ui_runtime.queue_sampling_failure(state, sampling_panic("the haptic failed"));

        let journal = read(&ui_runtime, None, None);
        assert_eq!(
            journal
                .entries
                .iter()
                .map(|entry| (entry.seq, entry.kind))
                .collect::<Vec<_>>(),
            [(1, LogEntryKind::SamplingPanic)]
        );
        assert_eq!(woken.count(), 0, "no reader's code runs inside the pass");

        ui_runtime.take_pending_sampling_reports().deliver();

        assert_eq!(woken.count(), 1, "the delivery wakes the reader");
        let Some(Event::WindowLogEntryAdded(added)) = events.try_next() else {
            panic!("the entry was queued for the reader");
        };
        assert_eq!(added.entry, journal.entries[0]);
    }

    /// A journal that fails is contained: the report still reaches its handler, and the next
    /// entry takes the number the failed one would have, so the journal has no gap.
    #[test]
    fn a_journal_that_fails_lets_the_report_reach_its_handler() {
        let (ui_runtime, address) = runtime();
        let handled = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&handled);
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })));
        let _window = ui_runtime
            .dev_agent_window(address.presentation_id, &Trail::new())
            .expect("the window is open");
        let state = ui_runtime
            .presentations
            .get(address.presentation_id)
            .expect("the runtime's window is open");

        {
            // The slot is borrowed, so the journal's read of it panics.
            let _held = state.dev_agent.borrow_mut();
            ui_runtime.report_contained_panic(address, &"while the slot is borrowed", None);
        }
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(read(&ui_runtime, None, None), LogJournal::default());

        ui_runtime.report_contained_panic(address, &"the next one", None);
        let journal = read(&ui_runtime, None, None);
        assert_eq!(
            journal
                .entries
                .iter()
                .map(|entry| (entry.seq, entry.message.as_deref()))
                .collect::<Vec<_>>(),
            [(1, Some("the next one"))]
        );
    }

    /// Records the `panic` field of each event it sees.
    #[derive(Clone, Default)]
    struct PanicFields(std::sync::Arc<flui_foundation::sync::CrossThreadMutex<Vec<String>>>);

    impl tracing::field::Visit for &PanicFields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "panic" {
                self.0.lock().push(format!("{value:?}"));
            }
        }
    }

    impl tracing::Subscriber for PanicFields {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut &*self);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// The trace of a journal that panicked keeps the panic's text under `Verbatim` and only
    /// the redaction marker under `Redacted`, as the report it failed to journal does.
    #[test]
    fn a_journal_panic_is_traced_under_the_reports_detail_policy() {
        for (detail, keeps_text) in [
            (FrameFailureDetail::Verbatim, true),
            (FrameFailureDetail::Redacted, false),
        ] {
            let (ui_runtime, address) = runtime();
            ui_runtime.set_frame_failure_detail(detail);
            let _window = ui_runtime
                .dev_agent_window(address.presentation_id, &Trail::new())
                .expect("the window is open");
            let state = ui_runtime
                .presentations
                .get(address.presentation_id)
                .expect("the runtime's window is open");
            let fields = PanicFields::default();
            tracing::subscriber::with_default(fields.clone(), || {
                tracing::callsite::rebuild_interest_cache();
                // The slot is borrowed, so the journal's read of it panics.
                let _held = state.dev_agent.borrow_mut();
                ui_runtime.report_contained_panic(address, &"while the slot is borrowed", None);
            });
            tracing::callsite::rebuild_interest_cache();
            let fields = fields.0.lock().clone();
            let [text] = fields.as_slice() else {
                panic!("one journal panic is traced under {detail:?}, got {fields:?}");
            };
            if keeps_text {
                assert!(text.contains("borrow"), "{detail:?} keeps the text: {text}");
            } else {
                assert_eq!(text, flui_foundation::diagnostics::REDACTED_VALUE);
            }
        }
    }

    /// Each frame segment and sampling stage has its wire name.
    #[test]
    fn each_segment_and_stage_has_its_wire_name() {
        let segments = [
            (SegmentPhase::Build, "build"),
            (SegmentPhase::Finalize, "finalize"),
            (SegmentPhase::Pipeline, "pipeline"),
            (SegmentPhase::Tail, "tail"),
            (SegmentPhase::Scene, "scene"),
        ];
        for (phase, name) in segments {
            assert_eq!(super::segment_name(phase), name);
        }
        let stages = [
            (SamplingStage::Preparation, "preparation"),
            (SamplingStage::Animation, "animation"),
            (SamplingStage::GestureDeadline, "gesture_deadline"),
            (SamplingStage::DeadlineDiscovery, "deadline_discovery"),
            (SamplingStage::HapticDelivery, "haptic_delivery"),
        ];
        for (stage, name) in stages {
            assert_eq!(super::sampling_name(stage), name);
        }
    }
}
