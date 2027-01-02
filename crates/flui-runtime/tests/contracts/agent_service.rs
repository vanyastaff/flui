//! The development agent's service (ADR-0288) holds a whole conversation with no thread, no
//! socket and no clock of its own: the test hands it lines and instants, pumps the window's
//! owner, and reads the lines it transmits. A waker tells the transport when there is more to
//! do.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::task::Waker;
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::testing::goals::Goals;
use flui_interaction::events::Code;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::PlatformInput;
use flui_protocol::app::{
    AppConfigReading, DiagnosticsProfile, ExitPolicy, HeapReading, WindowDefaults,
};
use flui_protocol::geometry::LogicalSize;
use flui_protocol::native_recording::Line as NativeLine;
use flui_protocol::{
    act::ActParams, events::ReloadEvent, geometry::LogicalPoint, input::ActionSequence,
    input::InputParams, input::InputSource, input::PointerAction, input::PointerButton,
    input::PointerDevice, input::TapParams, locator::Locator, locator::Target, overlay::BuildState,
    overlay::BuildStatusParams, overlay::Diagnostic, overlay::Diagnostics,
    overlay::MAX_DIAGNOSTICS, overlay::SourceLocation, reload::CodeVersion, reload::ProcessOutcome,
    reload::ViewsBehind, session::AppDescription, session::Epoch, tree::WindowId, wire::ActionName,
};
use flui_runtime::agent::{AcceptRefusal, Limits, Service, ServiceConfig, Session, Status};
use flui_runtime::ui_runtime::{NativeForms, NativeLines};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::CloseReason;
use serde_json::{Value, json};
use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use crate::agent_wire::naming;
use crate::agent_wire::{
    Counter, Served, TOKEN, client_bytes_are_answered_or_refused_in_whole_lines, greeted,
    greeted_as, hello_as, leased, line, listed_window, service, shown, transmitted,
};

fn hello(token: &str) -> Vec<u8> {
    hello_as(token, None)
}

fn press_go(id: u64) -> Vec<u8> {
    let params = ActParams::new(Target::Locator(Locator::named("Go")), ActionName::Invoke);
    line(&json!({ "id": id, "method": "element.perform_action", "params": params }))
}

/// Requests run in order, one at a time, each answered once the window's owner drains it: the
/// owner's answer wakes the transport, and the next request starts only after the one before
/// answered, so an act followed by another sees the first one's effect.
#[test]
fn a_conversation_answers_in_order_as_the_owner_drains_and_wakes_its_transport() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let wakes = CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&wakes));
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    leased(&mut session, &mut host, now, &waker);

    let mut both = press_go(1);
    both.extend(press_go(2));
    session.receive(&both, now);
    session.poll(now, &waker);
    assert!(
        transmitted(&mut session).is_empty(),
        "nothing answers before the owner drains"
    );
    let woken = wakes.count();

    let _ = host.pump(Duration::ZERO);
    assert!(
        wakes.count() > woken,
        "the owner's answer woke the transport"
    );
    session.poll(now, &waker);
    let first = transmitted(&mut session);
    assert_eq!(
        first.len(),
        1,
        "the second request waits for the first: {first:?}"
    );
    assert_eq!(first[0]["id"], 1, "{first:?}");
    assert!(first[0].get("result").is_some(), "{first:?}");
    assert_eq!(presses.load(Ordering::SeqCst), 1);

    let _ = host.pump(Duration::from_millis(16));
    session.poll(now, &waker);
    let second = transmitted(&mut session);
    assert_eq!(second.len(), 1, "{second:?}");
    assert_eq!(second[0]["id"], 2, "{second:?}");
    assert_eq!(
        presses.load(Ordering::SeqCst),
        2,
        "each act ran once, in order"
    );
}

/// An answer the transport took is a place given back: a conversation that holds one request at a
/// time takes any number of them in turn.
#[test]
fn a_call_takes_the_place_of_the_one_answered_before_it() {
    let one_at_a_time = Limits {
        queue: 1,
        ..Limits::default()
    };
    let service = service(one_at_a_time, None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    for id in 1..=3 {
        session.receive(&press_go(id), now);
        let answered = exchange(&mut session, &mut host, now, &waker);
        assert_eq!(
            answer_of(&answered, id)["error"],
            Value::Null,
            "{answered:?}"
        );
    }
    assert_eq!(presses.load(Ordering::SeqCst), 3);
}

/// A host that draws no pixels says so before it is asked: its hello lists no `window.screenshot`,
/// and a call of it is refused by name.
#[test]
fn a_host_without_pixels_lists_no_screenshot() {
    let service = service(Limits::default(), None);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = service.accept(now).expect("a conversation");
    session.receive(&hello(TOKEN), now);
    session.poll(now, &waker);
    let greeting = transmitted(&mut session);
    let methods = greeting[0]["hello"]["capabilities"]["methods"]
        .as_array()
        .expect("the hello lists the methods served");
    assert!(methods.contains(&json!("window.snapshot")), "{methods:?}");
    assert!(
        !methods.contains(&json!("window.screenshot")),
        "{methods:?}"
    );

    session.receive(
        &line(&json!({ "id": 1, "method": "window.screenshot", "params": { "window": "w1" } })),
        now,
    );
    let refused = until_answered(&mut session, 1, now, &waker);
    assert_eq!(
        answer_of(&refused, 1)["error"]["code"],
        "not_supported",
        "{refused:?}"
    );
}

/// Every service answers the description it stores by one rule, whichever way it came in: its
/// texts cut to the bound at a character, and FLUI's version the service's own. Fails if
/// `describe` stores what it is handed, or if a host's word for FLUI's version stands.
#[test]
fn a_description_is_bounded_and_versioned_however_it_was_stored() {
    let long = "ы".repeat(AppDescription::MAX_TEXT);
    let described = || {
        AppDescription::new(&long, "headless")
            .with_id(&long)
            .with_flui("not this one")
    };
    let kept = "ы".repeat(AppDescription::MAX_TEXT / 2);
    let config = |exit_policy| {
        let window = WindowDefaults::new(&long, LogicalSize::new(800.0, 600.0));
        AppConfigReading::new(window, DiagnosticsProfile::Development, exit_policy)
    };
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: Some(config(ExitPolicy::OnLastWindowClosed)),
        serves_window_screenshot: false,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: described(),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let policy = |id, session: &mut Session| {
        session.receive(
            &line(&json!({ "id": id, "method": "app.build", "params": {} })),
            now,
        );
        let lines = until_answered(session, id, now, &waker);
        let build = &answer_of(&lines, id)["result"];
        assert_eq!(build["name"], json!(kept), "{build}");
        assert_eq!(build["id"], json!(kept), "{build}");
        assert_eq!(build["flui"], env!("CARGO_PKG_VERSION"), "{build}");
        session.receive(
            &line(&json!({ "id": id + 1, "method": "app.config", "params": {} })),
            now,
        );
        let lines = until_answered(session, id + 1, now, &waker);
        let config = &answer_of(&lines, id + 1)["result"];
        assert_eq!(config["window"]["title"], json!(kept), "{config}");
        config["exit_policy"].clone()
    };
    assert_eq!(policy(1, &mut session), "on_last_window_closed");

    service.describe(described(), Some(config(ExitPolicy::ExplicitQuit)));
    assert_eq!(
        policy(3, &mut session),
        "explicit_quit",
        "a conversation already open is answered from the later description"
    );
}

/// A service handed no configuration has none to answer: its hello lists `app.build` without
/// `app.config`, and a call of the latter is refused by its name.
#[test]
fn a_service_refuses_a_configuration_it_was_not_given() {
    let service = service(Limits::default(), None);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = service.accept(now).expect("a conversation");
    session.receive(&hello(TOKEN), now);
    session.poll(now, &waker);
    let greeting = transmitted(&mut session);
    let methods = greeting[0]["hello"]["capabilities"]["methods"]
        .as_array()
        .expect("the hello lists the methods served");
    assert!(methods.contains(&json!("app.build")), "{methods:?}");
    assert!(!methods.contains(&json!("app.config")), "{methods:?}");

    session.receive(
        &line(&json!({ "id": 1, "method": "app.config", "params": {} })),
        now,
    );
    let refused = until_answered(&mut session, 1, now, &waker);
    let error = &answer_of(&refused, 1)["error"];
    assert_eq!(error["code"], "not_supported", "{refused:?}");
    assert!(error.to_string().contains("app.config"), "{error}");
}

/// `app.memory` answers the count of the host that has one, read as it is asked, and says so of a host
/// that has none: it is served either way, for whether a heap is counted is a matter of the build.
#[test]
fn a_service_reads_the_heap_where_its_host_counts_it() {
    static HELD: AtomicU64 = AtomicU64::new(4096);
    fn counted() -> HeapReading {
        HeapReading::InUse {
            bytes: HELD.load(Ordering::Relaxed),
        }
    }
    let now = Instant::now();
    let read = |session: &mut Session, id: u64| {
        session.receive(
            &line(&json!({ "id": id, "method": "app.memory", "params": {} })),
            now,
        );
        let lines = until_answered(session, id, now, Waker::noop());
        answer_of(&lines, id)["result"]["heap"].clone()
    };
    let service = Service::new(ServiceConfig {
        records_native: false,
        config: None,
        serves_window_screenshot: false,
        read_heap: Some(counted),
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("counter", "headless"),
        limits: Limits::default(),
        on_driver_gone: None,
    });
    let mut session = greeted(&service, now, Waker::noop());
    let heap = |bytes: u64| json!({ "kind": "in_use", "bytes": bytes });
    assert_eq!(read(&mut session, 1), heap(4096));
    HELD.store(8192, Ordering::Relaxed);
    assert_eq!(read(&mut session, 2), heap(8192));

    let uncounted = self::service(Limits::default(), None);
    let mut session = greeted(&uncounted, now, Waker::noop());
    assert_eq!(read(&mut session, 1)["kind"], "not_measured");
}

/// A conversation that does not open with the right hello in time closes without a word.
#[test]
fn a_conversation_without_the_right_hello_in_time_closes_without_a_word() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();

    let mut silent = service.accept(now).expect("a conversation");
    let due = now + Limits::default().handshake_timeout;
    assert_eq!(silent.next_deadline(), Some(due));
    silent.poll(due, &waker);
    assert_eq!(silent.status(), Status::Closed);
    assert!(silent.transmit().is_none());

    let mut wrong = service.accept(now).expect("a conversation");
    wrong.receive(&hello("not-the-token"), now);
    wrong.poll(now, &waker);
    assert_eq!(wrong.status(), Status::Closed);
    assert!(wrong.transmit().is_none());
}

