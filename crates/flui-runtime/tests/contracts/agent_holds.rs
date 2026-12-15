//! `session.holds` over the agent's wire (ADR-0421 §6): what each of a connection's leases holds,
//! window by window, asked through the lease so the answer follows every call sent before it,
//! and the connection's subscriptions to the app's events beside them.

use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::task::Waker;
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
use flui_protocol::{
    geometry::LogicalPoint, input::ActionSequence, input::InputParams, input::InputSource,
    input::KeyAction, input::PointerAction, input::PointerButton, input::PointerDevice,
    overlay::BuildState, overlay::BuildStatusParams, overlay::Diagnostic, overlay::Diagnostics,
    record::RecordParams, tree::WindowId,
};
use flui_runtime::agent::{Limits, Session};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::CloseReason;
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_wire::{Counter, greeted, greeted_as, line, service, shown, transmitted};

/// How many owner turns a call is given to be answered.
const PUMPS: usize = 200;

/// Asks `method` with `params` as request `id` and pumps the host until its answer comes: the
/// answer, past every event line the connection sent before it.
fn ask(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
    id: u64,
    method: &str,
    params: &Value,
) -> Value {
    let now = Instant::now();
    session.receive(
        &line(&json!({ "id": id, "method": method, "params": params })),
        now,
    );
    session.poll(now, waker);
    for _ in 0..PUMPS {
        if let Some(answer) = transmitted(session)
            .into_iter()
            .find(|line| line["id"] == json!(id))
        {
            return answer;
        }
        let _ = host.pump(Duration::from_millis(16));
        session.poll(now, waker);
    }
    panic!("{method} is answered");
}

/// The result of `answer`, or a panic naming the answer.
fn result_of(answer: Value) -> Value {
    assert!(answer.get("error").is_none(), "{answer}");
    answer["result"].clone()
}

/// The windows `session` can name, in the order `window.list` gives.
fn windows(session: &mut Session, host: &mut HeadlessHost, waker: &Waker) -> Vec<WindowId> {
    let listed = result_of(ask(session, host, waker, 100, "window.list", &json!({})));
    serde_json::from_value::<Vec<WindowId>>(listed["windows"].clone()).expect("the windows' ids")
}

/// After one call of every row that leaves a hold, the driver's answer lists exactly those, and
/// an observer of the same window lists only the span, recording and subscription it made
/// itself: neither the driver's input, clock rate and build status, nor the driver's numbers.
#[test]
fn session_holds_lists_what_each_lease_holds() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let mut driver = greeted(&service, Instant::now(), &waker);
    let mut observer = greeted_as(&service, Instant::now(), &waker, Some("observer")).0;
    let window = windows(&mut driver, &mut host, &waker)[0];

    let press = InputParams::new(
        window,
        ActionSequence::new(vec![
            InputSource::Pointer {
                id: "finger".to_owned(),
                device: PointerDevice::Touch,
                actions: vec![
                    PointerAction::Move {
                        to: LogicalPoint::new(50.0, 50.0),
                        duration_ms: 0,
                        pressure: None,
                    },
                    PointerAction::Down {
                        button: PointerButton::Primary,
                        pressure: None,
                    },
                ],
            },
            InputSource::Keys {
                id: "keyboard".to_owned(),
                actions: vec![KeyAction::Down {
                    key: "Shift".to_owned(),
                }],
            },
        ]),
    );
    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        1,
        "input.inject",
        &json!(press),
    ));
    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        2,
        "clock.set",
        &json!({ "window": window, "request": { "rate": 0.5 } }),
    ));
    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        3,
        "perf.start",
        &json!({ "window": window }),
    ));
    let recording = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        4,
        "recording.start",
        &json!(RecordParams::input(Some(window))),
    ))["recording"]
        .clone();
    let subscription = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        5,
        "events.subscribe",
        &json!({ "events": [{ "event": "window.frame", "window": window }] }),
    ))["subscription"]
        .clone();
    let app_subscription = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        6,
        "events.subscribe",
        &json!({ "events": [{ "event": "app.reloaded" }] }),
    ))["subscription"]
        .clone();
    let mut diagnostics = Diagnostics::new();
    diagnostics.push(Diagnostic::new("expected `;`".to_owned(), None));
    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        7,
        "overlay.show_build_status",
        &json!(BuildStatusParams::new(
            window,
            BuildState::Failed(diagnostics)
        )),
    ));

    let _ = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        1,
        "perf.start",
        &json!({ "window": window }),
    ));
    let observed_recording = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        2,
        "recording.start",
        &json!(RecordParams::input(Some(window))),
    ))["recording"]
        .clone();
    let observed_subscription = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        3,
        "events.subscribe",
        &json!({ "events": [{ "event": "window.frame", "window": window }] }),
    ))["subscription"]
        .clone();

    let held = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        8,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(
        held,
        json!({
            "windows": [{
                "window": window,
                "pointers": ["finger"],
                "keys": ["Shift"],
                "gesture": false,
                "clock_rate": 0.5,
                "span": true,
                "recordings": [recording],
                "subscriptions": [subscription],
                "build_status": true,
            }],
            "app_subscriptions": [app_subscription],
        }),
    );
    let observed = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        4,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(
        observed,
        json!({
            "windows": [{
                "window": window,
                "pointers": [],
                "keys": [],
                "gesture": false,
                "span": true,
                "recordings": [observed_recording],
                "subscriptions": [observed_subscription],
                "build_status": false,
            }],
            "app_subscriptions": [],
        }),
    );
}

