//! The private close seam exercises a host wake re-entering the real public port, and a closed
//! port refusing a call that still holds it.
use super::*;
use flui_foundation::testing::child;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::method;
use flui_protocol::{act::ActParams, clock::ClockParams, error::HandleKind, tree::ReadParams};

fn close_from_the_wake(action: bool) {
    let target = Arc::new(CrossThreadMutex::new(Weak::<DevAgentPort>::new()));
    let target_in_wake = Arc::clone(&target);
    let closed = Arc::new(AtomicUsize::new(0));
    let closed_in_wake = Arc::clone(&closed);
    let ui_runtime = super::super::tests::new_runtime(Arc::new(move || {
        let port = target_in_wake.lock().upgrade();
        if let Some(port) = port {
            port.close();
            closed_in_wake.fetch_add(1, Ordering::Relaxed);
        }
    }))
    .expect("runtime");
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("window");
    let port = {
        let state = ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("presentation");
        let slot = state.dev_agent.borrow();
        Arc::clone(&slot.as_ref().expect("vended port").port)
    };
    *target.lock() = Arc::downgrade(&port);
    let request = || {
        ActParams::new(
            ElementRef::new(window.id(), ElementId::nth(1).expect("non-zero")),
            ActionName::Invoke,
        )
        .timeout_ms(0)
    };
    let read = || ReadParams::new(window.id());
    if action {
        let mut answer = window
            .call::<method::ElementPerformAction>(request())
            .expect("accepted before close");
        assert!(answer.try_take().is_none());
        assert_eq!(ui_runtime.drain_commands().invoked, 1);
        assert!(answer.try_take().expect("owner answered").is_err());
    } else {
        let mut answer = window
            .call::<method::WindowSnapshot>(read())
            .expect("accepted before close");
        assert!(answer.try_take().is_none());
        assert_eq!(ui_runtime.drain_commands().invoked, 1);
        assert!(answer.try_take().expect("owner answered").is_err());
    }
    assert!(!window.agent().is_open());
    // The call wakes the host, and an act asks once more, for the frame it would be held for.
    assert_eq!(closed.load(Ordering::Relaxed), if action { 2 } else { 1 });
    assert_eq!(
        window
            .call::<method::WindowSnapshot>(read())
            .expect_err("closed")
            .code,
        ErrorCode::Gone
    );
    assert_eq!(
        window
            .call::<method::ElementPerformAction>(request())
            .expect_err("closed")
            .code,
        ErrorCode::Gone
    );
    assert_eq!(
        ui_runtime.drain_commands(),
        super::super::DrainReport::default()
    );
}

fn read_wake_can_close_admission() {
    child::of_this_test().run(|| close_from_the_wake(false));
}
fn action_wake_can_close_admission() {
    child::of_this_test().run(|| close_from_the_wake(true));
}

#[test]
fn agent_port_admission_matrix() {
    crate::table_test::run_table(
        "agent_port_admission_matrix",
        &[
            (
                "agent_motion_sets_rate_and_steps_a_paused_window",
                agent_motion_sets_rate_and_steps_a_paused_window,
            ),
            (
                "read_wake_can_close_admission",
                read_wake_can_close_admission as fn(),
            ),
            (
                "action_wake_can_close_admission",
                action_wake_can_close_admission as fn(),
            ),
            (
                "a_closed_port_admits_no_lease",
                a_closed_port_admits_no_lease as fn(),
            ),
        ],
    );
}

fn agent_motion_sets_rate_and_steps_a_paused_window() {
    use flui_protocol::clock::ClockRequest;
    let runtime = super::super::tests::new_runtime(Arc::new(|| {})).expect("runtime");
    let window = runtime
        .leased_window(runtime.presentation_id())
        .expect("window");
    let motion = |request| window.call::<method::ClockSet>(ClockParams::new(window.id(), request));
    let mut paused = motion(ClockRequest::new().rate(0.0)).expect("enqueued");
    assert!(
        paused.try_take().is_none(),
        "a worker cannot mutate the clock inline"
    );
    assert_eq!(runtime.drain_commands().invoked, 1);
    let state = paused
        .try_take()
        .expect("owner answered")
        .expect("valid motion request");
    assert_eq!(state.rate, 0.0);
    let mut stepped = motion(ClockRequest::new().step_ms(100)).expect("enqueued");
    assert_eq!(runtime.drain_commands().invoked, 1);
    let next = stepped
        .try_take()
        .expect("owner answered")
        .expect("valid step");
    assert_eq!(next.rate, 0.0);
    assert!((next.time_ms - state.time_ms - 100.0).abs() < 1e-9);
    for rate in [-1.0, f64::NAN, f64::INFINITY] {
        let mut refused = motion(ClockRequest::new().rate(rate).step_ms(500)).expect("enqueued");
        assert_eq!(runtime.drain_commands().invoked, 1);
        assert_eq!(
            refused
                .try_take()
                .expect("answered")
                .expect_err("invalid rate")
                .code,
            ErrorCode::InvalidArgument
        );
    }
    let mut observed = motion(ClockRequest::new()).expect("enqueued");
    assert_eq!(runtime.drain_commands().invoked, 1);
    assert_eq!(
        observed.try_take().expect("answered").expect("snapshot"),
        next,
        "an invalid request applies neither rate nor step"
    );
    drop(runtime);
    assert_eq!(
        motion(ClockRequest::new()).expect_err("closed").code,
        ErrorCode::Gone
    );
}

fn a_closed_port_admits_no_lease() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .dev_agent_window(second, &Trail::new())
        .expect("the ui_runtime hosts the second presentation");
    // A call on another thread that upgraded the window's port and is still
    // enqueueing when the presentation closes.
    let in_flight = {
        let state = ui_runtime
            .presentations
            .get(second)
            .expect("the ui_runtime hosts the second presentation");
        let slot = state.dev_agent.borrow();
        Arc::clone(&slot.as_ref().expect("a window was vended").port)
    };
    assert!(ui_runtime.close_presentation_entered(second));
    assert!(
        !window.is_open(),
        "closed, though the in-flight call still holds the port"
    );
    let (reply, _answer) = flui_view::__runtime::reply_pair::<flui_view::dev_agent::WindowLease>();
    let refused = in_flight
        .open_lease(flui_protocol::session::ClientRole::Observer, reply)
        .expect_err("a closed port admits no lease");
    assert_eq!(
        (refused.code, refused.kind),
        (ErrorCode::Gone, Some(HandleKind::Window))
    );
    assert_eq!(
        ui_runtime.drain_commands(),
        super::super::DrainReport::default(),
        "nothing was enqueued"
    );
}
