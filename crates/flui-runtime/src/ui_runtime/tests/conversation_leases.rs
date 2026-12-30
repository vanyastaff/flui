//! A conversation's leases (ADR-0421 §1, §2): one per window it called, let go once its window
//! closed, ended before the conversation frees its seat, and ended without unwinding however the
//! owner's wake fails.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Waker;

use flui_foundation::PresentationId;
use flui_foundation::panic::catch;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::testing::CountingWaker;
use flui_foundation::trail::Trail;
use flui_protocol::clock::{ClockParams, ClockRequest};
use flui_protocol::framing::MAX_LINE;
use flui_protocol::session::{AppDescription, ClientRole, Epoch};
use flui_protocol::tree::WindowId;
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::{Value, json};
use web_time::Instant;

use super::*;
use crate::agent::{Limits, Service, ServiceConfig, Session, Status};

const TOKEN: &str = "a-token-long-enough-for-the-launch-0123456789";

/// A conversation's clock: the tests hand it one instant and one waker.
struct Wire {
    service: Service,
    now: Instant,
    waker: Waker,
}

impl Wire {
    fn new() -> Self {
        Self {
            service: Service::new(ServiceConfig {
                token: TOKEN.to_owned(),
                epoch: "0000001".parse::<Epoch>().expect("an epoch"),
                app: AppDescription::new("leases", "headless"),
                limits: Limits::default(),
                on_driver_gone: None,
                records_native: false,
                config: None,
                serves_window_screenshot: false,
                read_heap: None,
            }),
            now: Instant::now(),
            waker: CountingWaker::new().shared().waker(),
        }
    }

    /// Serve `presentation`'s window to the service, as a transport's hook does.
    fn serve(&self, ui_runtime: &UiRuntime, presentation: PresentationId) -> WindowId {
        let window = ui_runtime
            .dev_agent_window(presentation, &Trail::new())
            .expect("the runtime hosts the presentation");
        let id = window.id();
        self.service.window_opened(window);
        id
    }

    /// A conversation past its hello in `role`, or the hello's refusal.
    fn greet(&self, role: ClientRole) -> Result<Session, Value> {
        let mut session = self
            .service
            .accept(self.now)
            .expect("the service takes one");
        let hello = json!({
            "hello": {
                "token": TOKEN,
                "protocol": PROTOCOL_VERSION.to_string(),
                "client": "test",
                "role": role,
            }
        });
        session.receive(&line(&hello), self.now);
        session.poll(self.now, &self.waker);
        let answered = transmitted(&mut session);
        match answered.first() {
            Some(welcome) if welcome.get("hello").is_some() => Ok(session),
            Some(refusal) => Err(refusal.clone()),
            None => panic!("the hello is answered"),
        }
    }

    /// Ask `method` of `session` and serve it through `ui_runtime`'s owner turns, as a client
    /// and the window's owner do: the answer's line.
    fn ask(
        &self,
        session: &mut Session,
        ui_runtime: &UiRuntime,
        id: u64,
        method: &str,
        params: Value,
    ) -> Value {
        session.receive(
            &line(&json!({ "id": id, "method": method, "params": params })),
            self.now,
        );
        let mut lines = Vec::new();
        // The first call to a window opens its lease, which one owner turn delivers before the
        // turn that serves the call.
        for _ in 0..4 {
            session.poll(self.now, &self.waker);
            let _report = ui_runtime.drain_commands();
            session.poll(self.now, &self.waker);
            lines.extend(transmitted(session));
            if let Some(answer) = lines.iter().find(|line| line["id"] == id) {
                return answer.clone();
            }
        }
        panic!("request {id} ({method}) is not answered: {lines:?}");
    }
}

fn line(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).expect("a JSON value serializes");
    bytes.push(b'\n');
    bytes
}

fn transmitted(session: &mut Session) -> Vec<Value> {
    std::iter::from_fn(|| session.transmit())
        .map(|frame| {
            serde_json::from_slice::<Value>(&frame.into_runs().concat())
                .expect("each frame is a line")
        })
        .collect()
}

fn clock(window: WindowId, rate: Option<f64>) -> Value {
    let request = match rate {
        Some(rate) => ClockRequest::new().rate(rate),
        None => ClockRequest::new(),
    };
    serde_json::to_value(ClockParams::new(window, request)).expect("the parameters serialize")
}

