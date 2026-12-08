//! A value the runtime refuses or retires is destroyed under containment: a destructor that
//! panics cannot replace the failure being reported, and the operation after it still works
//! (ADR-0281 §3).

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_view::Reactive;

use super::*;
use crate::frame_failure::{FrameFailureHandler, SegmentPhase};

/// A capture whose destructor counts itself, then panics.
struct Bomb(Arc<AtomicUsize>);

impl Drop for Bomb {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("discarded value destructor probe");
    }
}

fn graph_of(ui_runtime: &UiRuntime, id: flui_foundation::PresentationId) -> Reactive {
    ui_runtime
        .presentation_widgets_for_test(id)
        .with_build_owner(|owner| owner.signal_graph().clone())
}

pub(super) fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .expect("a text payload")
}

/// A wake that panics with `wake probe` while `failing` is set.
fn wake_failing_while(failing: &Arc<AtomicBool>) -> Arc<dyn Fn() + Send + Sync> {
    let failing = Arc::clone(failing);
    Arc::new(move || {
        assert!(!failing.load(Ordering::SeqCst), "wake probe");
    })
}

/// A subscriber that panics on an event of `target`, for as long as it is the default.
struct PanicsOnTarget(&'static str);

impl tracing::Subscriber for PanicsOnTarget {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        assert!(event.metadata().target() != self.0, "diagnostics probe");
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Counts the error events whose message contains `needle`.
struct CountsMessages {
    needle: &'static str,
    seen: Arc<AtomicUsize>,
}

struct MessageText(String);

impl tracing::field::Visit for MessageText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl tracing::Subscriber for CountsMessages {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = MessageText(String::new());
        event.record(&mut text);
        if text.0.contains(self.needle) {
            self.seen.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs `body` with `subscriber` as this thread's default, with callsite interest rebuilt so a
/// callsite first hit by another thread without a subscriber does not hide the event.
pub(super) fn with_subscriber<R>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    body: impl FnOnce() -> R,
) -> R {
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let result = tracing::subscriber::with_default(subscriber, || {
        tracing::callsite::rebuild_interest_cache();
        body()
    });
    tracing::callsite::rebuild_interest_cache();
    result
}

/// A full inbox refuses a command while the retried wake fails: the refused command's
/// destructor panics, and the wake's failure is the one that resumes. The inbox keeps the
/// accepted command and serves the next one.
pub(crate) fn a_refused_command_with_a_panicking_destructor_keeps_the_wake_failure() {
    let failing = Arc::new(AtomicBool::new(false));
    let ui_runtime = new_runtime_with_capacity(1, wake_failing_while(&failing)).expect("runtime");
    let graph = graph_of(&ui_runtime, ui_runtime.presentation_id());
    let signal = graph.signal(0u32);
    let sender = ui_runtime.command_sender();

    failing.store(true, Ordering::SeqCst);
    let accepted = catch_unwind(AssertUnwindSafe(|| sender.send_assistive_focus(None)));
    assert!(accepted.is_err(), "the accepted command's wake fails");

    let drops = Arc::new(AtomicUsize::new(0));
    let capture = Bomb(Arc::clone(&drops));
    let refused = catch_unwind(AssertUnwindSafe(|| {
        sender.send_signal_write(signal.detach(), move |_signal, _ctx| {
            let _ = &capture;
        })
    }));

    let payload = refused.expect_err("the retried wake fails again");
    assert_eq!(payload_text(&*payload), "wake probe");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "the refused command is destroyed once"
    );

    failing.store(false, Ordering::SeqCst);
    assert_eq!(ui_runtime.drain_commands().invoked, 1);
    sender
        .send_signal_write(signal.detach(), |signal, ctx| {
            signal.set(ctx, 5).expect("the owner's graph");
        })
        .expect("the inbox is free again");
    assert_eq!(ui_runtime.drain_commands().invoked, 1);
    assert_eq!(signal.peek(&graph, |value| *value), Ok(5));
}

/// A stale write whose diagnostic fails, whose rearm wake fails, or whose callback fails
/// carries a capture that panics when destroyed: the first failure resumes, the capture is
/// destroyed once, and the FIFO tail behind the command runs at the next drain.
pub(crate) fn a_signal_write_with_a_panicking_destructor_keeps_its_first_failure() {
    // (case, expected payload)
    for case in ["diagnostics", "wake", "callback"] {
        let failing = Arc::new(AtomicBool::new(false));
        let mut ui_runtime = new_runtime(wake_failing_while(&failing)).expect("runtime");
        let closed = ui_runtime.install_second_presentation_for_test();
        let stale = graph_of(&ui_runtime, closed).signal(1u32);
        assert!(ui_runtime.close_presentation_entered(closed));
        let live = graph_of(&ui_runtime, ui_runtime.presentation_id());
        let live_signal = live.signal(0u32);
        let tail = live.signal(0u32);
        let sender = ui_runtime.command_sender();
        let drops = Arc::new(AtomicUsize::new(0));
        let capture = Bomb(Arc::clone(&drops));

        let target = if case == "callback" {
            live_signal.detach()
        } else {
            stale.detach()
        };
        sender
            .send_signal_write(target, move |_signal, _ctx| {
                let _ = &capture;
                panic!("callback probe");
            })
            .expect("the command enqueues");
        sender
            .send_signal_write(tail.detach(), |tail, ctx| {
                tail.set(ctx, 9).expect("tail signal remains live");
            })
            .expect("the tail enqueues");
        if case == "wake" {
            failing.store(true, Ordering::SeqCst);
        }

        let outcome = if case == "diagnostics" {
            with_subscriber(PanicsOnTarget("flui.signals"), || {
                catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()))
            })
        } else {
            catch_unwind(AssertUnwindSafe(|| ui_runtime.drain_commands()))
        };

        let payload = outcome.expect_err("the first failure resumes");
        let expected = match case {
            "diagnostics" => "diagnostics probe",
            "wake" => "wake probe",
            _ => "callback probe",
        };
        assert_eq!(payload_text(&*payload), expected, "{case}");
        assert_eq!(drops.load(Ordering::SeqCst), 1, "{case}: destroyed once");
        assert_eq!(
            tail.peek(&live, |value| *value),
            Ok(0),
            "{case}: the failure leaves the tail queued"
        );

        failing.store(false, Ordering::SeqCst);
        assert!(ui_runtime.drain_owner_inbox(), "{case}");
        assert_eq!(
            tail.peek(&live, |value| *value),
            Ok(9),
            "{case}: the next drain runs the tail"
        );
    }
}

