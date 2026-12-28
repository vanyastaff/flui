//! `session.holds` over the agent's wire (ADR-0421 §6): what each of a connection's leases holds,
//! window by window, asked through the lease and answered in the drain that takes the ask, with
//! the input its earlier calls still have to play named, and the connection's subscriptions to
//! the app's events beside them.

use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::task::Waker;
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
use flui_protocol::{
    geometry::LogicalPoint, input::ActionSequence, input::InputParams, input::InputSource,
    input::KeyAction, input::PointerAction, input::PointerButton, input::PointerDevice,
    input::TrackpadAction, overlay::BuildState, overlay::BuildStatusParams, overlay::Diagnostic,
    overlay::Diagnostics, record::RecordParams, tree::WindowId,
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
pub(crate) fn ask(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
    id: u64,
    method: &str,
    params: &Value,
) -> Value {
    ask_at(session, host, waker, id, method, params, Instant::now())
}

/// [`ask`], with the conversation's clock at `now`.
fn ask_at(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
    id: u64,
    method: &str,
    params: &Value,
    now: Instant,
) -> Value {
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
pub(crate) fn result_of(answer: Value) -> Value {
    assert!(answer.get("error").is_none(), "{answer}");
    answer["result"].clone()
}

/// The windows `session` can name, in the order `window.list` gives.
pub(crate) fn windows(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
) -> Vec<WindowId> {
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
                "input_queued": false,
                "clock_rate": 0.5,
                "span": true,
                "recordings": [recording],
                "subscriptions": [subscription],
                "build_status": true,
                "dialogs": false,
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
                "input_queued": false,
                "span": true,
                "recordings": [observed_recording],
                "subscriptions": [observed_subscription],
                "build_status": false,
                "dialogs": false,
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
                "input_queued": false,
                "span": true,
                "recordings": [],
                "subscriptions": [],
                "build_status": false,
                "dialogs": false,
            }],
            "app_subscriptions": [],
        }),
    );
}

/// The conversation's clock past the deadline of a request asked at `at`: its reply timeout
/// and a minute for the play time an injection adds to it.
fn past_reply_timeout(at: Instant) -> Instant {
    at + Limits::default().reply_timeout + Duration::from_secs(60)
}

/// Sends `method` with `params` as request `id` at `at`, has the window take it in one owner turn
/// and lets its deadline pass: the call is queued in the window and not played out when the
/// conversation answers it `timeout`. The instant the conversation's clock stands at after it.
fn time_out(
    session: &mut Session,
    host: &mut HeadlessHost,
    waker: &Waker,
    id: u64,
    method: &str,
    params: &Value,
    at: Instant,
) -> Instant {
    session.receive(
        &line(&json!({ "id": id, "method": method, "params": params })),
        at,
    );
    session.poll(at, waker);
    let _ = host.pump(Duration::ZERO);
    let late = past_reply_timeout(at);
    session.poll(late, waker);
    let answer = transmitted(session)
        .into_iter()
        .find(|line| line["id"] == json!(id))
        .expect("the request is answered at its deadline");
    assert_eq!(answer["error"]["code"], "timeout", "{answer}");
    late
}

/// The input the one window of `held` holds, and whether the lease's input still has to play:
/// its `pointers`, `keys`, `gesture` and `input_queued`.
fn input_of(held: &Value) -> Value {
    let window = &held["windows"][0];
    json!({
        "pointers": window["pointers"],
        "keys": window["keys"],
        "gesture": window["gesture"],
        "input_queued": window["input_queued"],
    })
}