/// The rate `ui_runtime`'s `presentation` runs its clock at, other than its own.
fn leased_rate(ui_runtime: &UiRuntime, presentation: PresentationId) -> Option<f64> {
    ui_runtime
        .presentations
        .get(presentation)
        .expect("the presentation is open")
        .leased_motion_rate()
        .map(flui_animation::PlaybackRate::get)
}

/// A way a conversation closes, at an instant.
type Closing = fn(&mut Session, Instant);

/// A runtime whose wake panics with `wake probe` while `failing` is set, showing a box.
fn shown_with_wake(failing: &Arc<AtomicBool>) -> UiRuntime {
    let failing = Arc::clone(failing);
    let ui_runtime = new_runtime_with_capacity(
        crate::ui_runtime::DEFAULT_COMMAND_CAPACITY,
        Arc::new(move || assert!(!failing.load(Ordering::SeqCst), "wake probe")),
    )
    .expect("runtime");
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    ui_runtime
}

/// One conversation calls three hundred windows in turn, each closed after its call: it never
/// holds more than one lease, since a lease whose window closed is let go before the next is
/// opened.
///
/// Fails if a conversation keeps the lease of every window it ever called.
#[test]
fn a_conversation_drops_the_lease_of_a_closed_window() {
    let mut ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let wire = Wire::new();
    let mut session = wire.greet(ClientRole::Observer).expect("an observer");
    for n in 0..300_u64 {
        let presentation = ui_runtime.install_second_presentation_for_test();
        let window = wire.serve(&ui_runtime, presentation);
        let answer = wire.ask(
            &mut session,
            &ui_runtime,
            n + 1,
            "input.journal",
            json!({ "window": window }),
        );
        assert!(answer.get("result").is_some(), "call {n}: {answer}");
        assert_eq!(
            session.leases_held(),
            1,
            "call {n}: only the lease of the window it just called"
        );
        assert!(
            ui_runtime.close_presentation_entered(presentation),
            "window {n} closes"
        );
    }
}

/// A conversation that ends ends its leases, and frees the driver's seat only after: by its
/// client closing the connection and by a refusal that closes it. Once the closed conversation's
/// ends are served the window holds nothing it set, while the seat is still taken; once the
/// conversation is dropped the next driver's lease is admitted and finds the clock at its own
/// rate.
///
/// Fails if a closed conversation keeps its leases until it is dropped, or frees the seat
/// before it ends them.
#[test]
fn a_conversation_ends_its_leases_before_it_frees_its_seat() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let presentation = ui_runtime.presentation_id();
    let wire = Wire::new();
    let window = wire.serve(&ui_runtime, presentation);

    let closings: [(&str, Closing); 2] = [
        ("its client closed the connection", |session, _now| {
            session.peer_closed();
        }),
        ("a line past the protocol's bound", |session, now| {
            let mut long = vec![b'x'; MAX_LINE + 2];
            long.push(b'\n');
            session.receive(&long, now);
        }),
    ];
    for (n, (how, close)) in (0_u64..).zip(closings) {
        let mut driver = wire.greet(ClientRole::Driver).expect("the seat is free");
        let paused = wire.ask(
            &mut driver,
            &ui_runtime,
            1,
            "clock.set",
            clock(window, Some(0.0)),
        );
        assert!(paused.get("result").is_some(), "{how}: {paused}");
        assert_eq!(leased_rate(&ui_runtime, presentation), Some(0.0), "{how}");

        close(&mut driver, wire.now);
        driver.poll(wire.now, &wire.waker);
        let _report = ui_runtime.drain_commands();
        assert_eq!(
            leased_rate(&ui_runtime, presentation),
            None,
            "{how}: the close ended the lease before the conversation was dropped"
        );
        let refused = wire
            .greet(ClientRole::Driver)
            .expect_err("the closed conversation still holds the seat");
        assert_eq!(refused["error"]["code"], "not_driver", "{how}: {refused}");
        assert_ne!(driver.status(), Status::Open, "{how}");

        drop(driver);
        let mut next = wire.greet(ClientRole::Driver).expect("the seat is free");
        let read = wire.ask(
            &mut next,
            &ui_runtime,
            10 + n,
            "clock.set",
            clock(window, None),
        );
        assert_eq!(
            read["result"]["rate"], 1.0,
            "{how}: the next driver's lease is admitted and finds nothing held: {read}"
        );
    }
}

