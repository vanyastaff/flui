//! A request its client stops waiting for (ADR-0421 §4): one whose budget ran out or that a
//! `cancel` line names is withdrawn in one step, which the window's taking of it races. The window
//! runs what it had taken and never what it had not, and the answer says which.

use std::sync::atomic::Ordering;
use std::task::Waker;
use std::time::Duration;

use flui_protocol::act::ActParams;
use flui_protocol::events::{EventFilter, EventName};
use flui_protocol::locator::{Locator, Target};
use flui_protocol::tree::WindowId;
use flui_protocol::wait::{Condition, WaitParams};
use flui_protocol::wire::ActionName;
use flui_runtime::agent::{Limits, Session};
use flui_testing::host::HeadlessHost;
use flui_view::background::{BackgroundCapability, BackgroundTask};
use flui_view::prelude::*;
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_wire::{
    Counter, greeted, greeted_as, leased, line, listed_window, service, shown, shown_in,
    transmitted,
};

/// A frame, which every wait of these tests outlasts.
const FRAME: Duration = Duration::from_millis(16);

/// How the client stops waiting.
#[derive(Debug, Clone, Copy)]
enum Withdrawn {
    OutOfTime,
    Cancelled,
}

const WAYS: [Withdrawn; 2] = [Withdrawn::OutOfTime, Withdrawn::Cancelled];

impl Withdrawn {
    /// Stops waiting for request `id` of `session`, the conversation's clock at `now`: every line
    /// that answers it.
    fn stop(self, session: &mut Session, id: u64, now: Instant, waker: &Waker) -> Vec<Value> {
        match self {
            Self::OutOfTime => {
                let deadline = session.next_deadline().expect("the request has a budget");
                session.poll(deadline, waker);
            }
            Self::Cancelled => cancel(session, id, now, waker),
        }
        transmitted(session)
    }
}

fn cancel(session: &mut Session, id: u64, now: Instant, waker: &Waker) {
    session.receive(&line(&json!({ "cancel": id })), now);
    session.poll(now, waker);
}

/// Sends request `id` and polls once: the call is in the window's inbox, or behind another.
fn send(session: &mut Session, id: u64, method: &str, params: &Value, now: Instant, waker: &Waker) {
    session.receive(
        &line(&json!({ "id": id, "method": method, "params": params })),
        now,
    );
    session.poll(now, waker);
}

/// Pumps `host` until request `id` is answered.
fn answer(
    session: &mut Session,
    host: &mut HeadlessHost,
    id: u64,
    now: Instant,
    waker: &Waker,
) -> Value {
    for _ in 0..200 {
        let _ = host.pump(FRAME);
        session.poll(now, waker);
        if let Some(answer) = transmitted(session)
            .into_iter()
            .find(|line| line["id"] == json!(id))
        {
            return answer;
        }
    }
    panic!("request {id} is not answered");
}

fn tap() -> Value {
    json!(ActParams::new(
        Target::Locator(Locator::named("Go")),
        ActionName::Invoke
    ))
}

/// A [`Counter`] in an application that waits for a reply which never comes, so no wait ends with it
/// idle.
#[derive(Clone, StatefulView)]
struct Awaiting {
    page: Counter,
}

struct AwaitingState {
    _reply: BackgroundTask<()>,
}

impl StatefulView for Awaiting {
    type State = AwaitingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let background = ctx
            .capability::<BackgroundCapability>()
            .expect("the headless host runs background work");
        AwaitingState {
            _reply: background.io(std::future::pending()),
        }
    }
}

impl ViewState<Awaiting> for AwaitingState {
    fn build(&self, view: &Awaiting, _ctx: &dyn BuildContext) -> impl IntoView {
        view.page.clone()
    }
}

/// A wait for something that never happens.
fn wait_for_ever(window: &str) -> Value {
    wait_for(window, EventName::WindowClosed)
}

/// A wait of an hour for an event of `name`.
fn wait_for(window: &str, name: EventName) -> Value {
    let window = window.parse::<WindowId>().expect("a window's handle");
    let event = Condition::Event(EventFilter::new(name));
    json!(WaitParams::new(window, event).timeout_ms(3_600_000))
}

/// `answer` says that the request changed nothing and may be asked again.
fn assert_changed_nothing(answer: &Value) {
    let error = &answer["error"];
    assert_eq!(
        (&error["code"], &error["retry"], error.get("effect")),
        (&json!("timeout"), &json!("soon"), None),
        "{answer}"
    );
}

