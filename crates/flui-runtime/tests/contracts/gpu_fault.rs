//! A frame whose work the GPU refused reaches the application as a
//! `FrameFailureKind::GpuFault`, whichever way its verdict arrives: inline
//! from the sink, or on the settlement of a queued frame (ADR-0460 §2). The
//! report counts its frame into `consecutive_failures` once, beside the
//! verdict's own report.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::{FrameEpoch, GpuFault, PresentationAddress};
use flui_runtime::frame_failure::{FailureDisposition, FrameFailureHandler, FrameFailureKind};
use flui_runtime::sink::{FrameSettlement, FrameSink, Settled, SubmitVerdict};
use flui_runtime::ui_runtime::UiRuntime;

/// A sink that answers each frame inline with `verdict` and the fault the
/// GPU raised for it, or queues it when `verdict` is `Queued`.
struct Refuses {
    verdict: SubmitVerdict,
    fault: Option<GpuFault>,
    epochs: Vec<FrameEpoch>,
}

impl Refuses {
    fn new(verdict: SubmitVerdict, fault: Option<GpuFault>) -> Self {
        Self {
            verdict,
            fault,
            epochs: Vec::new(),
        }
    }
}

impl FrameSink for Refuses {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 400)
    }

    fn submit(&mut self, epoch: FrameEpoch, _: flui_layer::ScenePublication) -> SubmitVerdict {
        self.epochs.push(epoch);
        self.verdict
    }

    fn take_gpu_fault(&mut self) -> Option<GpuFault> {
        self.fault
    }
}

/// What a report said: its kind, with the fault of a `GpuFault`, and its
/// count of consecutive failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Report {
    Gpu(GpuFault, u32),
    DeviceLost(u32),
    Other(u32),
}

/// The frame-dropping reports a runtime delivered, in order.
type Reported = Rc<RefCell<Vec<Report>>>;

/// A mounted runtime whose frame failure reports land in the returned list.
fn runtime_with_reports() -> (UiRuntime, Reported) {
    let runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("refused"))
        .expect("mount text");
    let reports = Reported::default();
    let seen = Rc::clone(&reports);
    runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        if report.disposition != FailureDisposition::FrameDropped {
            return;
        }
        let count = report.consecutive_failures;
        seen.borrow_mut().push(match report.kind {
            FrameFailureKind::GpuFault { fault, .. } => Report::Gpu(fault, count),
            FrameFailureKind::DeviceLost { .. } => Report::DeviceLost(count),
            _ => Report::Other(count),
        });
    })));
    (runtime, reports)
}

/// Pumps a frame `frame` refresh periods after now, so each pump of a test
/// is past the backoff of the one before.
fn pump(runtime: &mut UiRuntime, sink: &mut Refuses, frame: u32) {
    let now = web_time::Instant::now() + std::time::Duration::from_secs(u64::from(frame) + 1);
    let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), sink);
}

/// An inline verdict carrying a fault is reported beside the verdict's own
/// report, and the frame counts once into the streak both carry: a retried
/// frame, which no other report counts, is counted by the fault's report; a
/// failed frame and a lost device count it themselves; a presented frame
/// counts nothing.
///
/// Red-check: pass `false` for `uncounted` in `settle_pending_frame` and the retried frames
/// report 0.
/// ```diff
/// src/ui_runtime/settlement.rs
/// -            let uncounted = !shown_on_screen && producer.frame_failure_streak() == streak_before;
/// +            let uncounted = false;
/// ```
/// Red-check: count every fault's frame and the lost device's two reports disagree.
/// ```diff
/// src/ui_runtime/settlement.rs
/// -            let uncounted = !shown_on_screen && producer.frame_failure_streak() == streak_before;
/// +            let uncounted = true;
/// ```
#[test]
fn each_verdict_with_a_gpu_fault_reports_it_with_the_frames_count() {
    use GpuFault::{Internal, OutOfMemory, Validation};
    for (verdict, fault, frames, expected) in [
        (
            SubmitVerdict::Retry,
            OutOfMemory,
            2,
            &[Report::Gpu(OutOfMemory, 1), Report::Gpu(OutOfMemory, 2)][..],
        ),
        (
            SubmitVerdict::Failed,
            Validation,
            1,
            &[Report::Gpu(Validation, 1)][..],
        ),
        (
            SubmitVerdict::DeviceLost,
            Validation,
            1,
            &[Report::DeviceLost(1), Report::Gpu(Validation, 1)][..],
        ),
        (
            SubmitVerdict::Presented,
            Internal,
            1,
            &[Report::Gpu(Internal, 0)][..],
        ),
    ] {
        let (mut runtime, reports) = runtime_with_reports();
        let mut sink = Refuses::new(verdict, Some(fault));
        for frame in 0..frames {
            pump(&mut runtime, &mut sink, frame);
        }
        assert_eq!(sink.epochs.len(), frames as usize, "{verdict:?}");
        assert_eq!(&reports.borrow()[..], expected, "{verdict:?}");
    }
}