/// A conversation holding leases in two windows ends both when it is dropped while the owner's
/// wake panics: each end is queued, its wake's panic is contained, and the next owner turn
/// releases what both held.
///
/// Fails if the first end's wake unwinds out of the drop and leaves the second lease held.
#[test]
fn a_wake_that_panics_ends_every_lease_of_the_conversation() {
    let failing = Arc::new(AtomicBool::new(false));
    let mut ui_runtime = shown_with_wake(&failing);
    let first = ui_runtime.presentation_id();
    let second = ui_runtime.install_second_presentation_for_test();
    let wire = Wire::new();
    let mut driver = wire.greet(ClientRole::Driver).expect("the seat is free");
    for (n, presentation) in (1_u64..).zip([first, second]) {
        let window = wire.serve(&ui_runtime, presentation);
        let paused = wire.ask(
            &mut driver,
            &ui_runtime,
            n,
            "clock.set",
            clock(window, Some(0.0)),
        );
        assert!(paused.get("result").is_some(), "{paused}");
    }
    assert_eq!(leased_rate(&ui_runtime, first), Some(0.0));
    assert_eq!(leased_rate(&ui_runtime, second), Some(0.0));

    failing.store(true, Ordering::SeqCst);
    let dropped = catch(move || drop(driver));
    failing.store(false, Ordering::SeqCst);
    assert!(dropped.is_ok(), "an end's failed wake does not unwind");

    let _report = ui_runtime.drain_commands();
    assert_eq!(
        leased_rate(&ui_runtime, first),
        None,
        "the first lease ended"
    );
    assert_eq!(leased_rate(&ui_runtime, second), None, "and the second");
}

/// A conversation dropped while its thread unwinds ends its two leases under a wake that panics,
/// and the process does not abort: an end never unwinds, so no second panic starts during the
/// first. The first panic is the one that continues, and the leases are released.
///
/// Fails, by aborting the test process, if an end lets its wake's panic out of the drop.
#[test]
fn a_lease_dropped_while_another_unwinds_does_not_abort() {
    let failing = Arc::new(AtomicBool::new(false));
    let mut ui_runtime = shown_with_wake(&failing);
    let first = ui_runtime.presentation_id();
    let second = ui_runtime.install_second_presentation_for_test();
    let wire = Wire::new();
    let mut driver = wire.greet(ClientRole::Driver).expect("the seat is free");
    for (n, presentation) in (1_u64..).zip([first, second]) {
        let window = wire.serve(&ui_runtime, presentation);
        let paused = wire.ask(
            &mut driver,
            &ui_runtime,
            n,
            "clock.set",
            clock(window, Some(0.0)),
        );
        assert!(paused.get("result").is_some(), "{paused}");
    }

    failing.store(true, Ordering::SeqCst);
    let unwound = catch(move || {
        let _held = driver;
        panic!("the conversation's thread unwinds");
    });
    failing.store(false, Ordering::SeqCst);
    let caught = unwound.expect_err("the thread's own panic continues");
    assert_eq!(caught.text(), Some("the conversation's thread unwinds"));

    let _report = ui_runtime.drain_commands();
    assert_eq!(
        leased_rate(&ui_runtime, first),
        None,
        "the first lease ended"
    );
    assert_eq!(leased_rate(&ui_runtime, second), None, "and the second");
}