/// A request withdrawn before the window took it never runs, whatever it would have done: a tap
/// presses nothing, and the release of a clock's rate leaves the rate held.
///
/// Fails if the window runs what is still in its inbox, which a client that was told to try again
/// would do a second time.
#[test]
fn a_withdrawn_request_the_owner_had_not_taken_never_runs() {
    for way in WAYS {
        let service = service(Limits::default(), None);
        let (mut host, _agent, presses) = shown(&service);
        let waker = Waker::noop().clone();
        let now = Instant::now();
        let mut session = greeted(&service, now, &waker);
        let window = listed_window(&mut session, &mut host, now, &waker);
        let paused = json!({ "window": window, "request": { "rate": 0.0 } });
        send(&mut session, 1, "clock.set", &paused, now, &waker);
        let set = answer(&mut session, &mut host, 1, now, &waker);
        assert!(set.get("result").is_some(), "{set}");

        let released = json!({ "window": window, "request": { "rate": 1.0 } });
        for (id, method, params) in [
            (2, "element.perform_action", tap()),
            (3, "clock.set", released),
        ] {
            send(&mut session, id, method, &params, now, &waker);
            let answered = way.stop(&mut session, id, now, &waker);
            assert_eq!(answered.len(), 1, "{way:?} {method}: {answered:?}");
            assert_changed_nothing(&answered[0]);
        }
        send(&mut session, 4, "session.holds", &json!({}), now, &waker);
        let held = answer(&mut session, &mut host, 4, now, &waker);
        assert_eq!(
            held["result"]["windows"][0]["clock_rate"], 0.0,
            "{way:?}: {held}"
        );
        assert_eq!(presses.load(Ordering::SeqCst), 0, "{way:?}");
    }
}

/// A client that goes, as one that was killed does, stops waiting for what it asked too: an act the
/// window has not taken is never made for nobody.
#[test]
fn a_request_whose_client_went_before_the_owner_took_it_never_runs() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    send(
        &mut session,
        1,
        "element.perform_action",
        &tap(),
        now,
        &waker,
    );
    session.peer_closed();
    for _ in 0..4 {
        let _ = host.pump(FRAME);
    }
    assert_eq!(presses.load(Ordering::SeqCst), 0);
}

/// An act the window had taken runs to its end, and its answer says that it may have run and is
/// not to be sent again. The window here draws no frame, so the act is done and the reading it owes
/// is not.
#[test]
fn a_withdrawn_request_the_owner_had_taken_runs_and_says_it_may_have() {
    for way in WAYS {
        let service = service(Limits::default(), None);
        let (mut host, _agent, presses) = shown(&service);
        let waker = Waker::noop().clone();
        let now = Instant::now();
        let mut session = greeted(&service, now, &waker);
        leased(&mut session, &mut host, now, &waker);
        host.set_window_visible(false);
        let mut read_back = tap();
        read_back["snapshot"] = json!("full");
        send(
            &mut session,
            1,
            "element.perform_action",
            &read_back,
            now,
            &waker,
        );
        let _ = host.pump(FRAME);
        session.poll(now, &waker);
        assert!(transmitted(&mut session).is_empty(), "the reading is owed");

        let answered = way.stop(&mut session, 1, now, &waker);
        assert_eq!(answered.len(), 1, "{way:?}: {answered:?}");
        let error = &answered[0]["error"];
        assert_eq!(
            (&error["code"], &error["retry"], &error["effect"]["kind"]),
            (&json!("timeout"), &json!("never"), &json!("may_have_run")),
            "{way:?}: {answered:?}"
        );
        assert_eq!(presses.load(Ordering::SeqCst), 1, "{way:?}");
        host.set_window_visible(true);
        for _ in 0..4 {
            let _ = host.pump(FRAME);
            session.poll(now, &waker);
        }
        let late = transmitted(&mut session);
        assert!(late.is_empty(), "a request is answered once: {late:?}");
        assert_eq!(presses.load(Ordering::SeqCst), 1, "{way:?}");
    }
}

