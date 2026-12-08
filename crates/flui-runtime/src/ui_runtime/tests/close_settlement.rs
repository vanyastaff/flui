//! The owner's settle of the close guards (`UiRuntime::settle_close_guards`): the due close
//! reaches the host, and a waker that panics is reported without losing either.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Wake, Waker};

use flui_view::CloseReason;

use super::*;
use crate::frame_failure::{FrameFailureHandler, FrameFailureKind};

/// A waker that panics when woken.
struct PanicsWhenWoken;

impl Wake for PanicsWhenWoken {
    fn wake(self: Arc<Self>) {
        panic!("close waker failed");
    }
}

/// A waker that counts its wakes.
struct CountsWakes(AtomicUsize);

impl Wake for CountsWakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

pub(crate) fn a_recorded_close_is_due_once_after_its_signal() {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    assert!(!ui_runtime.owes_close_settle());
    let nothing = ui_runtime.settle_close_guards();
    assert!(nothing.due.is_empty() && nothing.declined.is_empty());

    let source = ui_runtime
        .close_guard_of(id)
        .expect("the presentation is open");
    let hold = source.guard().hold();
    source.record(CloseReason::User);
    drop(hold);
    assert!(ui_runtime.owes_close_settle(), "the release signalled");

    let settled = ui_runtime.settle_close_guards();
    assert_eq!(settled.due, [(id, CloseReason::User)]);
    assert!(!ui_runtime.owes_close_settle(), "the settle took the debt");
    assert!(
        ui_runtime.settle_close_guards().due.is_empty(),
        "a close is due once"
    );
}

pub(crate) fn a_panicking_close_waker_is_reported_and_loses_neither_close_nor_waiter() {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reported = Rc::clone(&reports);
    ui_runtime.set_frame_failure_detail(crate::frame_failure::FrameFailureDetail::Verbatim);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        let message = match &report.kind {
            FrameFailureKind::CallbackPanic { message, .. } => Some(message.to_string()),
            _ => None,
        };
        reported
            .borrow_mut()
            .push((report.address.presentation_id, message));
    })));
    let source = ui_runtime
        .close_guard_of(id)
        .expect("the presentation is open");
    let guard = source.guard();
    let counter = Arc::new(CountsWakes(AtomicUsize::new(0)));
    let mut failing = Box::pin(guard.changed());
    let mut after = Box::pin(guard.changed());
    let failing_waker = Waker::from(Arc::new(PanicsWhenWoken));
    let counting_waker = Waker::from(Arc::clone(&counter));
    assert!(
        Pin::new(&mut failing)
            .poll(&mut Context::from_waker(&failing_waker))
            .is_pending()
    );
    assert!(
        Pin::new(&mut after)
            .poll(&mut Context::from_waker(&counting_waker))
            .is_pending()
    );

    let hold = guard.hold();
    source.record(CloseReason::User);
    drop(hold);
    let settled = ui_runtime.settle_close_guards();

    assert_eq!(settled.due, [(id, CloseReason::User)], "the close is kept");
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        1,
        "the waiter after the failing one is woken"
    );
    let reports = reports.borrow();
    assert_eq!(reports.len(), 1, "one waker failed, one report");
    assert_eq!(reports[0].0, id);
    assert_eq!(reports[0].1.as_deref(), Some("close waker failed"));
}

pub(crate) fn a_declined_close_is_reported_with_its_presentation_and_reason() {
    let mut ui_runtime = UiRuntime::for_test();
    let first = ui_runtime.presentation_id();
    let second = ui_runtime.install_second_presentation_for_test();
    assert_ne!(first, second);

    let source = ui_runtime
        .close_guard_of(second)
        .expect("the second presentation is open");
    let _hold = source.guard().require_decision();
    source.record(CloseReason::User);
    source
        .guard()
        .pending()
        .expect("the close is recorded")
        .stay_open()
        .expect("the recording is current");
    assert!(ui_runtime.owes_close_settle(), "the refusal signalled");

    let settled = ui_runtime.settle_close_guards();
    assert_eq!(
        settled.declined,
        [(second, CloseReason::User)],
        "the refusal names the presentation that declined"
    );
    assert!(settled.due.is_empty(), "a declined close is not due");
    // A new request signals the guard again, so the next settle reaches the
    // guard's own settle instead of returning on a settle nobody owes.
    source.record(CloseReason::User);
    assert!(ui_runtime.owes_close_settle(), "the new request signalled");
    let settled = ui_runtime.settle_close_guards();
    assert!(settled.declined.is_empty(), "a refusal is reported once");
    assert!(
        settled.due.is_empty(),
        "the decision hold keeps the new request"
    );
}