/// A subscription to the app's events is a cursor of the conversation's, not a hold: making
/// sixteen opens no lease in the app's window, a seventeenth is refused `busy` by the
/// conversation's bound, and each reads the app's reload until the conversation goes.
///
/// Fails if an app subscription opens a lease in a window, or is counted anywhere but its
/// conversation.
#[test]
fn an_app_subscription_holds_nothing_in_a_window_and_ends_with_its_conversation() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let presentation = ui_runtime.presentation_id();
    let wire = Wire::new();
    wire.serve(&ui_runtime, presentation);
    let mut observer = wire.greet(ClientRole::Observer).expect("an observer");
    let reloads = json!({ "events": [{ "event": "app.reloaded" }] });
    for n in 1..=16_u64 {
        let made = wire.ask(
            &mut observer,
            &ui_runtime,
            n,
            "events.subscribe",
            reloads.clone(),
        );
        assert_eq!(made["result"]["subscription"], n, "{made}");
        assert!(made["result"].get("window").is_none(), "{made}");
    }
    let refused = wire.ask(&mut observer, &ui_runtime, 17, "events.subscribe", reloads);
    assert_eq!(refused["error"]["code"], "busy", "{refused}");
    assert_eq!(observer.leases_held(), 0, "no window was asked for a lease");
    let state = ui_runtime
        .presentations
        .get(presentation)
        .expect("the presentation is open");
    assert_eq!(
        UiRuntime::with_leases(state, |leases| leases.is_vacant()),
        Some(true),
        "the window's table holds nothing of the conversation's"
    );

    wire.service
        .code_reloaded(flui_protocol::events::ReloadEvent::new(
            flui_protocol::reload::CodeVersion::try_new(1, 1).expect("a version counts from 1"),
            flui_protocol::reload::ProcessOutcome::reassembled(
                flui_protocol::reload::ViewsBehind::new(),
            ),
        ));
    observer.poll(wire.now, &wire.waker);
    let events = transmitted(&mut observer);
    assert_eq!(
        events
            .iter()
            .filter(|line| line["event"] == "app.reloaded")
            .count(),
        16,
        "each subscription reads the reload: {events:?}"
    );
    drop(observer);
    let mut next = wire.greet(ClientRole::Observer).expect("an observer");
    let made = wire.ask(
        &mut next,
        &ui_runtime,
        1,
        "events.subscribe",
        json!({ "events": [{ "event": "app.reloaded" }] }),
    );
    assert_eq!(
        made["result"]["subscription"], 17,
        "a number names one subscription for the life of the service: {made}"
    );
}

/// A conversation whose unsent lines fill its room for events still answers a request on a
/// window whose stream holds nothing: an answer waits only for lines of its window that are
/// queued ahead of it.
///
/// Fails if an answer is held back whenever the room is spent, so a conversation whose client
/// reads slowly answers nothing and wakes itself again on every poll.
#[test]
fn an_answer_waits_for_no_room_when_its_window_queued_nothing() {
    let mut ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let first = ui_runtime.presentation_id();
    let second = ui_runtime.install_second_presentation_for_test();
    let wire = Wire::new();
    let recorded = wire.serve(&ui_runtime, first);
    let quiet = wire.serve(&ui_runtime, second);
    let mut driver = wire.greet(ClientRole::Driver).expect("the seat is free");
    let started = wire.ask(
        &mut driver,
        &ui_runtime,
        1,
        "recording.start",
        serde_json::to_value(flui_protocol::record::RecordParams::input(Some(recorded)))
            .expect("the parameters serialize"),
    );
    assert!(started.get("result").is_some(), "{started}");
    let read = wire.ask(&mut driver, &ui_runtime, 2, "clock.set", clock(quiet, None));
    assert!(read.get("result").is_some(), "{read}");

    // More rows than the room for events, none of them transmitted.
    for revision in 1..=100 {
        ui_runtime.record_preferences(
            revision,
            Arc::new(flui_platform::SystemPreferences::default()),
        );
    }
    driver.poll(wire.now, &wire.waker);
    driver.receive(
        &line(&json!({ "id": 3, "method": "clock.set", "params": clock(quiet, None) })),
        wire.now,
    );
    for _ in 0..4 {
        driver.poll(wire.now, &wire.waker);
        let _report = ui_runtime.drain_commands();
    }
    driver.poll(wire.now, &wire.waker);
    let lines = transmitted(&mut driver);
    assert!(
        lines.iter().any(|line| line["id"] == 3),
        "the answer on the quiet window went out behind {} lines",
        lines.len()
    );

    // The rest of the rows, then exactly as many as the room holds: the streams are read out
    // with the room spent, and the conversation does not wake itself for lines it has not.
    driver.poll(wire.now, &wire.waker);
    let rest = transmitted(&mut driver).len();
    assert!(rest > 0, "the rows past the room went out next");
    // As many rows as the room for events holds.
    let fill = 64;
    for revision in 101..=164 {
        ui_runtime.record_preferences(
            revision,
            Arc::new(flui_platform::SystemPreferences::default()),
        );
    }
    let counted = CountingWaker::new().shared();
    driver.poll(wire.now, &counted.waker());
    assert_eq!(
        transmitted(&mut driver).len(),
        fill,
        "the room took every row queued"
    );
    assert_eq!(counted.count(), 0, "nothing queued wakes the conversation");
}

