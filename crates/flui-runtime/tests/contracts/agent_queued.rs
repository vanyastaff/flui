//! A client that asks to be told that its request is queued (ADR-0421 §7) can order what it asks over
//! several conversations: what any of them asks once the line came is taken after the request.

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
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_wire::{
    greeted, greeted_as, leased, line, listed_window, service, shown, transmitted,
};

const FRAME: Duration = Duration::from_millis(16);

/// Pumps `host` once and polls `session`: every line it then has for its client.
fn pumped(
    session: &mut Session,
    host: &mut HeadlessHost,
    now: Instant,
    waker: &Waker,
) -> Vec<Value> {
    let _ = host.pump(FRAME);
    session.poll(now, waker);
    transmitted(session)
}

/// A wait for an event counts none from before it, so an act that emits one, asked over a conversation
/// whose lease is open already, would overtake a wait whose own lease is not. The act asked once the wait
/// is queued comes after it, though no owner turn stands between the two.
///
/// Red-check: the client is told as its lease is asked for.
/// ```diff
/// src/agent/dispatch.rs
/// -        let is_queued = matches!(&self.work, Work::Window(answer) if answer.is_sent());
/// +        let is_queued = matches!(&self.work, Work::Window(_));
/// ```
#[test]
fn an_act_asked_once_a_wait_is_queued_emits_what_the_wait_is_for() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut acts = greeted(&service, now, &waker);
    leased(&mut acts, &mut host, now, &waker);
    let (mut waits, _) = greeted_as(&service, now, &waker, Some("observer"));
    let window = listed_window(&mut waits, &mut host, now, &waker)
        .parse::<WindowId>()
        .expect("a window's handle");

    let changes = Condition::Event(EventFilter::new(EventName::WindowSnapshotChanged));
    let params = WaitParams::new(window, changes).timeout_ms(3_600_000);
    let wait = json!({ "id": 7, "method": "wait.until", "tells_queued": true, "params": params });
    waits.receive(&line(&wait), now);
    waits.poll(now, &waker);
    let early = transmitted(&mut waits);
    assert!(early.is_empty(), "its lease is not open yet: {early:?}");
    let told = pumped(&mut waits, &mut host, now, &waker);
    assert_eq!(told, [json!({ "queued": 7 })]);

    let tap = json!({
        "id": 1, "method": "element.perform_action",
        "params": ActParams::new(Target::Locator(Locator::named("Go")), ActionName::Invoke),
    });
    acts.receive(&line(&tap), now);
    acts.poll(now, &waker);
    let mut lines = Vec::new();
    for _ in 0..8 {
        lines.extend(pumped(&mut waits, &mut host, now, &waker));
        acts.poll(now, &waker);
    }
    assert_eq!(
        presses.load(Ordering::SeqCst),
        1,
        "{:?}",
        transmitted(&mut acts)
    );
    assert_eq!(lines.len(), 1, "told once, then answered once: {lines:?}");
    assert_eq!(
        (&lines[0]["id"], &lines[0]["result"]["end"]),
        (&json!(7), &json!("satisfied")),
        "{lines:?}"
    );
}

/// What a client asks after a wait stands behind it until the wait is queued, so a window whose owner takes
/// no turn, stopped in a debugger perhaps, refuses the wait as soon as it refuses any request, and not at the
/// end of the hour the wait is for. One that is queued has its hour.
///
/// Red-check: a wait that is not queued has its hour too.
/// ```diff
/// src/agent/dispatch.rs
/// -            Work::Window(answer) if !answer.is_sent() => self.queued_by,
///              _ => self.answered_by,
/// ```
#[test]
fn a_wait_no_owner_queues_is_refused_within_the_reply_timeout() {
    let limits = Limits::default();
    let service = service(limits, None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker)
        .parse::<WindowId>()
        .expect("a window's handle");
    let never = Condition::Event(EventFilter::new(EventName::WindowClosed));
    let params = WaitParams::new(window, never).timeout_ms(3_600_000);
    let wait = json!({ "id": 7, "method": "wait.until", "tells_queued": true, "params": params });

    session.receive(&line(&wait), now);
    session.poll(now, &waker);
    let late = now + limits.reply_timeout;
    assert_eq!(session.next_deadline(), Some(late));
    session.poll(late, &waker);
    let refused = transmitted(&mut session);
    assert_eq!(refused.len(), 1, "{refused:?}");
    let error = &refused[0]["error"];
    assert_eq!(
        (&error["code"], &error["retry"], error.get("effect")),
        (&json!("timeout"), &json!("soon"), None),
        "{refused:?}"
    );

    session.receive(&line(&wait), late);
    session.poll(late, &waker);
    let told = pumped(&mut session, &mut host, late, &waker);
    assert_eq!(told, [json!({ "queued": 7 })]);
    let hour = late + limits.reply_timeout + Duration::from_hours(1);
    assert_eq!(session.next_deadline(), Some(hour));
}

/// Only a request that asks is told, since a client that did not ask has nothing to do with the word; and
/// one the agent answers without a window has nothing to be told.
#[test]
fn a_request_that_did_not_ask_or_needs_no_window_is_only_answered() {
    let service = service(Limits::default(), None);
    let (mut host, _agent, _presses) = shown(&service);
    let waker = Waker::noop().clone();
    let now = Instant::now();
    let mut session = greeted(&service, now, &waker);
    let window = listed_window(&mut session, &mut host, now, &waker);
    for (request, told) in [
        (
            json!({ "id": 1, "method": "wait.frames", "params": { "window": window, "frames": 1 } }),
            false,
        ),
        (
            json!({ "id": 1, "method": "window.list", "tells_queued": true }),
            false,
        ),
        (
            json!({
                "id": 1, "method": "wait.frames", "tells_queued": true,
                "params": { "window": window, "frames": 1 },
            }),
            true,
        ),
    ] {
        session.receive(&line(&request), now);
        session.poll(now, &waker);
        let mut lines = transmitted(&mut session);
        for _ in 0..4 {
            lines.extend(pumped(&mut session, &mut host, now, &waker));
        }
        let first_is_told = lines.first() == Some(&json!({ "queued": 1 }));
        assert_eq!(first_is_told, told, "{request}: {lines:?}");
        assert_eq!(lines.len(), 1 + usize::from(told), "{request}: {lines:?}");
        let answer = lines.last().expect("the answer");
        assert!(answer.get("result").is_some(), "{request}: {lines:?}");
    }
}