/// The settlement of a queued frame carries the fault the raster side read,
/// and the runtime reports it beside the verdict's own consequences.
#[test]
fn a_settlement_carrying_a_gpu_fault_delivers_gpu_fault() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses::new(SubmitVerdict::Queued, None);
    pump(&mut runtime, &mut sink, 0);
    let [epoch] = sink.epochs[..] else {
        panic!("one frame was submitted, got {:?}", sink.epochs);
    };
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    assert_eq!(
        runtime.settle_frame(
            FrameSettlement::new(address, epoch, SubmitVerdict::Retry)
                .fault(Some(GpuFault::Validation))
        ),
        Settled::Applied
    );
    assert_eq!(
        &reports.borrow()[..],
        [Report::Gpu(GpuFault::Validation, 1)]
    );
    assert!(runtime.needs_redraw(), "the refused frame is retried");
}

/// A frame the sink refused without a GPU fault reports none.
#[test]
fn a_refused_frame_without_a_fault_reports_no_gpu_fault() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses::new(SubmitVerdict::Retry, None);
    pump(&mut runtime, &mut sink, 0);
    assert_eq!(sink.epochs.len(), 1, "the frame reached the sink");
    assert_eq!(&reports.borrow()[..], []);
}

/// A late GPU fault answer for an already-settled shown frame restores the
/// consecutive failure streak across optimistic commits, reports
/// `FrameFailureKind::GpuFault` (after `DeviceLost` on a lost device), arms a
/// redraw, and rejects duplicate, unknown, zero-epoch, non-failure, or
/// cross-runtime corrections as `Settled::Stale` (ADR-0460 §1, §2).
#[test]
fn a_late_gpu_fault_corrects_a_settled_frame_and_escalates_its_streak() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses::new(SubmitVerdict::Presented, None);
    for frame in 0..3 {
        runtime.mark_primary_needs_full_repaint();
        pump(&mut runtime, &mut sink, frame);
    }
    let [epoch1, epoch2, epoch3] = sink.epochs[..] else {
        panic!("three frames were submitted, got {:?}", sink.epochs);
    };
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };

    // Non-failure verdicts, zero epoch, unknown epoch, and another runtime's
    // address are rejected as stale without delivering reports.
    assert_eq!(
        runtime.correct_settled_frame(
            address,
            epoch1,
            SubmitVerdict::Presented,
            GpuFault::Validation,
        ),
        Settled::Stale
    );
    assert_eq!(
        runtime.correct_settled_frame(
            address,
            FrameEpoch::ZERO,
            SubmitVerdict::Retry,
            GpuFault::Validation,
        ),
        Settled::Stale
    );
    assert_eq!(
        runtime.correct_settled_frame(
            address,
            FrameEpoch::from_raw(999),
            SubmitVerdict::Retry,
            GpuFault::Validation,
        ),
        Settled::Stale
    );
    let other_runtime = UiRuntime::for_test();
    assert_eq!(
        runtime.correct_settled_frame(
            PresentationAddress {
                ui_runtime_id: other_runtime.id(),
                presentation_id: address.presentation_id,
            },
            epoch1,
            SubmitVerdict::Retry,
            GpuFault::Validation,
        ),
        Settled::Stale
    );
    assert_eq!(&reports.borrow()[..], []);

    // Correct epoch 1 (Retry), then reject a duplicate correction of epoch 1.
    assert_eq!(
        runtime
            .correct_settled_frame(address, epoch1, SubmitVerdict::Retry, GpuFault::OutOfMemory,),
        Settled::Applied
    );
    assert!(runtime.needs_redraw(), "a late Retry arms a redraw");
    assert_eq!(
        runtime
            .correct_settled_frame(address, epoch1, SubmitVerdict::Retry, GpuFault::OutOfMemory,),
        Settled::Stale,
        "an already-corrected epoch is not applied twice"
    );

    // Correct epoch 2 (Failed) and epoch 3 (DeviceLost): the consecutive
    // failure run carries across the optimistic commits.
    assert_eq!(
        runtime
            .correct_settled_frame(address, epoch2, SubmitVerdict::Failed, GpuFault::Validation,),
        Settled::Applied
    );
    assert_eq!(
        runtime.correct_settled_frame(
            address,
            epoch3,
            SubmitVerdict::DeviceLost,
            GpuFault::Internal,
        ),
        Settled::Applied
    );
    assert_eq!(
        &reports.borrow()[..],
        [
            Report::Gpu(GpuFault::OutOfMemory, 1),
            Report::Gpu(GpuFault::Validation, 2),
            Report::DeviceLost(3),
            Report::Gpu(GpuFault::Internal, 3),
        ]
    );
}