/// A wait that is withdrawn is over at once: the request behind it, which waited for its turn, is
/// made and answered, an hour before the wait's own budget ends.
#[test]
fn a_cancelled_wait_frees_the_conversation_for_the_next_request() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown_in(&service, |page| Awaiting { page });
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    let wait = wait_for_ever(&window);
    send(&mut session, 1, "wait.until", &wait, now, &waker);
    for _ in 0..4 {
        let _ = host.pump(FRAME);
        session.poll(now, &waker);
    }
    let tap = tap();
    send(&mut session, 2, "element.perform_action", &tap, now, &waker);
    let said = transmitted(&mut session);
    assert_eq!(said, [json!({ "parked": 1 })], "the wait goes on");

    cancel(&mut session, 1, now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["id"], 1, "{answered:?}");
    // A wait changes nothing, so it may be asked again though the window had taken it.
    assert_changed_nothing(&answered[0]);
    let tapped = answer(&mut session, &mut host, 2, now, &waker);
    assert!(tapped.get("result").is_some(), "{tapped}");
    assert_eq!(presses.load(Ordering::SeqCst), 1);
}

/// A window that holds a wait says so once, when it holds it and not as it is asked: an event that comes
/// once, brought about over another conversation behind that line, ends the wait (ADR-0421 §7).
///
/// Fails if the line is written before the wait is parked, twice, or not at all.
#[test]
fn a_wait_that_is_held_says_so_before_the_event_it_waits_for() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown_in(&service, |page| Awaiting { page });
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut acts = greeted(&service, now, &waker);
    let window = listed_window(&mut acts, &mut host, now, &waker);
    let mut waits = greeted_as(&service, now, &waker, Some("observer")).0;
    let wait = wait_for(&window, EventName::WindowSnapshotChanged);
    send(&mut waits, 1, "wait.until", &wait, now, &waker);
    let said = transmitted(&mut waits);
    assert!(said.is_empty(), "the window has not taken it: {said:?}");

    let mut said = Vec::new();
    for _ in 0..4 {
        let _ = host.pump(FRAME);
        waits.poll(now, &waker);
        said.append(&mut transmitted(&mut waits));
    }
    assert_eq!(said, [json!({ "parked": 1 })]);

    send(&mut acts, 2, "element.perform_action", &tap(), now, &waker);
    answer(&mut acts, &mut host, 2, now, &waker);
    let ended = answer(&mut waits, &mut host, 1, now, &waker);
    assert_eq!(ended["result"]["end"], "satisfied", "{ended}");
    assert_eq!(presses.load(Ordering::SeqCst), 1);
}

/// A wait the window answers as it takes it is held nowhere, and no other call is: the answer is the one
/// line written for either.
#[test]
fn a_call_that_is_not_held_says_nothing_before_its_answer() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    let there = json!({ "window": window, "condition": { "appears": { "name": "Go" } } });
    let snapshot = json!({ "window": window });
    for (id, method, params) in [(1, "wait.until", &there), (2, "window.snapshot", &snapshot)] {
        send(&mut session, id, method, params, now, &waker);
        let mut said = Vec::new();
        for _ in 0..4 {
            let _ = host.pump(FRAME);
            session.poll(now, &waker);
            said.append(&mut transmitted(&mut session));
        }
        assert_eq!(said.len(), 1, "{method}: {said:?}");
        assert!(said[0].get("result").is_some(), "{method}: {said:?}");
    }
}

/// A `cancel` is read ahead of the requests that wait: one whose turn has not come is answered
/// at once, while the one before it still runs, and its turn never comes.
#[test]
fn a_request_withdrawn_before_its_turn_is_answered_at_once() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    let wait = wait_for_ever(&window);
    send(&mut session, 1, "wait.until", &wait, now, &waker);
    for id in 2..=4 {
        let tap = tap();
        send(
            &mut session,
            id,
            "element.perform_action",
            &tap,
            now,
            &waker,
        );
    }
    cancel(&mut session, 3, now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["id"], 3, "{answered:?}");
    assert_changed_nothing(&answered[0]);

    cancel(&mut session, 1, now, &waker);
    assert_eq!(transmitted(&mut session)[0]["id"], 1);
    for id in [2, 4] {
        let tapped = answer(&mut session, &mut host, id, now, &waker);
        assert!(tapped.get("result").is_some(), "{tapped}");
    }
    assert_eq!(presses.load(Ordering::SeqCst), 2);
}