/// The service takes as many conversations as its limit, one more once one ends, and none once
/// stopped; stopping wakes and closes the open ones.
#[test]
fn the_service_takes_conversations_up_to_its_limit_and_none_once_stopped() {
    let limits = Limits {
        max_connections: 2,
        ..Limits::default()
    };
    let service = service(limits, None);
    let wakes = CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&wakes));
    let now = Instant::now();
    let first = greeted(&service, now, &waker);
    let mut second = service.accept(now).expect("a second conversation");
    second.poll(now, &waker);
    assert_eq!(service.accept(now).err(), Some(AcceptRefusal::Full));
    drop(first);
    let mut third = service.accept(now).expect("the first one's place");
    third.poll(now, &waker);

    let woken = wakes.count();
    service.stop();
    assert!(
        wakes.count() >= woken + 2,
        "stopping woke both conversations"
    );
    for session in [&mut second, &mut third] {
        session.poll(now, &waker);
        assert_eq!(session.status(), Status::Closed);
    }
    assert_eq!(service.accept(now).err(), Some(AcceptRefusal::Stopped));
}

/// One development session attaches all its tools at once: `flui run` with its build reports and
/// its reload outcomes, two `flui mcp` that read, one of which drives, `flui drive`, `flui perf`
/// and `flui record`.
#[test]
fn the_tools_of_one_development_session_attach_at_once() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut attached = vec![greeted(&service, now, &waker)];
    for tool in [
        "build reports",
        "reload outcomes",
        "a model that reads",
        "another model",
        "flui drive",
        "flui perf",
        "flui record",
    ] {
        let mut session = service
            .accept(now)
            .unwrap_or_else(|accept_refusal| panic!("{tool} finds no place: {accept_refusal:?}"));
        session.receive(&hello_as(TOKEN, Some("observer")), now);
        session.poll(now, &waker);
        assert_eq!(transmitted(&mut session).len(), 1, "{tool} is greeted");
        attached.push(session);
    }
    for session in &attached {
        assert_eq!(session.status(), Status::Open, "every one of them stays");
    }
}

/// The hello's answer to a conversation refused at its hello, and where that leaves it.
fn refused_hello(service: &Service, now: Instant, waker: &Waker, role: Option<&str>) -> Value {
    let mut session = service.accept(now).expect("a conversation");
    session.receive(&hello_as(TOKEN, role), now);
    session.poll(now, waker);
    let refusal = transmitted(&mut session);
    assert_eq!(refusal.len(), 1, "one line refuses the hello: {refusal:?}");
    assert!(refusal[0].get("hello").is_none(), "{refusal:?}");
    assert_ne!(session.status(), Status::Open, "{refusal:?}");
    refusal[0]["error"].clone()
}

/// One conversation drives the app at a time: a second driver's hello is refused `not_driver`
/// until the first goes. An observer is admitted beside the driver, told only the methods it
/// may call, and refused `not_driver` when it acts, which reaches the app no more.
#[test]
fn one_driver_at_a_time_and_an_observer_never_changes_the_app() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut driver, welcome) = greeted_as(&service, now, &waker, None);
    let methods = &welcome["hello"]["capabilities"]["methods"];
    assert!(
        methods
            .as_array()
            .is_some_and(|methods| methods.contains(&json!("element.perform_action"))),
        "the driver may act: {methods}"
    );

    let refused = refused_hello(&service, now, &waker, Some("driver"));
    assert_eq!(refused["code"], "not_driver", "{refused}");
    assert_eq!(refused["retry"], "soon", "{refused}");

    let (mut observer, welcome) = greeted_as(&service, now, &waker, Some("observer"));
    let methods = &welcome["hello"]["capabilities"]["methods"];
    assert!(
        methods.as_array().is_some_and(|methods| {
            methods.contains(&json!("window.snapshot"))
                && methods.contains(&json!("events.subscribe"))
                && !methods.contains(&json!("element.perform_action"))
        }),
        "an observer is told it reads and subscribes: {methods}"
    );
    assert_eq!(
        welcome["hello"]["capabilities"]["events"],
        json!([
            "window.frame",
            "window.closed",
            "window.snapshot_changed",
            "window.announcement_added",
            "window.log_entry_added",
            "input.entry_added",
            "window.dialog_opened",
            "window.dialog_closed",
            "app.reloaded",
        ]),
        "the events a filter may name"
    );
    leased(&mut observer, &mut host, now, &waker);
    observer.receive(&press_go(1), now);
    observer.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    observer.poll(now, &waker);
    let answer = transmitted(&mut observer);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(answer[0]["id"], 1, "{answer:?}");
    assert_eq!(answer[0]["error"]["code"], "not_driver", "{answer:?}");
    assert_eq!(answer[0]["error"]["retry"], "never", "{answer:?}");
    assert_eq!(
        presses.load(Ordering::SeqCst),
        0,
        "an observer's act never ran"
    );

    leased(&mut driver, &mut host, now, &waker);
    driver.receive(&press_go(2), now);
    driver.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    driver.poll(now, &waker);
    let answer = transmitted(&mut driver);
    assert!(
        answer[0].get("result").is_some(),
        "the driver acts: {answer:?}"
    );
    assert_eq!(presses.load(Ordering::SeqCst), 1);

    drop(observer);
    let refused = refused_hello(&service, now, &waker, None);
    assert_eq!(
        refused["code"], "not_driver",
        "an observer's end frees no seat: {refused}"
    );
    drop(driver);
    let (_next, _) = greeted_as(&service, now, &waker, None);
}

/// An observer is told it may report a build, and the window serves its report; a call of its
/// that acts is still refused `not_driver` and never reaches the app.
#[test]
fn an_observer_reports_a_build_and_is_still_refused_an_act() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut observer, welcome) = greeted_as(&service, now, &waker, Some("observer"));
    let methods = &welcome["hello"]["capabilities"]["methods"];
    assert!(
        methods
            .as_array()
            .is_some_and(|methods| methods.contains(&json!("overlay.show_build_status"))),
        "an observer is told it may annotate: {methods}"
    );

    leased(&mut observer, &mut host, now, &waker);
    observer.receive(
        &line(&json!({ "id": 1, "method": "window.list", "params": {} })),
        now,
    );
    observer.poll(now, &waker);
    let listed = transmitted(&mut observer);
    let window = serde_json::from_value::<WindowId>(listed[0]["result"]["windows"][0].clone())
        .expect("the window's id");
    let mut errors = Diagnostics::new();
    errors.push(Diagnostic::new(
        "expected `;`".to_owned(),
        Some(SourceLocation::new("src/main.rs".to_owned(), 3, 7)),
    ));
    let report = BuildStatusParams::new(window, BuildState::Failed(errors));
    observer.receive(
        &line(&json!({ "id": 2, "method": "overlay.show_build_status", "params": report })),
        now,
    );
    observer.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    observer.poll(now, &waker);
    let answer = transmitted(&mut observer);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(answer[0]["id"], 2, "{answer:?}");
    assert!(
        answer[0].get("result").is_some(),
        "the window serves an observer's report: {answer:?}"
    );

    // A report with more diagnostics than a window shows is refused as it is read.
    let over = vec![json!({ "message": "expected `;`", "location": null }); MAX_DIAGNOSTICS + 1];
    observer.receive(
        &line(
            &json!({ "id": 10, "method": "overlay.show_build_status", "params": {
            "window": window, "state": { "failed": { "diagnostics": over, "omitted": 0 } }
        } }),
        ),
        now,
    );
    observer.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    observer.poll(now, &waker);
    let answer = transmitted(&mut observer);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(answer[0]["id"], 10, "{answer:?}");
    assert_eq!(
        answer[0]["error"]["code"], "invalid_argument",
        "a report past the bound is refused: {answer:?}"
    );

    observer.receive(&press_go(3), now);
    observer.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    observer.poll(now, &waker);
    let answer = transmitted(&mut observer);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(answer[0]["error"]["code"], "not_driver", "{answer:?}");
    assert_eq!(
        presses.load(Ordering::SeqCst),
        0,
        "an observer's act never ran"
    );
}

/// A build report the window has not answered by its deadline answers `timeout` with retry `soon`,
/// as a read does, and no `may_have_run` effect: the window keeps only the last report, so a resend
/// shows the same whether or not the first was shown.
#[test]
fn a_report_past_its_deadline_may_be_sent_again() {
    let limits = Limits {
        reply_timeout: Duration::from_millis(100),
        ..Limits::default()
    };
    let service = service(limits, None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut observer, _) = greeted_as(&service, now, &waker, Some("observer"));
    observer.receive(
        &line(&json!({ "id": 1, "method": "window.list", "params": {} })),
        now,
    );
    observer.poll(now, &waker);
    let listed = transmitted(&mut observer);
    let window = serde_json::from_value::<WindowId>(listed[0]["result"]["windows"][0].clone())
        .expect("the window's id");
    let report = BuildStatusParams::new(window, BuildState::Building);
    observer.receive(
        &line(&json!({ "id": 2, "method": "overlay.show_build_status", "params": report })),
        now,
    );
    observer.poll(now, &waker);
    let deadline = now + Duration::from_millis(100);
    observer.poll(deadline, &waker);
    let answer = transmitted(&mut observer);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(answer[0]["error"]["code"], "timeout", "{answer:?}");
    assert_eq!(answer[0]["error"]["retry"], "soon", "{answer:?}");
    assert!(
        answer[0]["error"].get("effect").is_none(),
        "an annotation is resent, not read back: {answer:?}"
    );
    let _ = host.pump(Duration::ZERO);
}