/// A late GPU fault never erases a live synchronous failure streak, whether or
/// not a newer shown frame settled between the faulted epoch and the live
/// failures (ADR-0460 §1, §2).
///
/// Red-check: overwrite `frame_failure_streak` with `context.prior_streak`, and the synchronous
/// `Failed` frame after the late fault does not continue the streak.
/// ```diff
/// src/ui_runtime/late_fault.rs
/// -            live_streak.max(context.prior_streak)
/// +            context.prior_streak
/// ```
/// Red-check: leave the streak at `0` after the report on `later_clean_shown`, and the next
/// failure restarts it.
/// ```diff
/// src/presentation/frame_failure.rs
/// -            self.frame_failure_streak.set(live_streak);
/// +            self.frame_failure_streak
/// +                .set(if later_clean_shown { 0 } else { live_streak });
/// ```
#[test]
fn a_late_gpu_fault_preserves_a_live_synchronous_failure_streak() {
    // Case 1: no later clean shown frame (`later_clean_shown == false`).
    {
        let (mut runtime, reports) = runtime_with_reports();
        let mut shown = Refuses::new(SubmitVerdict::Presented, None);
        runtime.mark_primary_needs_full_repaint();
        pump(&mut runtime, &mut shown, 0);
        let [epoch1] = shown.epochs[..] else {
            panic!("one shown frame expected");
        };
        let mut failing = Refuses::new(SubmitVerdict::Retry, Some(GpuFault::Internal));
        runtime.mark_primary_needs_full_repaint();
        for frame in [1, 2] {
            pump(&mut runtime, &mut failing, frame);
        }
        assert_eq!(failing.epochs.len(), 2, "two live failures ran");
        let address = PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: runtime.presentation_id(),
        };
        assert_eq!(
            runtime.correct_settled_frame(
                address,
                epoch1,
                SubmitVerdict::Retry,
                GpuFault::Validation,
            ),
            Settled::Applied
        );
        pump(&mut runtime, &mut failing, 3);
        assert_eq!(failing.epochs.len(), 3, "third live failure ran");
        assert_eq!(
            &reports.borrow()[..],
            [
                Report::Gpu(GpuFault::Internal, 1),
                Report::Gpu(GpuFault::Internal, 2),
                Report::Gpu(GpuFault::Validation, 3),
                Report::Gpu(GpuFault::Internal, 4),
            ],
            "later_clean_shown == false preserves and advances the live streak"
        );
    }

    // Case 2: a newer clean shown frame settled after epoch 1
    // (`later_clean_shown == true`), followed by live synchronous failures.
    {
        let (mut runtime, reports) = runtime_with_reports();
        let mut shown = Refuses::new(SubmitVerdict::Presented, None);
        for frame in 0..2 {
            runtime.mark_primary_needs_full_repaint();
            pump(&mut runtime, &mut shown, frame);
        }
        let [epoch1, _epoch2] = shown.epochs[..] else {
            panic!("two shown frames expected");
        };
        let mut failing = Refuses::new(SubmitVerdict::Retry, Some(GpuFault::Internal));
        for frame in [2, 3] {
            runtime.mark_primary_needs_full_repaint();
            pump(&mut runtime, &mut failing, frame);
        }
        assert_eq!(failing.epochs.len(), 2, "two live failures ran");
        let address = PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: runtime.presentation_id(),
        };
        assert_eq!(
            runtime.correct_settled_frame(
                address,
                epoch1,
                SubmitVerdict::Retry,
                GpuFault::OutOfMemory,
            ),
            Settled::Applied
        );
        pump(&mut runtime, &mut failing, 4);
        assert_eq!(failing.epochs.len(), 3, "third live failure ran");
        assert_eq!(
            &reports.borrow()[..],
            [
                Report::Gpu(GpuFault::Internal, 1),
                Report::Gpu(GpuFault::Internal, 2),
                Report::Gpu(GpuFault::OutOfMemory, 1),
                Report::Gpu(GpuFault::Internal, 3),
            ],
            "later_clean_shown == true restores the live streak rather than zeroing it"
        );
    }
}