/// A call that times out while its window's lease is still being opened was never sent: it is
/// answered `timeout`, retry `soon`, with no effect, and the next call asks for the lease anew
/// rather than taking the refusal the owner later gave the first.
///
/// Fails if a call never sent claims it may have run and is not to be retried, or if a refusal
/// asked for by one request is handed to the next.
#[test]
fn a_call_that_timed_out_waiting_for_its_lease_was_not_sent() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let presentation = ui_runtime.presentation_id();
    let wire = Wire::new();
    let window = wire.serve(&ui_runtime, presentation);
    // The seat is held, so the owner refuses the conversation's open when it gets to it.
    let agent = ui_runtime
        .dev_agent_window(presentation, &Trail::new())
        .expect("the runtime hosts the presentation");
    let mut held = agent.lease(ClientRole::Driver).expect("room");
    let _report = ui_runtime.drain_commands();
    let held = held
        .try_take()
        .expect("answered")
        .expect("the seat is free");
    let mut driver = wire
        .greet(ClientRole::Driver)
        .expect("the conversation's seat is free");

    driver.receive(
        &line(&json!({ "id": 1, "method": "clock.set", "params": clock(window, Some(0.5)) })),
        wire.now,
    );
    driver.poll(wire.now, &wire.waker);
    let late = wire.now + std::time::Duration::from_secs(600);
    driver.poll(late, &wire.waker);
    let lines = transmitted(&mut driver);
    let timed_out = lines
        .iter()
        .find(|line| line["id"] == 1)
        .unwrap_or_else(|| panic!("the call is answered at its deadline: {lines:?}"));
    assert_eq!(timed_out["error"]["code"], "timeout", "{timed_out}");
    assert_eq!(timed_out["error"]["retry"], "soon", "{timed_out}");
    assert!(
        timed_out["error"].get("effect").is_none_or(Value::is_null),
        "nothing ran: {timed_out}"
    );

    // The owner refuses the open the first call asked for, then the held lease ends.
    let _report = ui_runtime.drain_commands();
    held.end();
    let _report = ui_runtime.drain_commands();
    let answered = wire.ask(
        &mut driver,
        &ui_runtime,
        2,
        "clock.set",
        clock(window, Some(0.5)),
    );
    assert!(
        answered.get("result").is_some(),
        "the next call asks for the lease again and is served: {answered}"
    );
    assert_eq!(leased_rate(&ui_runtime, presentation), Some(0.5));
}

/// A driver's conversation that goes ends its leases before it runs the service's
/// `on_driver_gone`: a hook that asks the window for a driver's lease asks after the end is
/// queued, so the owner admits it.
///
/// Fails if the conversation runs the hook, or frees its seat, before its leases' ends are
/// queued, so the hook's ask finds the seat still held.
#[test]
fn a_driver_gone_hook_finds_the_conversations_leases_ended() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let presentation = ui_runtime.presentation_id();
    let agent = ui_runtime
        .dev_agent_window(presentation, &Trail::new())
        .expect("the runtime hosts the presentation");
    let asked: Arc<CrossThreadMutex<Option<flui_view::dev_agent::AgentAnswer<_>>>> = Arc::default();
    let hook = {
        let asked = Arc::clone(&asked);
        move || {
            let answer = agent.lease(ClientRole::Driver).expect("room");
            *asked.lock() = Some(answer);
        }
    };
    let wire = Wire {
        service: Service::new(ServiceConfig {
            token: TOKEN.to_owned(),
            epoch: "0000001".parse::<Epoch>().expect("an epoch"),
            app: AppDescription::new("leases", "headless"),
            limits: Limits::default(),
            on_driver_gone: Some(Box::new(hook)),
            records_native: false,
            config: None,
            serves_window_screenshot: false,
            read_heap: None,
        }),
        now: Instant::now(),
        waker: CountingWaker::new().shared().waker(),
    };
    let window = wire.serve(&ui_runtime, presentation);
    let mut driver = wire.greet(ClientRole::Driver).expect("the seat is free");
    let answered = wire.ask(
        &mut driver,
        &ui_runtime,
        1,
        "clock.set",
        clock(window, Some(0.5)),
    );
    assert!(answered.get("result").is_some(), "{answered}");

    drop(driver);
    let _report = ui_runtime.drain_commands();
    let lease = asked
        .lock()
        .take()
        .expect("the hook ran")
        .try_take()
        .expect("the drain answers the hook's ask")
        .expect("the conversation's lease ended before the hook asked");
    assert_eq!(lease.role(), ClientRole::Driver);
    assert_eq!(
        leased_rate(&ui_runtime, presentation),
        None,
        "the ended lease's rate was let go"
    );
}