/// The span `session`'s lease holds in `window`, read with `session.holds` as request `id`.
fn holds_a_span(
    session: &mut Session,
    host: &mut HeadlessHost,
    id: u64,
    now: Instant,
    waker: &Waker,
) -> bool {
    session.receive(
        &line(&json!({ "id": id, "method": "session.holds", "params": {} })),
        now,
    );
    let lines = exchange(session, host, now, waker);
    let holds = &answer_of(&lines, id)["result"]["windows"];
    assert_eq!(holds.as_array().map(Vec::len), Some(1), "{lines:?}");
    holds[0]["span"]
        .as_bool()
        .unwrap_or_else(|| panic!("a lease's holds say whether a span runs: {lines:?}"))
}

/// `answer` is the one line that says a request the window had not taken is withdrawn: it changed
/// nothing, and may be sent again.
fn assert_withdrawn_unrun(answer: &[Value]) {
    assert_eq!(answer.len(), 1, "{answer:?}");
    let error = &answer[0]["error"];
    assert_eq!(
        (&error["code"], &error["retry"], error.get("effect")),
        (&json!("timeout"), &json!("soon"), None),
        "{answer:?}"
    );
}

/// A `perf.start` the window has not taken by its deadline makes no span, so the client that asks
/// again gets the one it wants, not the refusal of a second (ADR-0421 §4).
#[test]
fn a_start_past_its_deadline_is_made_when_it_is_asked_again() {
    let limits = Limits {
        reply_timeout: Duration::from_millis(100),
        ..Limits::default()
    };
    let service = service(limits, None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    let start =
        |id| line(&json!({ "id": id, "method": "perf.start", "params": { "window": window } }));
    session.receive(&start(1), now);
    session.poll(now, &waker);
    let deadline = session
        .next_deadline()
        .expect("a request sent to its window has a deadline");
    session.poll(deadline, &waker);
    assert_withdrawn_unrun(&transmitted(&mut session));
    assert!(
        !holds_a_span(&mut session, &mut host, 2, deadline, &waker),
        "the withdrawn start never ran"
    );

    session.receive(&start(3), deadline);
    let started = exchange(&mut session, &mut host, deadline, &waker);
    assert!(
        answer_of(&started, 3).get("result").is_some(),
        "{started:?}"
    );
    assert!(holds_a_span(&mut session, &mut host, 4, deadline, &waker));
}

/// A `perf.stop` the window has not taken by its deadline ends no span, so the report is the
/// client's when it asks again, not lost with the answer nobody read (ADR-0421 §4).
#[test]
fn a_stop_past_its_deadline_keeps_its_report() {
    let limits = Limits {
        reply_timeout: Duration::from_millis(100),
        ..Limits::default()
    };
    let service = service(limits, None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    session.receive(
        &line(&json!({ "id": 1, "method": "perf.start", "params": { "window": window } })),
        now,
    );
    let started = exchange(&mut session, &mut host, now, &waker);
    assert!(
        answer_of(&started, 1).get("result").is_some(),
        "{started:?}"
    );

    let stop =
        |id| line(&json!({ "id": id, "method": "perf.stop", "params": { "window": window } }));
    session.receive(&stop(2), now);
    session.poll(now, &waker);
    let deadline = session
        .next_deadline()
        .expect("a request sent to its window has a deadline");
    session.poll(deadline, &waker);
    assert_withdrawn_unrun(&transmitted(&mut session));
    assert!(
        holds_a_span(&mut session, &mut host, 3, deadline, &waker),
        "the withdrawn stop never ran"
    );

    session.receive(&stop(4), deadline);
    let stopped = exchange(&mut session, &mut host, deadline, &waker);
    assert!(
        answer_of(&stopped, 4)["result"].is_object(),
        "the report: {stopped:?}"
    );
    assert!(!holds_a_span(&mut session, &mut host, 5, deadline, &waker));
}

/// The driver's end runs the obligation, once, and an observer's does not; after it the app is
/// ending, and a driver's hello is answered `shutting_down`. A service that stopped runs it no
/// more.
#[test]
fn the_drivers_end_runs_its_obligation_once_and_not_after_a_stop() {
    let gone = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&gone);
    let service = service(
        Limits::default(),
        Some(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })),
    );
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let driver = greeted(&service, now, &waker);
    let (observer, _) = greeted_as(&service, now, &waker, Some("observer"));
    drop(observer);
    assert_eq!(
        gone.load(Ordering::SeqCst),
        0,
        "an observer's end asks nothing"
    );
    drop(driver);
    assert_eq!(gone.load(Ordering::SeqCst), 1, "the driver's end asks once");
    let refused = refused_hello(&service, now, &waker, None);
    assert_eq!(refused["code"], "shutting_down", "{refused}");
    let (observer, _) = greeted_as(&service, now, &waker, Some("observer"));
    drop(observer);
    assert_eq!(gone.load(Ordering::SeqCst), 1, "no driver came after");

    let stopped_gone = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&stopped_gone);
    let stopped = service_with_obligation(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let driver = greeted(&stopped, now, &waker);
    stopped.stop();
    drop(driver);
    assert_eq!(
        stopped_gone.load(Ordering::SeqCst),
        0,
        "a driver let go by a stop is not gone"
    );
}

fn service_with_obligation(gone: impl Fn() + Send + Sync + 'static) -> Service {
    service(Limits::default(), Some(Box::new(gone)))
}

/// A subscription streams the window's events between answers, each one waking the transport.
#[test]
fn a_subscription_streams_the_windows_events_as_it_publishes_them() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let wakes = CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&wakes));
    let now = Instant::now();
    // It watches as an observer while the driver below acts.
    let (mut session, _) = greeted_as(&service, now, &waker, Some("observer"));

    let subscribe = json!({
        "id": 1,
        "method": "events.subscribe",
        "params": { "events": [{ "event": "window.frame" }, { "event": "window.snapshot_changed" }] },
    });
    leased(&mut session, &mut host, now, &waker);
    session.receive(&line(&subscribe), now);
    session.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    session.poll(now, &waker);
    let subscribed = transmitted(&mut session);
    assert_eq!(subscribed.len(), 1, "{subscribed:?}");
    assert_eq!(subscribed[0]["result"]["subscription"], 1, "{subscribed:?}");

    // Another conversation's press commits a frame with a new tree: only the window's events
    // wake this one.
    let actor_waker = CountingWaker::new().shared().waker();
    let mut actor = greeted(&service, now, &actor_waker);
    leased(&mut actor, &mut host, now, &actor_waker);
    actor.receive(&press_go(1), now);
    actor.poll(now, &actor_waker);
    let woken = wakes.count();
    let _ = host.pump(Duration::from_millis(16));
    let _ = host.pump(Duration::from_millis(16));
    assert!(
        wakes.count() > woken,
        "the window's events woke the transport"
    );
    session.poll(now, &waker);
    let events = transmitted(&mut session);
    for kind in ["window.frame", "window.snapshot_changed"] {
        assert!(
            events.iter().any(|event| event["event"] == kind),
            "a {kind} event follows the press's frame: {events:?}"
        );
    }
}

/// What a connection's injected input holds is the connection's: it stays down between calls,
/// and the connection's going lets it go, as a release would.
#[test]
fn input_a_connection_holds_is_let_go_when_it_goes() {
    let service = service(Limits::default(), None);
    let mut agent = HeadlessDevAgent::attach(Served(service.clone()));
    let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200)).with_dev_agent(&mut agent);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = |name: &'static str| {
        let seen = std::rc::Rc::clone(&seen);
        move |_: &mut flui_view::EventContext<'_>,
              _: flui_interaction::pointer::PointerDispatch<'_>| {
            seen.borrow_mut().push(name);
        }
    };
    host.attach(
        &flui_widgets::Listener::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .on_pointer_down(log("down"))
            .on_pointer_up(log("up"))
            .on_pointer_cancel(log("cancel"))
            .child(flui_widgets::SizedBox::new(200.0, 200.0)),
    )
    .expect("mount");
    let _ = host.pump(Duration::from_millis(16));
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut session, welcome) = greeted_as(&service, now, &waker, None);
    for method in ["input.inject", "input.release_actions"] {
        assert!(
            welcome["hello"]["capabilities"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.contains(&json!(method))),
            "the hello lists {method}: {welcome}"
        );
    }

    session.receive(
        &line(&json!({ "id": 1, "method": "window.list", "params": {} })),
        now,
    );
    session.poll(now, &waker);
    let listed = transmitted(&mut session);
    let window = serde_json::from_value::<WindowId>(listed[0]["result"]["windows"][0].clone())
        .expect("the window's id");
    let press = InputParams::new(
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
    );
    session.receive(
        &line(&json!({ "id": 2, "method": "input.inject", "params": press })),
        now,
    );
    let mut answer = Vec::new();
    for _ in 0..10 {
        session.poll(now, &waker);
        answer = transmitted(&mut session);
        if !answer.is_empty() {
            break;
        }
        let _ = host.pump(Duration::from_millis(16));
    }
    assert_eq!(answer.len(), 1, "the press answers: {answer:?}");
    assert_eq!(answer[0]["result"]["via"], "synthetic", "{answer:?}");
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    assert_eq!(
        *seen.borrow(),
        ["down"],
        "the contact stays down between calls"
    );

    drop(session);
    let _ = host.pump(Duration::from_millis(16));
    assert_eq!(
        *seen.borrow(),
        ["down", "cancel"],
        "the connection's going let its contact go"
    );
}

/// A key pressed on the window, one row of a recording.
fn key(code: Code) -> PlatformInput {
    PlatformInput::Keyboard(KeyEventBuilder::new(code).build())
}

/// Poll `session`, let the window's owner drain what it asked, poll again, and take the lines.
/// A conversation's first call to a window opens its lease there, which one owner turn
/// delivers before the call goes in (ADR-0421 §2), so a turn that answered nothing is followed
/// by one more.
fn exchange(
    session: &mut Session,
    host: &mut HeadlessHost,
    now: Instant,
    waker: &Waker,
) -> Vec<Value> {
    session.poll(now, waker);
    for _ in 0..2 {
        let _ = host.pump(Duration::ZERO);
        session.poll(now, waker);
        let lines = transmitted(session);
        if !lines.is_empty() {
            return lines;
        }
    }
    Vec::new()
}

