//! Each frame a UI runtime hands its sink carries the next epoch of the
//! runtime, the stamp a frame's settlement is matched by (ADR-0305 §4).

use std::num::NonZeroUsize;
use std::sync::Arc;

use flui_foundation::FrameEpoch;
use flui_runtime::sink::SubmitVerdict;
use flui_runtime::testing::ScriptedSink;

#[test]
fn each_submitted_frame_takes_the_next_epoch_of_its_runtime() {
    let mut runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("stamped"))
        .expect("mount text");
    // Two frames the sink does not show, each retried, then one it presents.
    let mut sink = ScriptedSink::answering([SubmitVerdict::Retry, SubmitVerdict::SurfaceStale])
        .with_size(400, 400);
    let mut now = web_time::Instant::now();
    for _ in 0..3 {
        now += std::time::Duration::from_millis(16);
        let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), &mut sink);
    }
    let first = FrameEpoch::ZERO.next();
    assert_eq!(
        sink.epochs,
        vec![first, first.next(), first.next().next()],
        "a retried frame is a new frame with the next epoch, never the same one again"
    );
}

#[test]
fn a_queued_frame_settles_by_its_stamp_and_a_stale_settlement_is_ignored() {
    use flui_foundation::PresentationAddress;
    use flui_runtime::sink::{FrameSettlement, SettleOutcome};

    let mut runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("queued"))
        .expect("mount text");
    let mut sink = ScriptedSink::always(SubmitVerdict::Queued)
        .holding(NonZeroUsize::MIN)
        .with_size(400, 400);
    let mut now = web_time::Instant::now();
    now += std::time::Duration::from_millis(16);
    let outcome = runtime.pump(&mut flui_runtime::pump::SampledClock(now), &mut sink);
    assert!(
        !outcome.presented(),
        "a queued frame has not reached the screen yet"
    );
    let [epoch] = sink.epochs[..] else {
        panic!("one frame was submitted, got {:?}", sink.epochs);
    };
    assert!(
        !runtime.needs_redraw(),
        "the queued frame owes nothing until it settles"
    );
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };

    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            address,
            epoch.next(),
            SubmitVerdict::Retry
        )),
        SettleOutcome::Stale,
        "no frame was submitted with that epoch"
    );
    assert!(!runtime.needs_redraw(), "a stale settlement arms nothing");
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(address, epoch, SubmitVerdict::Queued)),
        SettleOutcome::Stale,
        "a settlement never carries Queued"
    );

    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(address, epoch, SubmitVerdict::Retry)),
        SettleOutcome::Applied
    );
    assert!(
        runtime.needs_redraw(),
        "the settled frame's verdict arms its retry"
    );
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            address,
            epoch,
            SubmitVerdict::Presented
        )),
        SettleOutcome::Stale,
        "a frame settles once"
    );

    now += std::time::Duration::from_millis(16);
    let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), &mut sink);
    assert_eq!(
        sink.epochs,
        vec![epoch, epoch.next()],
        "the retry is a new frame with the next epoch"
    );
    let retried = epoch.next();
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            PresentationAddress {
                presentation_id: address.presentation_id,
                ui_runtime_id: crate::owner_publication::runtime_with_wake(Arc::new(|| {})).id(),
            },
            retried,
            SubmitVerdict::Presented,
        )),
        SettleOutcome::Stale,
        "another runtime's settlement names none of this runtime's frames"
    );
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            address,
            retried,
            SubmitVerdict::Presented
        )),
        SettleOutcome::Applied
    );
    assert!(!runtime.needs_redraw(), "a presented frame owes no retry");
}

#[test]
fn a_sink_holding_its_depth_gets_no_frame_until_one_settles() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_foundation::PresentationAddress;
    use flui_runtime::sink::{FrameSettlement, SettleOutcome};

    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let mut runtime = crate::owner_publication::runtime_with_wake(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("paced"))
        .expect("mount text");
    let two = NonZeroUsize::new(2).expect("BUG: two is not zero");
    let mut sink = ScriptedSink::always(SubmitVerdict::Queued)
        .holding(two)
        .with_size(400, 400);
    let mut now = web_time::Instant::now();
    let mut pump = |runtime: &mut flui_runtime::ui_runtime::UiRuntime, sink: &mut ScriptedSink| {
        now += std::time::Duration::from_millis(16);
        let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), sink);
    };
    pump(&mut runtime, &mut sink);
    runtime.mark_primary_needs_full_repaint();
    pump(&mut runtime, &mut sink);
    let [first, second] = sink.epochs[..] else {
        panic!("two frames fill the sink's depth, got {:?}", sink.epochs);
    };

    runtime.mark_primary_needs_full_repaint();
    pump(&mut runtime, &mut sink);
    assert_eq!(
        sink.epochs,
        vec![first, second],
        "a sink that holds its depth gets no frame: it would only replace the waiting one"
    );
    assert!(
        !runtime.has_pending_work(),
        "the gated frame waits for a settlement, not for the next wake"
    );
    assert!(
        runtime.next_wake().is_some(),
        "while frames are in flight the owner sleeps no longer than the floor"
    );

    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    let before = wakes.load(Ordering::SeqCst);
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            address,
            first,
            SubmitVerdict::Presented
        )),
        SettleOutcome::Applied
    );
    assert!(
        wakes.load(Ordering::SeqCst) > before,
        "the settlement that frees a place wakes the loop for the demand the gate kept"
    );
    pump(&mut runtime, &mut sink);
    assert_eq!(
        sink.epochs.len(),
        3,
        "the kept demand is produced once a place is free"
    );
}

#[test]
fn a_frame_queued_before_its_presentation_closed_settles_stale() {
    use flui_foundation::PresentationAddress;
    use flui_runtime::sink::{FrameSettlement, SettleOutcome};

    // No agent window is vended: the close owes the runtime's own bookkeeping alone.
    let mut runtime = crate::owner_publication::runtime_with_wake(Arc::new(|| {}));
    runtime
        .attach_root_widget(&flui_widgets::Text::new("closing"))
        .expect("mount text");
    let mut sink = ScriptedSink::always(SubmitVerdict::Queued)
        .holding(NonZeroUsize::MIN)
        .with_size(400, 400);
    let now = web_time::Instant::now() + std::time::Duration::from_millis(16);
    let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), &mut sink);
    let [epoch] = sink.epochs[..] else {
        panic!("one frame was submitted, got {:?}", sink.epochs);
    };
    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };

    runtime.stop_presentations();
    assert_eq!(
        runtime.settle_frame(FrameSettlement::new(
            address,
            epoch,
            SubmitVerdict::Presented
        )),
        SettleOutcome::Stale,
        "a closed presentation settles no frame it queued before the close"
    );
}
