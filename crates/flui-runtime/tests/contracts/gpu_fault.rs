//! A frame whose work the GPU refused reaches the application as a
//! `FrameFailureKind::GpuFault`, whichever way its verdict arrives: inline
//! from the sink, or on the settlement of a queued frame (ADR-0460 §2).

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

impl FrameSink for Refuses {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 400)
    }

    fn submit(&mut self, epoch: FrameEpoch, _: flui_layer::ScenePublication) -> SubmitVerdict {
        self.epochs.push(epoch);
        self.verdict
    }

    fn take_gpu_fault(&mut self) -> Option<GpuFault> {
        self.fault.take()
    }
}

/// The GPU faults a runtime reported, each with its disposition.
type Reported = Rc<RefCell<Vec<(GpuFault, FailureDisposition)>>>;

/// A mounted runtime whose GPU fault reports land in the returned list.
fn runtime_with_reports() -> (UiRuntime, Reported) {
    let runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("refused"))
        .expect("mount text");
    let reports = Reported::default();
    let seen = Rc::clone(&reports);
    runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        if let FrameFailureKind::GpuFault { fault, .. } = report.kind {
            seen.borrow_mut().push((fault, report.disposition));
        }
    })));
    (runtime, reports)
}

fn pump(runtime: &mut UiRuntime, sink: &mut Refuses) {
    let now = web_time::Instant::now() + std::time::Duration::from_millis(16);
    let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), sink);
}

fn faults(reports: &Reported) -> Vec<GpuFault> {
    reports
        .borrow()
        .iter()
        .map(|&(fault, disposition)| {
            assert_eq!(disposition, FailureDisposition::FrameDropped);
            fault
        })
        .collect()
}

/// An inline verdict carrying a fault is reported once, beside the verdict's
/// own report, and the frame is retried.
#[test]
fn an_inline_frame_the_gpu_refused_reports_its_fault() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses {
        verdict: SubmitVerdict::Retry,
        fault: Some(GpuFault::OutOfMemory),
        epochs: Vec::new(),
    };
    pump(&mut runtime, &mut sink);
    assert_eq!(faults(&reports), [GpuFault::OutOfMemory]);
    assert!(runtime.needs_redraw(), "the refused frame is retried");
}

/// The settlement of a queued frame carries the fault the raster side read,
/// and the runtime reports it beside the verdict's own consequences.
#[test]
fn a_settlement_carrying_a_gpu_fault_delivers_gpu_fault() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses {
        verdict: SubmitVerdict::Queued,
        fault: None,
        epochs: Vec::new(),
    };
    pump(&mut runtime, &mut sink);
    let [epoch] = sink.epochs[..] else {
        panic!("one frame was submitted, got {:?}", sink.epochs);
    };
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    assert_eq!(
        runtime.settle_frame(
            FrameSettlement::new(address, epoch, SubmitVerdict::Failed)
                .fault(Some(GpuFault::Validation))
        ),
        Settled::Applied
    );
    assert_eq!(faults(&reports), [GpuFault::Validation]);
    assert!(
        runtime.failure_retry_deadline().is_some(),
        "the failed frame still waits out the dropped-frame backoff"
    );
}

/// A frame the sink refused without a GPU fault reports none.
#[test]
fn a_refused_frame_without_a_fault_reports_no_gpu_fault() {
    let (mut runtime, reports) = runtime_with_reports();
    let mut sink = Refuses {
        verdict: SubmitVerdict::Retry,
        fault: None,
        epochs: Vec::new(),
    };
    pump(&mut runtime, &mut sink);
    assert_eq!(sink.epochs.len(), 1, "the frame reached the sink");
    assert_eq!(faults(&reports), []);
}