/// Every line `session` sends until the answer to request `id`, polling as the transport
/// would once it has written what was there.
fn until_answered(session: &mut Session, id: u64, now: Instant, waker: &Waker) -> Vec<Value> {
    let mut lines = Vec::new();
    for _ in 0..1000 {
        session.poll(now, waker);
        lines.extend(transmitted(session));
        if lines.last().is_some_and(|line| line["id"] == id) {
            return lines;
        }
    }
    panic!("request {id} was not answered: {lines:?}");
}

/// Start recording `window` (the only one when `None`) on `session`: the answer, then the rows
/// recorded by the time it came (the frame that drained the request is one). The lease's stream
/// is read out before the answer goes, so the rows that frame wrote may precede it on the wire;
/// they are returned after it, in their order.
fn record(
    session: &mut Session,
    host: &mut HeadlessHost,
    window: Option<WindowId>,
    now: Instant,
    waker: &Waker,
) -> Vec<Value> {
    let params = flui_protocol::record::RecordParams::input(window);
    session.receive(
        &line(&json!({ "id": 1, "method": "recording.start", "params": params })),
        now,
    );
    let lines = exchange(session, host, now, waker);
    let (answer, rows): (Vec<Value>, Vec<Value>) =
        lines.iter().cloned().partition(|line| line["id"] == 1);
    assert!(
        answer.len() == 1 && rows.iter().all(|line| line["event"] == "recording.row"),
        "recording.start is answered once, among its rows: {lines:?}"
    );
    answer.into_iter().chain(rows).collect()
}

/// The answer to request `id` among `lines`, wherever the lease's lines put it.
fn answer_of(lines: &[Value], id: u64) -> &Value {
    lines
        .iter()
        .find(|line| line["id"] == id)
        .unwrap_or_else(|| panic!("request {id} is answered among the lines: {lines:?}"))
}

/// A `recording.stop` request `id` for the recording whose start answered among `started`: its
/// window and its number there.
fn stop_of(started: &[Value], id: u64) -> Vec<u8> {
    let answer = started
        .iter()
        .find(|line| line["result"]["recording"].is_u64())
        .unwrap_or_else(|| panic!("the start's answer is among the lines: {started:?}"));
    let result = &answer["result"];
    line(&json!({ "id": id, "method": "recording.stop", "params": {
        "window": result["window"], "recording": result["recording"]
    } }))
}

/// The rows of the `recording.row` events among `lines`, in order.
fn rows_of(lines: &[Value]) -> Vec<&Value> {
    lines
        .iter()
        .filter(|line| line["event"] == "recording.row")
        .map(|line| &line["params"]["row"])
        .collect()
}

/// How many of `rows` a recording counts as its own: every row but its `gap` and `end` rows.
fn counted(rows: &[&Value]) -> usize {
    rows.iter()
        .filter(|row| row.get("gap").is_none() && row.get("end").is_none())
        .count()
}

/// How many of `rows` are keys: the input rows that are not frames.
fn keys(rows: &[&Value]) -> usize {
    rows.iter()
        .filter(|row| {
            row.get("input")
                .is_some_and(|input| input["input"].get("frame").is_none())
        })
        .count()
}

/// A recording's rows go to the connection that started it, as `recording.row` events after the
/// answer that carries its header, until `recording.stop`: its `end` row goes out, then the answer
/// says what it came to, and the runtime records nothing more for it.
#[test]
fn a_recording_streams_the_runtimes_rows_to_its_connection_until_it_stops() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut recorder, welcome) = greeted_as(&service, now, &waker, Some("observer"));
    assert_eq!(
        welcome["hello"]["capabilities"]["record"],
        json!(["input"]),
        "the hello says what is recorded: {welcome}"
    );
    let mut other = greeted_as(&service, now, &waker, Some("observer")).0;

    let mut lines = record(&mut recorder, &mut host, None, now, &waker);
    assert_eq!(lines[0]["result"]["recording"], 1, "{lines:?}");
    let header = &lines[0]["result"]["header"];
    assert_eq!(
        (
            &header["flui_recording"],
            &header["clock"],
            &header["keep_text"]
        ),
        (
            &json!(flui_protocol::input_recording::FORMAT_VERSION),
            &json!("virtual"),
            &json!(false)
        ),
        "{header}"
    );
    assert_eq!(
        header["windows"].as_array().map(Vec::len),
        Some(1),
        "{header}"
    );
    assert!(host.input_taps().is_recording());

    host.dispatch(key(Code::KeyA));
    host.dispatch(key(Code::KeyB));
    recorder.poll(now, &waker);
    let recorded = transmitted(&mut recorder);
    assert!(
        recorded
            .iter()
            .all(|line| line["event"] == "recording.row" && line["params"]["recording"] == 1),
        "{recorded:?}"
    );
    assert_eq!(
        keys(&rows_of(&recorded)),
        2,
        "each key is a row: {recorded:?}"
    );
    lines.extend(recorded);
    other.poll(now, &waker);
    assert!(
        transmitted(&mut other).is_empty(),
        "another connection is sent none of its rows"
    );

    recorder.receive(&stop_of(&lines, 2), now);
    lines.extend(exchange(&mut recorder, &mut host, now, &waker));
    let (answer, lines) = lines.split_last().expect("recording.stop answers");
    let rows = rows_of(lines);
    assert_eq!(
        rows.last(),
        Some(&&json!({ "end": { "lost_rows": 0 } })),
        "the end row goes out before the answer: {lines:?}"
    );
    assert_eq!(
        (&answer["id"], &answer["result"]),
        (
            &json!(2),
            &json!({ "rows": counted(&rows), "lost_rows": 0, "complete": true })
        ),
        "{lines:?}"
    );
    assert!(
        !host.input_taps().is_recording(),
        "the stop removed its tap"
    );
    host.dispatch(key(Code::KeyC));
    recorder.poll(now, &waker);
    assert!(
        transmitted(&mut recorder).is_empty(),
        "nothing after its end"
    );
}

/// A recording ends with its `end` row when the window it was started on closes and when its
/// runtime goes, which ends the lease that held it, so a later `recording.stop` is answered with
/// the lease gone (ADR-0421 §2); the connection that started it going removes its tap with no row.
#[test]
fn a_recording_ends_with_its_window_or_runtime_and_goes_with_its_connection() {
    #[derive(Debug, Clone, Copy)]
    enum Ending {
        WindowCloses,
        RuntimeGoes,
    }
    for ending in [Ending::WindowCloses, Ending::RuntimeGoes] {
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
        let now = Instant::now();

        let mut gone = greeted_as(&service, now, &waker, Some("observer")).0;
        gone.receive(
            &line(&json!({ "id": 9, "method": "window.list", "params": {} })),
            now,
        );
        gone.poll(now, &waker);
        let listed = transmitted(&mut gone);
        let windows =
            serde_json::from_value::<Vec<WindowId>>(listed[0]["result"]["windows"].clone())
                .expect("the windows' ids");
        let (first, opened) = match windows.as_slice() {
            [first, opened] => (*first, *opened),
            _ => panic!("both windows are served: {listed:?}"),
        };
        // The rows and the header name a window as the platform does, the primary one first.
        let names_its = |started: &[Value], place: usize| {
            let result = &started[0]["result"];
            assert_eq!(
                result["recorded_as"], result["header"]["windows"][place]["window"],
                "{started:?}"
            );
        };
        names_its(&record(&mut gone, &mut host, Some(first), now, &waker), 0);
        assert!(host.input_taps().is_recording(), "{ending:?}");
        drop(gone);
        let _ = host.pump(Duration::ZERO);
        assert!(
            !host.input_taps().is_recording(),
            "{ending:?}: the connection's going removed its tap"
        );

        let mut recorder = greeted_as(&service, now, &waker, Some("observer")).0;
        let mut lines = record(&mut recorder, &mut host, Some(opened), now, &waker);
        names_its(&lines, 1);
        host.dispatch(key(Code::KeyA));
        match ending {
            Ending::WindowCloses => assert!(
                host.request_close(second, CloseReason::User),
                "the window closes"
            ),
            Ending::RuntimeGoes => {
                // The registry outlives the runtime in a clone the application holds: the
                // runtime ends its recordings itself as it goes.
                let registry = host.input_taps().clone();
                drop(host);
                drop(registry);
            }
        }
        recorder.receive(&stop_of(&lines, 2), now);
        lines.extend(until_answered(&mut recorder, 2, now, &waker));
        let (answer, lines) = lines.split_last().expect("recording.stop answers");
        let rows = rows_of(lines);
        assert_eq!(keys(&rows), 1, "{ending:?}: {lines:?}");
        assert_eq!(
            rows.last(),
            Some(&&json!({ "end": { "lost_rows": 0 } })),
            "{ending:?}: {lines:?}"
        );
        assert!(
            matches!(
                answer["error"]["code"].as_str(),
                Some("gone" | "shutting_down")
            ),
            "{ending:?}: the stop finds the lease the close ended: {answer}"
        );
    }
}

/// A reader that falls behind loses only its own rows: the ones its queue had no room for are
/// counted, a `gap` row says how many before the next row that fits, and the `end` row counts
/// them all.
#[test]
fn a_recording_counts_the_rows_its_reader_fell_behind_on() {
    const KEYS: usize = 1100;
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut recorder = greeted_as(&service, now, &waker, Some("observer")).0;
    let mut lines = record(&mut recorder, &mut host, None, now, &waker);

    // Nothing is read while the keys go in.
    for _ in 0..KEYS {
        host.dispatch(key(Code::KeyA));
    }
    recorder.receive(&stop_of(&lines, 2), now);
    recorder.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    lines.extend(until_answered(&mut recorder, 2, now, &waker));
    let (answer, lines) = lines.split_last().expect("recording.stop answers");
    let rows = rows_of(lines);
    let lost = answer["result"]["lost_rows"]
        .as_u64()
        .expect("the answer counts what was lost");
    assert!(lost > 0, "the queue had no room for every key: {answer}");
    let gaps: Vec<&Value> = rows.iter().filter_map(|row| row.get("gap")).collect();
    assert_eq!(gaps, [&json!({ "rows": lost })], "one gap row names them");
    assert_eq!(rows.last(), Some(&&json!({ "end": { "lost_rows": lost } })));
    assert_eq!(
        answer["result"]["rows"].as_u64(),
        u64::try_from(counted(&rows)).ok(),
        "{answer}"
    );
    assert!(
        u64::try_from(keys(&rows)).expect("a count fits") + lost >= KEYS as u64,
        "every key is a row kept or counted lost: {answer}"
    );
}