/// A mouse that only moved holds nothing and has nothing queued. An `input.inject` that puts it
/// down, not played out when its request timed out, is named by a `session.holds` sent after it as
/// input still to play, beside what the window holds before it plays; once it has played the
/// answer lists the contact and nothing queued, the gesture of a lease that holds input left
/// unset, and nothing after `input.release_actions`.
#[test]
fn session_holds_names_the_input_its_lease_still_has_to_play() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let mut driver = greeted(&service, Instant::now(), &waker);
    let window = windows(&mut driver, &mut host, &waker)[0];
    let to = |x: f64| PointerAction::Move {
        to: LogicalPoint::new(x, 50.0),
        duration_ms: 0,
        pressure: None,
    };
    let mouse = |actions: Vec<PointerAction>| {
        json!(InputParams::new(
            window,
            ActionSequence::new(vec![InputSource::Pointer {
                id: "mouse".to_owned(),
                device: PointerDevice::Mouse,
                actions,
            }]),
        ))
    };
    let input = |pointers: &[&str], input_queued: bool| json!({ "pointers": pointers, "keys": [], "gesture": false, "input_queued": input_queued });

    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        1,
        "input.inject",
        &mouse(vec![to(50.0)]),
    ));
    let hovering = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        2,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(input_of(&hovering), input(&[], false), "{hovering}");

    let pressed_at = time_out(
        &mut driver,
        &mut host,
        &waker,
        3,
        "input.inject",
        &mouse(vec![
            to(60.0),
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
        ]),
        Instant::now(),
    );
    let pressing = result_of(ask_at(
        &mut driver,
        &mut host,
        &waker,
        4,
        "session.holds",
        &json!({}),
        pressed_at,
    ));
    assert_eq!(input_of(&pressing), input(&[], true), "{pressing}");
    for _ in 0..4 {
        let _ = host.pump(Duration::from_millis(16));
    }
    let pressed = result_of(ask_at(
        &mut driver,
        &mut host,
        &waker,
        5,
        "session.holds",
        &json!({}),
        pressed_at,
    ));
    assert_eq!(input_of(&pressed), input(&["mouse"], false), "{pressed}");

    let _ = result_of(ask_at(
        &mut driver,
        &mut host,
        &waker,
        6,
        "input.release_actions",
        &json!({ "window": window }),
        pressed_at,
    ));
    let released = result_of(ask_at(
        &mut driver,
        &mut host,
        &waker,
        7,
        "session.holds",
        &json!({}),
        pressed_at,
    ));
    assert_eq!(input_of(&released), input(&[], false), "{released}");
}

/// In a hidden window, which draws no frame, an injection the window took stays queued, and so does
/// the release of a contact it holds; a `session.holds` sent after either is answered anyway, naming
/// the input still to play beside what is down until it does.
#[test]
fn session_holds_answers_in_a_window_that_draws_no_frame() {
    for is_down_before in [false, true] {
        let service = service(Limits::default(), None);
        let (mut host, _agent, _presses) = shown(&service);
        let waker = CountingWaker::new().shared().waker();
        let mut driver = greeted(&service, Instant::now(), &waker);
        let window = windows(&mut driver, &mut host, &waker)[0];
        // The lease opens at the first call, in a drain of the shown window.
        let _ = result_of(ask(
            &mut driver,
            &mut host,
            &waker,
            1,
            "perf.start",
            &json!({ "window": window }),
        ));
        let press = json!(InputParams::new(
            window,
            ActionSequence::new(vec![InputSource::Pointer {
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
            }]),
        ));
        let (method, params) = if is_down_before {
            let _ = result_of(ask(
                &mut driver,
                &mut host,
                &waker,
                2,
                "input.inject",
                &press,
            ));
            ("input.release_actions", json!({ "window": window }))
        } else {
            ("input.inject", press)
        };
        host.set_window_visible(false);
        let at = time_out(
            &mut driver,
            &mut host,
            &waker,
            3,
            method,
            &params,
            Instant::now(),
        );
        let held = result_of(ask_at(
            &mut driver,
            &mut host,
            &waker,
            4,
            "session.holds",
            &json!({}),
            at,
        ));
        let pointers: &[&str] = if is_down_before { &["finger"] } else { &[] };
        assert_eq!(
            input_of(&held),
            json!({ "pointers": pointers, "keys": [], "gesture": false, "input_queued": true }),
            "{method}: {held}"
        );
    }
}

