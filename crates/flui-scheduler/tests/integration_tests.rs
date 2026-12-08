//! Frame phase ordering through the public owning scheduler.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use flui_scheduler::__runtime::DriveFrame as _;
use flui_scheduler::UpdateScheduler;

/// The pipeline runs in every frame; a post-frame callback runs once, after
/// the pipeline of the frame it was registered for.
#[test]
fn a_post_frame_callback_runs_once_after_the_pipeline() {
    let scheduler = UpdateScheduler::new();
    let owner = flui_scheduler::OwnerFrame::try_new(&scheduler)
        .expect("the scheduler has no live owner frame");
    let pipeline_runs = Arc::new(AtomicU32::new(0));
    let post_frame_saw = Arc::new(AtomicU32::new(0));

    let runs = Arc::clone(&pipeline_runs);
    let saw = Arc::clone(&post_frame_saw);
    scheduler.add_post_frame_callback(Box::new(move |_timing| {
        saw.store(runs.load(Ordering::SeqCst), Ordering::SeqCst);
    }));

    for _ in 0..2 {
        owner
            .drive_frame(
                flui_scheduler::Instant::now(),
                || {},
                || {
                    pipeline_runs.fetch_add(1, Ordering::SeqCst);
                },
            )
            .expect("live owner frame");
    }

    assert_eq!(pipeline_runs.load(Ordering::SeqCst), 2);
    assert_eq!(
        post_frame_saw.load(Ordering::SeqCst),
        1,
        "the callback ran once, after the first frame's pipeline"
    );
}

/// The frame span's `period_us` field is read by the profiler's jank line, so
/// it must carry the display period the runtime set, not the 60 Hz the
/// scheduler starts with.
#[test]
fn frame_span_carries_the_display_period() {
    use flui_foundation::sync::CrossThreadMutex;
    use std::time::Duration;

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};

    #[derive(Default)]
    struct PeriodVisitor(Option<u64>);
    impl Visit for PeriodVisitor {
        fn record_u64(&mut self, field: &Field, value: u64) {
            if field.name() == "period_us" {
                self.0 = Some(value);
            }
        }
        fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
    }
    /// Collects every `period_us` value recorded on any span.
    struct Periods(Arc<CrossThreadMutex<Vec<u64>>>);
    impl tracing::Subscriber for Periods {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, values: &Record<'_>) {
            let mut visitor = PeriodVisitor::default();
            values.record(&mut visitor);
            if let Some(period) = visitor.0 {
                self.0.lock().push(period);
            }
        }
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &tracing::Event<'_>) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    let seen = Arc::new(CrossThreadMutex::new(Vec::new()));
    flui_testing::log_capture::disarm_interest_cache();
    tracing::subscriber::with_default(Periods(Arc::clone(&seen)), || {
        let scheduler = UpdateScheduler::new();
        let drive = || {
            flui_scheduler::OwnerFrame::try_new(&scheduler)
                .expect("the scheduler has no live owner frame")
                .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
                .expect("frame");
        };
        drive();
        // 119.88 Hz: the span reports whole microseconds.
        scheduler.set_display_period(Duration::from_nanos(8_341_675));
        drive();
    });
    let seen = seen.lock();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0], 16_666,
        "the first frame reports the default 60 Hz period"
    );
    assert_eq!(
        seen[1], 8_341,
        "the span reports the period the runtime set"
    );
}

thread_local! {
    /// What the next clone of a [`cloning_waker`] runs.
    static ON_WAKER_CLONE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[expect(
    unsafe_code,
    reason = "exercise an executor's waker clone through the public Future API"
)]
fn cloning_waker() -> std::task::Waker {
    use std::task::{RawWaker, RawWakerVTable};

    unsafe fn clone(data: *const ()) -> RawWaker {
        if let Some(hook) = ON_WAKER_CLONE.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
        RawWaker::new(data, &VTABLE)
    }
    unsafe fn noop(_: *const ()) {}
    // The data pointer is a null constant that nothing dereferences.
    const VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    // SAFETY: no vtable function dereferences `data`, and each is safe to call
    // from any thread any number of times.
    unsafe { std::task::Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
}

/// An executor's waker clone is foreign code that may drive a frame: a
/// completion delivered to the first waker during the second poll's clone
/// must still resolve that poll, since the executor listens only on the
/// second waker from then on.
#[test]
fn a_frame_completing_while_poll_clones_the_waker_still_resolves_it() {
    use std::future::Future as _;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    let scheduler = UpdateScheduler::new();
    let mut waiter = scheduler.end_of_frame();

    let first = flui_foundation::testing::CountingWaker::new().shared();
    assert!(
        Pin::new(&mut waiter)
            .poll(&mut Context::from_waker(&first.waker()))
            .is_pending(),
        "no frame has run yet"
    );

    let driver = scheduler.clone();
    ON_WAKER_CLONE.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            flui_scheduler::OwnerFrame::try_new(&driver)
                .expect("the scheduler has no live owner frame")
                .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
                .expect("live owner frame");
        }));
    });
    let second = cloning_waker();
    let resolved = Pin::new(&mut waiter).poll(&mut Context::from_waker(&second));

    assert_eq!(
        first.count(),
        1,
        "the frame completed inside the clone and woke the first waker"
    );
    assert_eq!(scheduler.phase(), flui_scheduler::SchedulerPhase::Idle);
    assert!(
        matches!(resolved, Poll::Ready(Ok(_))),
        "the poll that cloned the waker must see the completion, not park on a waker nobody wakes: {resolved:?}"
    );
}