/// A conversation's recordings are holds of its lease on the window: it holds four, and a fifth
/// is refused `busy`; another conversation's lease holds none of them, so its stop of one is
/// refused and the recording runs on (ADR-0421 §1).
#[test]
fn a_connection_holds_its_recordings_up_to_its_limit_and_stops_only_its_own() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut recorder = greeted_as(&service, now, &waker, Some("observer")).0;
    let mut other = greeted_as(&service, now, &waker, Some("observer")).0;
    let mut window = Value::Null;
    for number in 1..=4 {
        let started = record(&mut recorder, &mut host, None, now, &waker);
        assert_eq!(started[0]["result"]["recording"], number, "{started:?}");
        window = started[0]["result"]["window"].clone();
    }
    recorder.receive(
        &line(&json!({ "id": 3, "method": "recording.start", "params": { "layers": ["input"] } })),
        now,
    );
    let refused = exchange(&mut recorder, &mut host, now, &waker);
    assert_eq!(
        refused.last().map(|line| &line["error"]["code"]),
        Some(&json!("busy")),
        "{refused:?}"
    );

    other.receive(
        &line(&json!({ "id": 1, "method": "recording.stop", "params": {
            "window": window, "recording": 1
        } })),
        now,
    );
    let foreign = exchange(&mut other, &mut host, now, &waker);
    let foreign = foreign.last().expect("the stop is answered");
    assert_eq!(
        (
            &foreign["error"]["code"],
            &foreign["error"]["kind"],
            &foreign["error"]["handle"]
        ),
        (&json!("unknown_handle"), &json!("recording"), &json!("1")),
        "{foreign:?}"
    );
    assert!(
        host.input_taps().is_recording(),
        "another connection's stop left the recording running"
    );
}

/// A service whose app journals its backend, so its hello lists the `native` layer.
fn native_service() -> Service {
    Service::new(ServiceConfig {
        records_native: true,
        config: None,
        serves_window_screenshot: false,
        read_heap: None,
        token: TOKEN.to_owned(),
        epoch: "0000001".parse::<Epoch>().expect("an epoch"),
        app: AppDescription::new("counter", "headless"),
        limits: Limits::default(),
        on_driver_gone: None,
    })
}

/// A native line from its JSON.
fn native(line: Value) -> NativeLine {
    serde_json::from_value::<NativeLine>(line).expect("a native line")
}

/// A native header whose `provenance` says which form it is.
fn native_header(form: &str) -> NativeLine {
    native(json!({ "header": {
        "flui_native_recording": 1, "backend": "win32", "provenance": form,
    } }))
}

/// The wire form of `header` as a recording that joined its stream late gets it: marked so.
fn joined_late(header: NativeLine) -> Value {
    let mut value = serde_json::to_value(header).expect("a native line serializes");
    value["header"]["joined_late"] = json!(true);
    value
}

/// A native row; `notice` tells one apart from another.
fn native_row(notice: &str) -> NativeLine {
    native(json!({ "row": { "row": "notice", "notice": notice } }))
}

/// Send `kept` and `redacted` as the next line of `stream`, as a backend's journal does: an
/// ordinary line only in the forms the recordings want.
fn journal(
    lines: &NativeLines,
    stream: u32,
    setup: bool,
    kept: &NativeLine,
    redacted: &NativeLine,
) {
    let wants = lines.wants();
    lines.line(
        stream,
        setup,
        (setup || wants.kept).then_some(kept),
        (setup || wants.redacted).then_some(redacted),
    );
}

/// Start a recording of the input and native layers on `session`, as request `id`.
fn start_native_recording(
    session: &mut Session,
    host: &mut HeadlessHost,
    id: u64,
    keep_text: bool,
    now: Instant,
    waker: &Waker,
) -> Vec<Value> {
    let params = json!({ "layers": ["input", "native"], "keep_text": keep_text });
    session.receive(
        &line(&json!({ "id": id, "method": "recording.start", "params": params })),
        now,
    );
    exchange(session, host, now, waker)
}

/// The `(stream, line)` of each `recording.native_line` event among `lines`, in order.
fn native_of(lines: &[Value]) -> Vec<(u64, &Value)> {
    lines
        .iter()
        .filter(|line| line["event"] == "recording.native_line")
        .map(|line| {
            (
                line["params"]["stream"].as_u64().expect("a stream number"),
                &line["params"]["line"],
            )
        })
        .collect()
}

/// A recording of the `native` layer is sent each stream's lines as `recording.native_line` events in
/// the form its privacy asks for. One that starts after a stream opened begins it with the
/// stream's header and setup lines kept for it; a row the backend could not journal is a `gap`
/// line of its stream before the next one, counted by `recording.stop`; nobody's form is made once
/// no recording wants it.
#[test]
fn a_native_recording_begins_each_stream_with_its_setup_and_streams_its_lines() {
    let service = native_service();
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let journaled = host.attach_native_journal();
    assert_eq!(
        journaled.wants(),
        NativeForms::default(),
        "no recording wants a row"
    );
    journal(
        &journaled,
        0,
        true,
        &native_header("kept"),
        &native_header("redacted"),
    );
    journal(
        &journaled,
        0,
        true,
        &native_row("session_locked"),
        &native_row("session_unlocked"),
    );
    journal(
        &journaled,
        0,
        false,
        &native_row("sleep"),
        &native_row("wake"),
    );
    // A stream keeps its last 64 setup lines: one more lets the first go.
    journal(
        &journaled,
        1,
        true,
        &native_header("kept"),
        &native_header("redacted"),
    );
    for _ in 0..=64 {
        journal(
            &journaled,
            1,
            true,
            &native_row("session_locked"),
            &native_row("session_unlocked"),
        );
    }

    let (mut redacting, welcome) = greeted_as(&service, now, &waker, Some("observer"));
    assert_eq!(
        welcome["hello"]["capabilities"]["record"],
        json!(["input", "native"]),
        "{welcome}"
    );
    let mut keeping = greeted_as(&service, now, &waker, Some("observer")).0;
    let mut started = start_native_recording(&mut redacting, &mut host, 1, false, now, &waker);
    // The rest of the prefix goes out as the transport writes what was there.
    redacting.poll(now, &waker);
    started.extend(transmitted(&mut redacting));
    assert_eq!(
        answer_of(&started, 1)["result"]["recording"],
        1,
        "{started:?}"
    );
    assert_eq!(
        native_of(&started)
            .into_iter()
            .filter(|(stream, _)| *stream == 0)
            .collect::<Vec<_>>(),
        [
            (0, &joined_late(native_header("redacted"))),
            (
                0,
                &json!({ "row": { "row": "notice", "notice": "session_unlocked" } })
            ),
        ],
        "a stream begins with its header, marked joined late, and setup, in the recording's form: {started:?}"
    );
    let second: Vec<&Value> = native_of(&started)
        .into_iter()
        .filter(|(stream, _)| *stream == 1)
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        (second.len(), second.get(1)),
        (2 + 64, Some(&&json!({ "gap": { "rows": 1 } }))),
        "a stream whose setup outgrew what it keeps begins with a gap after its header: {second:?}"
    );
    let mut kept = start_native_recording(&mut keeping, &mut host, 1, true, now, &waker);
    // The rest of the prefix, and the answer behind it, go out as the transport writes.
    while !kept.iter().any(|line| line["id"] == 1) {
        keeping.poll(now, &waker);
        let more = transmitted(&mut keeping);
        assert!(!more.is_empty(), "the start is answered: {kept:?}");
        kept.extend(more);
    }
    assert_eq!(
        native_of(&kept)
            .iter()
            .filter(|(stream, _)| *stream == 0)
            .map(|(_, line)| line.to_string())
            .collect::<Vec<_>>(),
        [
            joined_late(native_header("kept")).to_string(),
            json!({ "row": { "row": "notice", "notice": "session_locked" } }).to_string(),
        ],
        "{kept:?}"
    );
    let wants = journaled.wants();
    assert!(
        wants.kept && wants.redacted,
        "both forms are wanted: {wants:?}"
    );
    journal(
        &journaled,
        0,
        false,
        &native_row("sleep"),
        &native_row("wake"),
    );
    journaled.lost(0);
    journal(
        &journaled,
        0,
        false,
        &native_row("sleep"),
        &native_row("wake"),
    );
    redacting.poll(now, &waker);
    let lines = transmitted(&mut redacting);
    assert_eq!(
        native_of(&lines),
        [
            (0, &json!({ "row": { "row": "notice", "notice": "wake" } })),
            (0, &json!({ "gap": { "rows": 1 } })),
            (0, &json!({ "row": { "row": "notice", "notice": "wake" } })),
        ],
        "{lines:?}"
    );

    redacting.receive(&stop_of(&started, 2), now);
    let stopped = exchange(&mut redacting, &mut host, now, &waker);
    assert_eq!(
        stopped.last().map(|line| {
            let result = &line["result"];
            (
                &result["lost_rows"],
                &result["native_lost_rows"],
                &result["complete"],
            )
        }),
        // The setup line stream 1 let go before the recording began, and the row lost.
        Some((&json!(0), &json!(2), &json!(true))),
        "{stopped:?}"
    );
    keeping.receive(&stop_of(&kept, 2), now);
    let _ = exchange(&mut keeping, &mut host, now, &waker);
    assert_eq!(
        journaled.wants(),
        NativeForms::default(),
        "a stopped recording wants nothing"
    );
}