/// A connection holds a span in each of two windows and asks what it holds; the second window
/// closes after the asks are enqueued and before its owner answers them. The answer lists the
/// first window alone and is no error: a lease the close ended holds nothing.
#[test]
fn session_holds_leaves_out_a_window_that_closed_while_it_was_asked() {
    let service = service(Limits::default(), None);
    let (mut host, mut agent, _presses) = shown(&service);
    let second = host.open_window(HeadlessWindow::new(120, 120));
    host.attach_to(
        second,
        &Counter {
            presses: Arc::new(AtomicU32::new(0)),
        },
    )
    .expect("mount the second window");
    host.serve_window(second, &mut agent);
    let _ = host.pump(Duration::from_millis(16));
    let waker = CountingWaker::new().shared().waker();
    let mut session = greeted(&service, Instant::now(), &waker);
    let (first, closing) = match windows(&mut session, &mut host, &waker).as_slice() {
        [first, closing] => (*first, *closing),
        listed => panic!("both windows are served: {listed:?}"),
    };
    for (id, window) in [(1, first), (2, closing)] {
        let _ = result_of(ask(
            &mut session,
            &mut host,
            &waker,
            id,
            "perf.start",
            &json!({ "window": window }),
        ));
    }

    let now = Instant::now();
    session.receive(
        &line(&json!({ "id": 3, "method": "session.holds", "params": {} })),
        now,
    );
    // The conversation holds both leases open, so this poll sends both asks.
    session.poll(now, &waker);
    assert!(
        transmitted(&mut session).is_empty(),
        "no owner has answered"
    );
    assert!(
        host.request_close(second, CloseReason::User),
        "the window closes"
    );
    let mut answer = None;
    for _ in 0..PUMPS {
        let _ = host.pump(Duration::from_millis(16));
        session.poll(now, &waker);
        if let Some(line) = transmitted(&mut session)
            .into_iter()
            .find(|line| line["id"] == 3)
        {
            answer = Some(line);
            break;
        }
    }
    let answer = answer.expect("session.holds is answered");
    let held = result_of(answer);
    assert_eq!(
        held,
        json!({
            "windows": [{
                "window": first,
                "pointers": [],
                "keys": [],
                "gesture": false,
                "span": true,
                "recordings": [],
                "subscriptions": [],
                "build_status": false,
            }],
            "app_subscriptions": [],
        }),
    );
}
