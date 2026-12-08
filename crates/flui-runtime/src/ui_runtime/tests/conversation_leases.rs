//! A conversation's leases (ADR-0421 §1, §2): one per window it called, let go once its window
//! closed, ended before the conversation frees its seat, and ended without unwinding however the
//! owner's wake fails.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Waker;

use flui_foundation::PresentationId;
use flui_foundation::panic::catch;
use flui_foundation::testing::CountingWaker;
use flui_protocol::clock::{ClockParams, ClockRequest};
use flui_protocol::framing::MAX_LINE;
use flui_protocol::session::{AppDescription, ClientRole};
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
                app: AppDescription::new("leases", "headless"),
                limits: Limits::default(),
                on_driver_gone: None,
                records_native: false,
            }),
            now: Instant::now(),
            waker: CountingWaker::new().shared().waker(),
        }
    }

    /// Serve `presentation`'s window to the service, as a transport's hook does.
    fn serve(&self, ui_runtime: &UiRuntime, presentation: PresentationId) -> WindowId {
        let window = ui_runtime
            .dev_agent_window(presentation)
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
        .map(|bytes| serde_json::from_slice::<Value>(&bytes).expect("each line is JSON"))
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
    assert!(
        UiRuntime::with_leases(state, |leases| leases.is_vacant()).unwrap_or(true),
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
        made["result"]["subscription"], 1,
        "the next conversation starts its own count: {made}"
    );
}