/// The native layer has a share of a recording's queue and the input the rest: a backend that
/// journals more than its reader takes loses native rows, counted per stream, never input.
#[test]
fn a_native_stream_that_floods_a_recording_loses_its_own_rows_not_the_input() {
    const FLOOD: usize = 1500;
    const KEYS: usize = 200;
    let service = native_service();
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let journaled = host.attach_native_journal();
    let mut recorder = greeted_as(&service, now, &waker, Some("observer")).0;
    let mut lines = start_native_recording(&mut recorder, &mut host, 1, false, now, &waker);

    // Nothing is read while the backend and the keys go in.
    for stream in [0, 1] {
        journal(
            &journaled,
            stream,
            true,
            &native_header("kept"),
            &native_header("redacted"),
        );
    }
    for _ in 0..FLOOD {
        journal(
            &journaled,
            1,
            false,
            &native_row("sleep"),
            &native_row("wake"),
        );
    }
    for _ in 0..KEYS {
        host.dispatch(key(Code::KeyA));
    }
    recorder.receive(&stop_of(&lines, 2), now);
    recorder.poll(now, &waker);
    let _ = host.pump(Duration::ZERO);
    lines.extend(until_answered(&mut recorder, 2, now, &waker));
    let (answer, lines) = lines.split_last().expect("recording.stop answers");
    assert_eq!(keys(&rows_of(lines)), KEYS, "every key is kept: {answer}");
    assert_eq!(answer["result"]["lost_rows"], 0, "{answer}");
    let native = native_of(lines);
    let lost = answer["result"]["native_lost_rows"]
        .as_u64()
        .expect("the answer counts the native rows lost");
    let rows = native
        .iter()
        .filter(|(stream, line)| *stream == 1 && line.get("row").is_some())
        .count();
    assert!(
        lost > 0,
        "the native share had no room for the flood: {answer}"
    );
    assert_eq!(
        rows as u64 + lost,
        FLOOD as u64,
        "each native row is sent or counted lost: {answer}"
    );
    assert_eq!(
        native
            .iter()
            .filter(|(_, line)| line.get("gap").is_some())
            .map(|(stream, line)| (*stream, line["gap"]["rows"].as_u64()))
            .collect::<Vec<_>>(),
        [(1, Some(lost))],
        "only the flooding stream has a gap, before the end: {lines:?}"
    );
}

/// A recording of `native` records the input too, and is refused `not_supported` by an app
/// whose backend journals nothing, which its hello does not list.
#[test]
fn a_native_recording_is_refused_without_the_input_or_a_journal() {
    struct Case {
        name: &'static str,
        records_native: bool,
        attached: bool,
        layers: Value,
        code: &'static str,
    }
    let cases = [
        Case {
            name: "native alone",
            records_native: true,
            attached: true,
            layers: json!(["native"]),
            code: "invalid_argument",
        },
        Case {
            name: "no journal attached",
            records_native: true,
            attached: false,
            layers: json!(["input", "native"]),
            code: "not_supported",
        },
        Case {
            name: "an app that journals nothing",
            records_native: false,
            attached: false,
            layers: json!(["input", "native"]),
            code: "not_supported",
        },
    ];
    for case in cases {
        let service = if case.records_native {
            native_service()
        } else {
            service(Limits::default(), None)
        };
        let (mut host, _agent, _presses) = shown(&service);
        let _journal = case.attached.then(|| host.attach_native_journal());
        let waker = CountingWaker::new().shared().waker();
        let now = Instant::now();
        let mut recorder = greeted_as(&service, now, &waker, Some("observer")).0;
        recorder.receive(
            &line(&json!({
                "id": 1, "method": "recording.start", "params": { "layers": case.layers },
            })),
            now,
        );
        let answered = exchange(&mut recorder, &mut host, now, &waker);
        assert_eq!(
            answered.last().map(|line| &line["error"]["code"]),
            Some(&json!(case.code)),
            "{}: {answered:?}",
            case.name
        );
        assert!(!host.input_taps().is_recording(), "{}", case.name);
    }
}

/// What a client could write, a chunk at a time: a request line with any method, id and params, a
/// line that withdraws one, a line that is not JSON, a line with no newline yet, or bytes from
/// nowhere.
#[cfg(not(target_arch = "wasm32"))]
fn client_chunk() -> impl proptest::strategy::Strategy<Value = Vec<u8>> {
    use proptest::prelude::*;
    let id = prop_oneof![
        (0_u64..4).prop_map(|id| json!(id)),
        any::<u64>().prop_map(|id| json!(id)),
        "[a-z0-9]{0,8}".prop_map(|id| json!(id)),
        Just(json!(null)),
        Just(json!([1, 2])),
        any::<f64>().prop_map(|id| json!(id)),
    ];
    let method = prop_oneof![
        Just("element.perform_action".to_owned()),
        Just("semantics.tree".to_owned()),
        Just("input.send".to_owned()),
        Just("recording.start".to_owned()),
        "[a-z.]{0,16}",
    ];
    let params = prop_oneof![
        Just(json!(null)),
        Just(json!({})),
        Just(json!({ "target": { "locator": { "named": "Go" } }, "action": "invoke" })),
        any::<i64>().prop_map(|n| json!({ "window": n, "depth": n })),
        "[ -~]{0,32}".prop_map(|text| json!({ "text": text })),
    ];
    let go = || json!({ "locator": { "name": { "match": "exact", "text": "Go" } } });
    let whole = proptest::sample::select(vec![
        ("window.list", json!({})),
        ("window.snapshot", json!({ "window": "$window" })),
        ("inspect.widget_tree", json!({ "window": "$window" })),
        ("input.journal", json!({ "window": "$window" })),
        (
            "element.perform_action",
            json!({ "target": go(), "action": "invoke" }),
        ),
        ("recording.start", json!({ "layers": ["input"] })),
        ("recording.stop", json!({ "recording": 1 })),
    ]);
    prop_oneof![
        id.clone().prop_map(|id| line(&json!({ "cancel": id }))),
        (id.clone(), whole).prop_map(|(id, (method, params))| {
            line(&json!({ "id": id, "method": method, "params": params }))
        }),
        (id, method, params).prop_map(|(id, method, params)| {
            line(&json!({ "id": id, "method": method, "params": params }))
        }),
        proptest::collection::vec(any::<u8>(), 0..64).prop_map(|mut bytes| {
            bytes.push(b'\n');
            bytes
        }),
        proptest::collection::vec(any::<u8>(), 0..64),
    ]
}

/// Whatever a client writes, before its hello or after it, the session never
/// panics, writes only whole JSON lines, answers each line at most once, and
/// holds a bounded queue: bytes before a valid hello close it with nothing
/// written.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn any_client_bytes_are_answered_or_refused_in_whole_lines() {
    use proptest::prelude::*;
    let goals = Goals::new();
    let answered = goals.must("a request was answered with a result");
    let refused = goals.must("a line was answered with an error");
    let silent = goals.must("a client that gave no hello heard nothing");
    // Each case mounts a host: a quarter of the cases the run asks for.
    let config = ProptestConfig::with_cases((ProptestConfig::default().cases / 4).max(1));
    proptest!(config, |(
        greet in any::<bool>(),
        chunks in proptest::collection::vec(client_chunk(), 0..24),
    )| {
        let wrote = !chunks.is_empty();
        let exchanged = client_bytes_are_answered_or_refused_in_whole_lines(greet, |window| {
            let window = window.unwrap_or_default().as_bytes();
            chunks.iter().map(|chunk| naming(chunk, window)).collect()
        });
        answered.reach_if(exchanged.answered > 0);
        refused.reach_if(exchanged.refused > 0);
        silent.reach_if(!greet && wrote);
    });
}

/// A request whose unknown field holds a byte that is no UTF-8 is still a request: the
/// protocol's reader skips a field it does not know without reading it, so the answer names
/// the request instead of refusing the line. The fuzzer's first run ended on this input, where
/// the property took the line for no request at all.
#[test]
fn a_request_with_bytes_that_are_no_utf8_in_a_field_nobody_reads_is_answered_by_its_id() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::from(CountingWaker::new().shared());
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let mut request = br#"{"id":3,"method":"no.such","unread":""#.to_vec();
    request.extend_from_slice(&[0xA7, b'"', b'}', b'\n']);
    assert!(std::str::from_utf8(&request).is_err());

    session.receive(&request, now);
    let answered = exchange(&mut session, &mut host, now, &waker);

    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["id"], 3, "{answered:?}");
    assert_eq!(
        answered[0]["error"]["message"], "no such method",
        "{answered:?}"
    );
    client_bytes_are_answered_or_refused_in_whole_lines(true, |_| vec![request]);
}

/// A line that is no request is refused as the answer to the id it names when it is a JSON
/// object that names one, even when a field nobody reads holds a byte that is no UTF-8, and as
/// an answer to no request otherwise: an array of a request's fields names no id, though it
/// holds one.
#[test]
fn a_line_that_is_no_request_is_refused_by_the_id_its_object_names() {
    const BROKEN: &str = "a request is a JSON object with an id, a method, its params, and the \
                          epoch of the hello its handles came with where it names one";
    const NAMELESS: &str = "a request is a JSON object that carries an id: a number or a string";
    let no_utf8 = {
        let mut line = br#"{"id":6,"meparams":{"n"#.to_vec();
        line.extend_from_slice(&[0xFE, b'"', b':', b'2', b'}', b'}', b'\n']);
        line
    };
    assert!(std::str::from_utf8(&no_utf8).is_err());
    let cases: [(&str, Vec<u8>, Option<u64>, &str); 4] = [
        (
            "an id, no method, no UTF-8 in a field",
            no_utf8,
            Some(6),
            BROKEN,
        ),
        (
            "an id and no method",
            b"{\"id\":7}\n".to_vec(),
            Some(7),
            BROKEN,
        ),
        (
            "a request's fields as an array",
            b"[8,\"window.list\",{}]\n".to_vec(),
            None,
            NAMELESS,
        ),
        ("an id as an array", b"[9]\n".to_vec(), None, NAMELESS),
    ];
    for (case, line, id, message) in cases {
        let service = service(Limits::default(), None);
        let (mut host, _agent, _presses) = shown(&service);
        let waker = Waker::from(CountingWaker::new().shared());
        let now = Instant::now();
        let mut session = greeted(&service, now, &waker);

        session.receive(&line, now);
        let refused = exchange(&mut session, &mut host, now, &waker);

        assert_eq!(refused.len(), 1, "{case}: {refused:?}");
        match id {
            Some(id) => assert_eq!(refused[0]["id"], id, "{case}: {refused:?}"),
            None => assert!(refused[0].get("id").is_none(), "{case}: {refused:?}"),
        }
        assert_eq!(
            refused[0]["error"]["message"], message,
            "{case}: {refused:?}"
        );
        client_bytes_are_answered_or_refused_in_whole_lines(true, |_| vec![line]);
    }
}