/// How a frame-failure handler ends: by its callback, or by the destructor of its last owner.
#[derive(Clone, Copy)]
enum HandlerEnd {
    CallbackPanics,
    DestructorPanics,
    Healthy,
}

/// Fails one frame and returns how often the "delivery failed" diagnostic was logged and how
/// often the capture was destroyed. The handler unregisters itself, so the clone a delivery
/// holds is the last owner of its capture.
fn deliver_one_failure_to(end: HandlerEnd) -> (usize, usize, bool) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))
        .expect("root attaches");
    let drops = Arc::new(AtomicUsize::new(0));
    let capture = (!matches!(end, HandlerEnd::Healthy)).then(|| Bomb(Arc::clone(&drops)));
    let slot = Rc::clone(&ui_runtime.frame_failure_handler);
    let delivered = Rc::new(Cell::new(0usize));
    let delivered_in_handler = Rc::clone(&delivered);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |_report| {
        let _ = &capture;
        delivered_in_handler.set(delivered_in_handler.get() + 1);
        drop(slot.borrow_mut().take());
        assert!(!matches!(end, HandlerEnd::CallbackPanics), "handler probe");
    })));
    let armed = Rc::new(RefCell::new(true));
    let probe = Rc::clone(&armed);
    ui_runtime.presentations.primary().set_segment_probe(
        SegmentPhase::Build,
        Some(Box::new(move |_| {
            assert!(!probe.replace(false), "frame failure probe");
        })),
    );
    let logged = Arc::new(AtomicUsize::new(0));
    let mut backend = ScriptedSink::always_presents();
    let presented = with_subscriber(
        CountsMessages {
            needle: "FrameFailureHandler delivery failed",
            seen: Arc::clone(&logged),
        },
        || ui_runtime.render_frame(&mut backend),
    );
    assert!(!presented, "the failed frame is not presented");
    assert!(ui_runtime.wait_out_failure_retry_for_test());
    assert!(
        ui_runtime.render_frame(&mut backend),
        "the next frame presents"
    );
    (
        logged.load(Ordering::SeqCst),
        drops.load(Ordering::SeqCst),
        delivered.get() == 1,
    )
}

/// A frame-failure handler whose callback panics, or whose last owner's destructor panics, is
/// destroyed under containment and reported as a failed delivery; a healthy one is not.
pub(crate) fn a_failed_frame_failure_handler_is_retired_and_reported() {
    let (logged, destroyed, ran) = deliver_one_failure_to(HandlerEnd::CallbackPanics);
    assert!(ran, "the callback ran once");
    assert_eq!(destroyed, 1, "the handler's capture is destroyed once");
    assert_eq!(logged, 1, "a callback failure is reported");

    let (logged, destroyed, ran) = deliver_one_failure_to(HandlerEnd::DestructorPanics);
    assert!(ran, "the callback ran once");
    assert_eq!(destroyed, 1);
    assert_eq!(logged, 1, "a destructor failure is reported");

    let (logged, _, _) = deliver_one_failure_to(HandlerEnd::Healthy);
    assert_eq!(logged, 0, "a healthy delivery reports nothing");
}