/// Two contacts and two keys pressed in turn are listed as they went down, the earliest first,
/// not sorted by name.
#[test]
fn session_holds_lists_contacts_and_keys_in_the_order_they_went_down() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let mut driver = greeted(&service, Instant::now(), &waker);
    let window = windows(&mut driver, &mut host, &waker)[0];
    let at = |x: f64| PointerAction::Move {
        to: LogicalPoint::new(x, 50.0),
        duration_ms: 0,
        pressure: None,
    };
    let down = || PointerAction::Down {
        button: PointerButton::Primary,
        pressure: None,
    };
    let press = InputParams::new(
        window,
        ActionSequence::new(vec![
            InputSource::Pointer {
                id: "zeta".to_owned(),
                device: PointerDevice::Touch,
                actions: vec![at(40.0), down()],
            },
            InputSource::Pointer {
                id: "alpha".to_owned(),
                device: PointerDevice::Touch,
                actions: vec![at(80.0), at(80.0), down()],
            },
            InputSource::Keys {
                id: "keyboard".to_owned(),
                actions: vec![
                    KeyAction::Down {
                        key: "a".to_owned(),
                    },
                    KeyAction::Down {
                        key: "Shift".to_owned(),
                    },
                ],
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
    let held = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        2,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(
        input_of(&held),
        json!({
            "pointers": ["zeta", "alpha"],
            "keys": ["a", "Shift"],
            "gesture": false,
            "input_queued": false,
        }),
        "{held}"
    );
}

/// A trackpad gesture the driver began and left under way is the driver lease's gesture: its
/// answer says so, and an observer of the same window, whose lease began none, says not.
#[test]
fn session_holds_names_the_gesture_under_way_for_the_lease_that_began_it() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let mut driver = greeted(&service, Instant::now(), &waker);
    let mut observer = greeted_as(&service, Instant::now(), &waker, Some("observer")).0;
    let window = windows(&mut driver, &mut host, &waker)[0];
    let begin = InputParams::new(
        window,
        ActionSequence::new(vec![InputSource::Trackpad {
            id: "trackpad".to_owned(),
            actions: vec![
                TrackpadAction::Begin {
                    at: LogicalPoint::new(50.0, 50.0),
                },
                TrackpadAction::Pan { dx: 0.0, dy: 10.0 },
            ],
        }]),
    );
    let _ = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        1,
        "input.inject",
        &json!(begin),
    ));
    let held = result_of(ask(
        &mut driver,
        &mut host,
        &waker,
        2,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(held["windows"][0]["gesture"], json!(true), "{held}");
    assert_eq!(held["windows"][0]["pointers"], json!([]), "{held}");
    let _ = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        1,
        "perf.start",
        &json!({ "window": window }),
    ));
    let observed = result_of(ask(
        &mut observer,
        &mut host,
        &waker,
        2,
        "session.holds",
        &json!({}),
    ));
    assert_eq!(
        observed["windows"][0]["gesture"],
        json!(false),
        "{observed}"
    );
}

/// A connection that holds a span in each of two windows lists them in window order, whichever
/// answered first.
#[test]
fn session_holds_lists_windows_in_window_order() {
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
    let mut listed = windows(&mut session, &mut host, &waker);
    assert_eq!(listed.len(), 2, "both windows are served: {listed:?}");
    // The later window is called first, so its lease is the conversation's first.
    for (id, window) in [(1, listed[1]), (2, listed[0])] {
        let _ = result_of(ask(
            &mut session,
            &mut host,
            &waker,
            id,
            "perf.start",
            &json!({ "window": window }),
        ));
    }
    let held = result_of(ask(
        &mut session,
        &mut host,
        &waker,
        3,
        "session.holds",
        &json!({}),
    ));
    listed.sort();
    let answered: Vec<WindowId> = held["windows"]
        .as_array()
        .expect("a list of windows")
        .iter()
        .map(|entry| {
            serde_json::from_value::<WindowId>(entry["window"].clone()).expect("a window id")
        })
        .collect::<Vec<WindowId>>();
    assert_eq!(answered, listed, "{held}");
}

/// A connection holds a span in a window and asks what it holds; the window's runtime goes before
/// its owner answers. The answer lists no window and is no error: a lease whose owner went holds
/// nothing.
#[test]
fn session_holds_leaves_out_a_window_whose_owner_went_while_it_was_asked() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let mut session = greeted(&service, Instant::now(), &waker);
    let window = windows(&mut session, &mut host, &waker)[0];
    let _ = result_of(ask(
        &mut session,
        &mut host,
        &waker,
        1,
        "perf.start",
        &json!({ "window": window }),
    ));

    let now = Instant::now();
    session.receive(
        &line(&json!({ "id": 2, "method": "session.holds", "params": {} })),
        now,
    );
    session.poll(now, &waker);
    assert!(
        transmitted(&mut session).is_empty(),
        "no owner has answered"
    );
    drop(host);
    session.poll(now, &waker);
    let answer = transmitted(&mut session)
        .into_iter()
        .find(|line| line["id"] == 2)
        .expect("session.holds is answered once the owner went");
    assert_eq!(
        result_of(answer),
        json!({ "windows": [], "app_subscriptions": [] }),
    );
}