/// What the process did with a build, as the agent reports it.
fn reassembled(revision: u64) -> ReloadEvent {
    ReloadEvent::new(
        CodeVersion::try_new(1, revision).expect("a test version counts from 1"),
        ProcessOutcome::reassembled(ViewsBehind::new()),
    )
}

/// Subscribes `session` to `events` and takes the answer.
fn subscribed(session: &mut Session, events: Value, now: Instant, waker: &Waker) {
    session.receive(
        &line(&json!({ "id": 1, "method": "events.subscribe", "params": { "events": events } })),
        now,
    );
    session.poll(now, waker);
    let answered = transmitted(session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["result"]["subscription"], 1, "{answered:?}");
}

/// A subscription that names no event is refused, whether or not a window is open to ask: one
/// that stood would stream nothing.
#[test]
fn a_subscription_that_names_no_event_is_refused() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    session.receive(
        &line(&json!({ "id": 1, "method": "events.subscribe", "params": { "events": [] } })),
        now,
    );
    session.poll(now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(
        answered[0]["error"]["code"], "invalid_argument",
        "{answered:?}"
    );
}

/// A method under a name the protocol dropped (ADR-0403 §1) is no method: the app serves no
/// alias, so a client of the old wire reads "no such method" for each of the twenty.
#[test]
fn a_method_under_a_dropped_name_is_refused_as_no_such_method() {
    const DROPPED: [&str; 20] = [
        "audit.a11y",
        "build.report",
        "capture.presented",
        "capture.rendered",
        "element.scroll_until",
        "input.perform",
        "input.release",
        "inspect.layers",
        "inspect.render",
        "inspect.widgets",
        "motion.set",
        "record.start",
        "record.stop",
        "run.reload",
        "semantics.act",
        "semantics.announcements",
        "semantics.locate",
        "semantics.read",
        "session.launch",
        "windows.list",
    ];
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    for (id, name) in (1_u64..).zip(DROPPED) {
        session.receive(
            &line(&json!({ "id": id, "method": name, "params": {} })),
            now,
        );
        session.poll(now, &waker);
        let answered = transmitted(&mut session);
        assert_eq!(answered.len(), 1, "{name}: {answered:?}");
        assert_eq!(answered[0]["id"], id, "{name}: {answered:?}");
        assert_eq!(
            answered[0]["error"]["code"], "invalid_argument",
            "{name}: {answered:?}"
        );
        assert_eq!(
            answered[0]["error"]["message"], "no such method",
            "{name}: {answered:?}"
        );
    }
}

/// An `events.subscribe` filter that spells the event `kind`, as before ADR-0403 §5, is refused
/// `invalid_argument` and starts no subscription.
#[test]
fn a_subscription_filter_that_names_its_event_kind_is_refused() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    session.receive(
        &line(&json!({
            "id": 1,
            "method": "events.subscribe",
            "params": { "events": [{ "kind": "window.frame" }] },
        })),
        now,
    );
    session.poll(now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(
        answered[0]["error"]["code"], "invalid_argument",
        "{answered:?}"
    );
    assert!(answered[0].get("result").is_none(), "{answered:?}");
}

/// An `app.reloaded` event is the application's: it wakes every conversation, reaches each
/// subscription that selects `app.reloaded` naming no window, and only with the events pushed
/// after the subscription was made. A subscription to another kind, or to `app.reloaded` naming a
/// window, gets none.
#[test]
fn a_reload_reaches_each_subscription_that_selects_it_after_it_subscribed() {
    let service = service(Limits::default(), None);
    let wakes = CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&wakes));
    let now = Instant::now();
    service.code_reloaded(reassembled(1));
    let (mut observer, _) = greeted_as(&service, now, &waker, Some("observer"));
    subscribed(
        &mut observer,
        json!([{ "event": "app.reloaded" }]),
        now,
        &waker,
    );
    let elsewhere_waker = CountingWaker::new().shared().waker();
    let mut elsewhere = greeted(&service, now, &elsewhere_waker);
    // The app's events are a conversation's cursor and a window's are its lease's: a
    // subscription that mixes them is refused, and holds nothing (ADR-0421 §1).
    elsewhere.receive(
        &line(
            &json!({ "id": 1, "method": "events.subscribe", "params": { "events": [
            { "event": "window.frame" },
            { "event": "app.reloaded", "window": "w1" },
        ] } }),
        ),
        now,
    );
    elsewhere.poll(now, &elsewhere_waker);
    let refused = transmitted(&mut elsewhere);
    assert_eq!(
        refused[0]["error"]["code"], "invalid_argument",
        "{refused:?}"
    );
    // The app's event naming a window, alone, is refused too: it is no window's event.
    elsewhere.receive(
        &line(
            &json!({ "id": 2, "method": "events.subscribe", "params": { "events": [
            { "event": "app.reloaded", "window": "w1" },
        ] } }),
        ),
        now,
    );
    elsewhere.poll(now, &elsewhere_waker);
    let refused = transmitted(&mut elsewhere);
    assert_eq!(
        (&refused[0]["id"], &refused[0]["error"]["code"]),
        (&json!(2), &json!("invalid_argument")),
        "{refused:?}"
    );
    observer.poll(now, &waker);
    assert_eq!(
        transmitted(&mut observer),
        Vec::<Value>::new(),
        "an event pushed before the subscription is not its"
    );

    let woken = wakes.count();
    service.code_reloaded(reassembled(2));
    assert!(wakes.count() > woken, "the event woke the transport");
    observer.poll(now, &waker);
    assert_eq!(
        transmitted(&mut observer),
        [json!({
            "event": "app.reloaded",
            "params": {
                "version": { "layout": 1, "revision": 2 },
                "outcome": { "kind": "reassembled" }
            }
        })]
    );
    observer.poll(now, &waker);
    assert_eq!(transmitted(&mut observer), Vec::<Value>::new(), "sent once");
    elsewhere.poll(now, &elsewhere_waker);
    assert_eq!(
        transmitted(&mut elsewhere),
        Vec::<Value>::new(),
        "a refused subscription selects nothing"
    );
}

/// `events.unsubscribe` naming no window ends one of the connection's subscriptions to the app's
/// events; a number the connection was never given, or one it ended already, is
/// `unknown_handle` naming the subscription, and an ended subscription reads no later event.
///
/// Fails if the app's path refuses an unknown number with another code or without its handle,
/// or leaves the subscription it was asked to end reading the log.
#[test]
fn an_app_subscription_ends_by_its_number_and_an_unknown_number_is_unknown_handle() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    subscribed(
        &mut session,
        json!([{ "event": "app.reloaded" }]),
        now,
        &waker,
    );
    let mut unsubscribe = |id: u64, number: u64| {
        session.receive(
            &line(
                &json!({ "id": id, "method": "events.unsubscribe", "params": {
                "subscription": number
            } }),
            ),
            now,
        );
        session.poll(now, &waker);
        let answered = transmitted(&mut session);
        assert_eq!(answered.len(), 1, "{answered:?}");
        answered[0].clone()
    };
    let unknown = |answered: &Value, number: &str| {
        assert_eq!(
            (
                &answered["error"]["code"],
                &answered["error"]["kind"],
                &answered["error"]["handle"]
            ),
            (
                &json!("unknown_handle"),
                &json!("subscription"),
                &json!(number)
            ),
            "{answered:?}"
        );
    };
    unknown(&unsubscribe(2, 2), "2");
    let ended = unsubscribe(3, 1);
    assert!(ended.get("error").is_none(), "{ended:?}");
    unknown(&unsubscribe(4, 1), "1");

    service.code_reloaded(reassembled(1));
    session.poll(now, &waker);
    assert_eq!(
        transmitted(&mut session),
        Vec::<Value>::new(),
        "an ended subscription reads no later event"
    );
}

/// A window's number names one hold for the window's life: a recording and a subscription never
/// share one, and a stopped recording's is not given again. Fails if each kind counts its own,
/// or a stop frees the number.
#[test]
fn a_windows_number_names_one_hold_for_the_windows_life() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    let mut ask = |request: Value| {
        session.receive(&line(&request), now);
        let mut lines = Vec::new();
        for _ in 0..4 {
            session.poll(now, &waker);
            let _ = host.pump(Duration::from_millis(16));
            session.poll(now, &waker);
            lines.extend(transmitted(&mut session));
            if lines.iter().any(|line| line["id"] == 9) {
                break;
            }
        }
        let answer = answer_of(&lines, 9).clone();
        assert!(answer.get("error").is_none(), "{request}: {answer}");
        answer
    };
    let mut given = Vec::new();
    for _ in 0..2 {
        let recording = ask(json!({ "id": 9, "method": "recording.start", "params": {
            "window": window, "layers": ["input"]
        } }))["result"]["recording"]
            .clone();
        let subscription = ask(json!({ "id": 9, "method": "events.subscribe", "params": {
            "events": [{ "event": "window.frame", "window": window }]
        } }))["result"]["subscription"]
            .clone();
        for number in [&recording, &subscription] {
            assert!(number.is_u64(), "a number: {number}");
            assert!(
                !given.contains(number),
                "{number} names two holds: {given:?}"
            );
            given.push(number.clone());
        }
        ask(json!({ "id": 9, "method": "recording.stop", "params": {
            "window": window, "recording": recording
        } }));
    }
}