/// A `cancel` that names no request the conversation holds is passed over in silence, and one that
/// comes after the window answered finds that answer: the two crossed.
#[test]
fn a_cancel_that_comes_too_late_changes_nothing() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    let tap = tap();
    send(&mut session, 1, "element.perform_action", &tap, now, &waker);
    let _ = host.pump(FRAME);
    cancel(&mut session, 1, now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert!(answered[0].get("result").is_some(), "{answered:?}");
    for id in [1, 7] {
        cancel(&mut session, id, now, &waker);
        let said = transmitted(&mut session);
        assert!(said.is_empty(), "{said:?}");
    }
    assert_eq!(presses.load(Ordering::SeqCst), 1);
}

/// A client that asks and withdraws in a loop has no more calls in the window's inbox than the
/// conversation holds requests: a withdrawn one keeps its place until the window has passed over
/// it, and the next is refused `busy`. The same holds of the first call to a window, whose lease
/// is asked for before it.
#[test]
fn withdrawn_requests_count_against_the_queue_until_the_owner_takes_them() {
    let limits = Limits {
        queue: 3,
        ..Limits::default()
    };
    for is_leased in [true, false] {
        let service = service(limits, None);
        let (mut host, _agent, presses) = shown(&service);
        let waker = Waker::noop().clone();
        let now = Instant::now();
        let mut session = greeted(&service, now, &waker);
        if is_leased {
            leased(&mut session, &mut host, now, &waker);
        }
        for turn in 0..3 {
            let mut withdrawn = 0;
            for id in 1..=20 {
                let tap = tap();
                send(
                    &mut session,
                    id,
                    "element.perform_action",
                    &tap,
                    now,
                    &waker,
                );
                cancel(&mut session, id, now, &waker);
                let answered = transmitted(&mut session);
                assert_eq!(answered.len(), 1, "{answered:?}");
                if answered[0]["error"]["code"] == "timeout" {
                    assert_changed_nothing(&answered[0]);
                    withdrawn += 1;
                } else {
                    assert_eq!(answered[0]["error"]["code"], "busy", "{answered:?}");
                }
            }
            assert_eq!(
                withdrawn, 3,
                "leased {is_leased}, turn {turn}: the places it has"
            );
            let _ = host.pump(FRAME);
        }
        assert_eq!(presses.load(Ordering::SeqCst), 0, "leased {is_leased}");
    }
}

/// A request that is withdrawn as the lease it waits for comes is not sent to the window first: it
/// leaves nothing in the inbox, so it has no place in the queue any more.
#[test]
fn a_request_withdrawn_as_its_lease_comes_is_not_sent() {
    let limits = Limits {
        queue: 1,
        ..Limits::default()
    };
    for way in WAYS {
        let service = service(limits, None);
        let (mut host, _agent, presses) = shown(&service);
        let waker = Waker::noop().clone();
        let now = Instant::now();
        let mut session = greeted(&service, now, &waker);
        send(
            &mut session,
            1,
            "element.perform_action",
            &tap(),
            now,
            &waker,
        );
        let _ = host.pump(FRAME);
        let answered = way.stop(&mut session, 1, now, &waker);
        assert_eq!(answered.len(), 1, "{way:?}: {answered:?}");
        assert_changed_nothing(&answered[0]);
        send(
            &mut session,
            2,
            "element.perform_action",
            &tap(),
            now,
            &waker,
        );
        let said = transmitted(&mut session);
        assert!(said.is_empty(), "{way:?}: it has a place: {said:?}");
        let tapped = answer(&mut session, &mut host, 2, now, &waker);
        assert!(tapped.get("result").is_some(), "{way:?}: {tapped}");
        assert_eq!(presses.load(Ordering::SeqCst), 1, "{way:?}");
    }
}

/// A client that gave two requests one id withdraws each with a `cancel` of its own, the one under
/// way first, though it sent both before the conversation answered either.
#[test]
fn as_many_cancels_as_requests_of_one_id_withdraw_them_all() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    leased(&mut session, &mut host, now, &waker);
    for _ in 0..2 {
        send(
            &mut session,
            1,
            "element.perform_action",
            &tap(),
            now,
            &waker,
        );
    }
    for _ in 0..2 {
        session.receive(&line(&json!({ "cancel": 1 })), now);
    }
    session.poll(now, &waker);
    let answered = transmitted(&mut session);
    assert_eq!(answered.len(), 2, "{answered:?}");
    answered.iter().for_each(assert_changed_nothing);
    let _ = host.pump(FRAME);
    assert_eq!(presses.load(Ordering::SeqCst), 0);
}
