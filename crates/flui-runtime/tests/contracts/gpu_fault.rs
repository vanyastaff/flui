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
/// Red-check: pass `false` for `uncounted` in `settle_pending_frame` and the
/// retried frames report 0; count every fault's frame and the lost device's
/// two reports disagree.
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