/// A request that names another run of the app is refused before its method is looked up or its
/// parameters read, and presses nothing: its handles are the other run's, whose numbers start
/// over here. The same request that names this run, or none, is taken. Fails with the check
/// taken out of `admit`: the press lands in the app that replaced the one it was meant for.
#[test]
fn a_request_meant_for_another_run_is_refused_before_its_method_is_looked_up() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut session, hello) = greeted_as(&service, now, &waker, None);
    assert_eq!(hello["hello"]["epoch"], "0000001", "{hello}");

    let press = serde_json::from_slice::<Value>(&press_go(7)).expect("a request");
    let meant_for = |epoch: &str, mut request: Value| {
        request["epoch"] = json!(epoch);
        request
    };
    let stray = [
        meant_for("0000002", press.clone()),
        meant_for("0000002", json!({ "id": 7, "method": "no.such.method" })),
        meant_for(
            "0000002",
            json!({ "id": 7, "method": "events.unsubscribe", "params": { "unread": [] } }),
        ),
    ];
    for request in stray {
        session.receive(&line(&request), now);
        session.poll(now, &waker);
        let _ = host.pump(Duration::from_millis(16));
        session.poll(now, &waker);
        let lines = transmitted(&mut session);
        let error = &answer_of(&lines, 7)["error"];
        assert_eq!(error["code"], "stale", "{request}: {lines:?}");
        assert_eq!(error["retry"], "never", "{lines:?}");
        assert_eq!(error["kind"], "process", "{lines:?}");
        assert_eq!(error["handle"], "0000002", "{lines:?}");
    }
    assert_eq!(presses.load(Ordering::SeqCst), 0, "a stray press landed");

    for (pressed, request) in [meant_for("0000001", press.clone()), press]
        .into_iter()
        .enumerate()
    {
        session.receive(&line(&request), now);
        for _ in 0..4 {
            session.poll(now, &waker);
            let _ = host.pump(Duration::from_millis(16));
        }
        session.poll(now, &waker);
        let lines = transmitted(&mut session);
        assert!(answer_of(&lines, 7).get("error").is_none(), "{lines:?}");
        assert_eq!(presses.load(Ordering::SeqCst) as usize, pressed + 1);
    }
}

/// The app's own subscriptions are numbered by the service, so a number names one of them for
/// the app's life: another connection's is refused, and a number is not given again once its
/// subscription ended. Fails if each conversation counts its own: both would hold number 1.
#[test]
fn an_app_subscriptions_number_names_one_subscription_for_the_services_life() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let mut first = greeted(&service, now, &waker);
    let (mut second, _) = greeted_as(&service, now, &waker, Some("observer"));
    let ask = |session: &mut Session, method: &str, params: Value| {
        session.receive(
            &line(&json!({ "id": 1, "method": method, "params": params })),
            now,
        );
        session.poll(now, &waker);
        answer_of(&transmitted(session), 1).clone()
    };
    let subscribe = |session: &mut Session| {
        let answer = ask(
            session,
            "events.subscribe",
            json!({ "events": [{ "event": "app.reloaded" }] }),
        );
        answer["result"]["subscription"]
            .as_u64()
            .unwrap_or_else(|| panic!("the subscription's number: {answer}"))
    };
    let (held, other) = (subscribe(&mut first), subscribe(&mut second));
    assert_ne!(held, other, "two subscriptions share a number");

    let refused = ask(
        &mut second,
        "events.unsubscribe",
        json!({ "subscription": held }),
    );
    assert_eq!(refused["error"]["code"], "unknown_handle", "{refused}");
    let ended = ask(
        &mut first,
        "events.unsubscribe",
        json!({ "subscription": held }),
    );
    assert!(ended.get("error").is_none(), "{ended}");
    let next = subscribe(&mut first);
    assert!(![held, other].contains(&next), "{next} was given before");
}

/// A subscriber that does not read while more `app.reloaded` events are pushed than the service holds
/// reads an `events.gap` counting the ones it lost, then the latest, in order, and none twice.
#[test]
fn a_reload_subscriber_that_falls_behind_reads_a_gap_then_the_latest() {
    let service = service(Limits::default(), None);
    let waker = CountingWaker::new().shared().waker();
    let now = Instant::now();
    let (mut observer, _) = greeted_as(&service, now, &waker, Some("observer"));
    subscribed(
        &mut observer,
        json!([{ "event": "app.reloaded" }]),
        now,
        &waker,
    );
    const PUSHED: u64 = 1000;
    for revision in 1..=PUSHED {
        service.code_reloaded(reassembled(revision));
    }
    let mut lines = Vec::new();
    loop {
        observer.poll(now, &waker);
        let sent = transmitted(&mut observer);
        if sent.is_empty() {
            break;
        }
        lines.extend(sent);
    }
    let (gap, events) = lines.split_first().expect("the subscriber reads something");
    assert_eq!(gap["event"], "events.gap", "{gap}");
    let missed = gap["params"]["missed"].as_u64().expect("a count");
    assert!(missed > 0, "the service holds a bounded number: {gap}");
    let revisions: Vec<u64> = events
        .iter()
        .map(|event| {
            assert_eq!(event["event"], "app.reloaded", "{event}");
            event["params"]["version"]["revision"]
                .as_u64()
                .expect("a revision")
        })
        .collect();
    let expected: Vec<u64> = (missed + 1..=PUSHED).collect();
    assert_eq!(
        revisions, expected,
        "the latest, in order, after the ones it missed"
    );
}

/// The app's trail is the conversation's to read: it answers with the owner taking no turn, as
/// while a handler hangs, and only what came after `since`.
#[test]
fn the_apps_trail_is_read_without_a_turn_of_the_owner() {
    let service = service(Limits::default(), None);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let trail = |session: &mut Session, id: u64, params: Value| {
        session.receive(
            &line(&json!({ "id": id, "method": "app.trail", "params": params })),
            now,
        );
        let answered = until_answered(session, id, now, &waker);
        answer_of(&answered, id)["result"].clone()
    };
    let mut session = greeted(&service, now, &waker);
    assert_eq!(
        trail(&mut session, 1, json!({})),
        json!({ "entries": [] }),
        "no window has opened yet"
    );

    let (mut host, _agent, _presses) = shown(&service);
    let window = listed_window(&mut session, &mut host, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    session.receive(&press_go(2), now);
    exchange(&mut session, &mut host, now, &waker);

    let read = trail(&mut session, 3, json!({}));
    let handler = &read["entries"][0];
    assert_eq!(handler["kind"], "handler", "{read}");
    assert_eq!(handler["window"], window, "{read}");
    assert_eq!(read["marks_unseen"], "no_layer", "{read}");
    let last = read["entries"].as_array().and_then(|all| all.last());
    let last = &last.expect("entries")["id"];
    let after = trail(&mut session, 4, json!({ "since": last }));
    assert_eq!(after["entries"], json!([]), "{after}");
    let of_it = trail(&mut session, 6, json!({ "window": window }));
    assert_eq!(of_it["entries"], read["entries"], "{of_it}");
    // What ran in no window may have led to a frame of any.
    let other = window.replacen('w', "w1", 1);
    let of_another = trail(&mut session, 7, json!({ "window": other }));
    let entries = of_another["entries"].as_array().expect("entries");
    assert!(
        entries.iter().all(|entry| entry["window"].is_null()),
        "{of_another}"
    );
    let one = trail(&mut session, 5, json!({ "max_entries": 0 }));
    assert_eq!(one["entries"], json!([]), "{one}");
    assert!(one["omitted"].as_u64() > Some(0), "{one}");
}

/// A frame's event says which input and which of the app's code led to it, and `app.trail` answers
/// that code alone by the span the event names, whatever ran since.
#[test]
fn a_frames_event_names_the_input_and_the_code_that_led_to_it() {
    let service = service(Limits::default(), None);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let (mut host, _agent, _presses) = shown(&service);
    let (mut watcher, _) = greeted_as(&service, now, &waker, Some("observer"));
    leased(&mut watcher, &mut host, now, &waker);
    let subscribe = json!({
        "id": 1,
        "method": "events.subscribe",
        "params": { "events": [{ "event": "window.frame" }] },
    });
    watcher.receive(&line(&subscribe), now);
    exchange(&mut watcher, &mut host, now, &waker);
    let mut driver = greeted(&service, now, &waker);
    leased(&mut driver, &mut host, now, &waker);
    // Each press goes through the pointer, and what its handler writes builds a frame.
    let mut pressed = |driver: &mut Session, watcher: &mut Session, id: u64| {
        let go = TapParams::new(Target::Locator(Locator::named("Go")));
        driver.receive(
            &line(&json!({ "id": id, "method": "element.tap", "params": go })),
            now,
        );
        let mut frames = Vec::new();
        for _ in 0..8 {
            driver.poll(now, &waker);
            let _ = host.pump(Duration::from_millis(16));
            watcher.poll(now, &waker);
            frames.extend(transmitted(watcher));
        }
        let mut told = frames.iter().map(|event| event["params"].clone());
        told.find(|frame| frame["inputs"].is_object() && frame["trail"].is_object())
            .unwrap_or_else(|| panic!("the press led to a frame: {frames:?}"))
    };
    let first = pressed(&mut driver, &mut watcher, 1);
    let second = pressed(&mut driver, &mut watcher, 2);
    // A move to the button, a press and a release; the pointer is there the second time.
    let ends = |frame: &Value| {
        (
            frame["inputs"]["from"].as_u64(),
            frame["inputs"]["to"].as_u64(),
        )
    };
    assert_eq!(ends(&first), (Some(1), Some(3)), "{first}");
    assert_eq!(ends(&second), (Some(4), Some(5)), "{second}");
    assert_eq!(
        second["trail"]["since"], first["trail"]["until"],
        "{second}"
    );

    let read = |session: &mut Session, id: u64, params: &Value| {
        session.receive(
            &line(&json!({ "id": id, "method": "app.trail", "params": params })),
            now,
        );
        let answered = until_answered(session, id, now, &waker);
        answer_of(&answered, id)["result"].clone()
    };
    let of_the_first = read(&mut watcher, 9, &first["trail"]);
    let handlers = |trail: &Value| {
        let entries = trail["entries"].as_array().expect("entries").iter();
        let handlers = entries.filter(|entry| entry["kind"] == "handler");
        handlers
            .map(|entry| entry["times"].as_u64().unwrap_or(1))
            .sum::<u64>()
    };
    assert_eq!(handlers(&of_the_first), 1, "{of_the_first}");
    assert!(of_the_first.get("omitted").is_none(), "{of_the_first}");
    let of_both = read(
        &mut watcher,
        10,
        &json!({ "since": first["trail"]["since"] }),
    );
    assert_eq!(handlers(&of_both), 2, "{of_both}");
}
