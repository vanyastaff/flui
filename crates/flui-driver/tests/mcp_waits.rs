//! What an MCP server does with the calls that only wait for something in the app: each is made in its
//! turn, and holds up none after it.

use crate::hold::hold_for;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use flui_driver::mcp::Grant;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::method::METHODS;
use flui_driver::protocol::session::{ClientRole, Epoch};
use flui_driver::testing::{Reply, ScriptedAgent};
use serde_json::{Value, json};

use crate::mcp::{Client, LIMIT, app, cancelled, process_by, run, tap_by_name, text_of};

/// The parameters of a call that waits for a button.
fn wait() -> Value {
    json!({ "name": "wait_until", "arguments": { "condition": { "appears": { "role": "button" } } } })
}

/// The parameters of a call that acts.
fn tap() -> Value {
    json!({ "name": "element_tap", "arguments": tap_by_name() })
}

/// `call`, whose client asks to hear how it goes, by the name `token`.
fn with_token(mut call: Value, token: Value) -> Value {
    call["_meta"] = json!({ "progressToken": token });
    call
}

/// What the app says of a wait that got what it waited for.
fn satisfied() -> Reply {
    Reply::Result(json!({
        "end": "satisfied", "frames": 3,
        "observation": { "revision": 8, "count": 0, "matched": [] },
    }))
}

fn tapped() -> Reply {
    Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } }))
}

/// An app that answers each request once it is told with what, having said that it was asked for it.
struct GatedApp {
    asked: Receiver<String>,
    answers: Sender<Reply>,
}

impl GatedApp {
    fn app() -> (ScriptedAgent, Self) {
        let (asks, asked) = mpsc::channel();
        let (answers, told) = mpsc::channel();
        let agent = app(move |name, _| {
            let _ = asks.send(name.to_owned());
            told.recv_timeout(LIMIT).unwrap_or(Reply::Close)
        });
        (agent, Self { asked, answers })
    }

    fn is_asked(&self, method: &str) {
        let asked = self.asked.recv_timeout(LIMIT);
        assert_eq!(asked.as_deref(), Ok(method));
    }

    /// Fails if the app was asked for anything, once the server has heard what `client` sent.
    fn is_asked_nothing(&self, client: &mut Client) {
        client.request("ping", &json!({}));
        // What the server had made of it would have come by now.
        hold_for(Duration::from_millis(100));
        assert_eq!(self.asked.try_recv(), Err(TryRecvError::Empty));
    }

    fn answer(&self, reply: Reply) {
        self.answers.send(reply).expect("the app waits for it");
    }
}

/// An app whose waits end only as they are withdrawn; and what says that it was asked for one.
fn never() -> (ScriptedAgent, Receiver<()>) {
    let (asks, asked) = mpsc::channel();
    let agent = app(move |_, _| {
        let _ = asks.send(());
        Reply::ErrorOnceWithdrawn(ErrorObject::new(ErrorCode::Timeout, "let go"))
    });
    (agent, asked)
}

/// The next answer, which is to `id` and no refusal.
fn answered(client: &Client, id: u64) -> Value {
    let mut answer = client.answer();
    assert_eq!(
        (&answer["id"], &answer["result"]["isError"]),
        (&json!(id), &json!(false)),
        "{answer}"
    );
    answer["result"].take()
}

/// Whether `result` opens with that the app was replaced.
fn says_the_app_is_another(result: &Value) -> bool {
    let said = result["content"][0]["text"].as_str().unwrap_or_default();
    said.contains("The app was replaced")
}

/// What an agent waits for may be what its next call brings about. The wait observes the app, so it
/// takes no seat from a person who drives it.
#[test]
fn a_wait_holds_up_no_call_after_it() {
    let (waits, gated_app) = GatedApp::app();
    let mut client = Client::start(
        Grant::default(),
        vec![waits, app(|_, _| tapped()), app(|_, _| satisfied())],
    );
    let wait = client.send("tools/call", &wait());
    gated_app.is_asked("wait.until");
    let first = client.send("tools/call", &tap());
    answered(&client, first);
    let second = client.send("tools/call", &tap());
    answered(&client, second);
    gated_app.answer(satisfied());
    let result = answered(&client, wait);
    assert!(text_of(&result).contains("satisfied"), "{result}");
    assert_eq!(
        client.role_of(0),
        Some(ClientRole::Observer),
        "a wait does not drive"
    );
}

/// The calls before a wait may be what makes it false: an agent that acts and then waits means the
/// window as the act left it. Those after it are made once the app is asked to wait, and not while it
/// is only connected to.
#[test]
fn a_wait_is_asked_for_in_its_turn() {
    let (acts, act) = GatedApp::app();
    let (asks, asked) = mpsc::channel();
    let (shows, shown) = mpsc::channel::<()>();
    let methods: Vec<&str> = METHODS.iter().map(|row| row.name).collect();
    let script = move |name: &str, _: &Value| {
        let _ = asks.send(name.to_owned());
        if name == "window.list" {
            let _ = shown.recv_timeout(LIMIT);
            return Reply::Result(json!({ "windows": ["w1"] }));
        }
        Reply::ErrorOnceWithdrawn(ErrorObject::new(ErrorCode::Timeout, "let go"))
    };
    let waits = ScriptedAgent::start(&methods, Box::new(script)).expect("it binds its endpoint");
    let mut client = Client::start(Grant::default(), vec![acts, waits]);
    let first = client.send("tools/call", &tap());
    let wait = client.send("tools/call", &wait());
    let second = client.send("tools/call", &tap());
    act.is_asked("element.tap");
    client.request("ping", &json!({}));
    hold_for(Duration::from_millis(100));
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty), "in its turn");

    act.answer(tapped());
    answered(&client, first);
    assert_eq!(asked.recv_timeout(LIMIT).as_deref(), Ok("window.list"));
    act.is_asked_nothing(&mut client);

    shows.send(()).expect("the app starts");
    assert_eq!(asked.recv_timeout(LIMIT).as_deref(), Ok("wait.until"));
    act.is_asked("element.tap");
    act.answer(tapped());
    answered(&client, second);
    client.write(cancelled(wait));
}

/// What the wait is for may happen once, in the call after it, and a wait counts nothing from before the
/// app took it in: over two connections the call could get there first. So it is not made while the app
/// has not said that the wait is queued, and is made once the wait came to its end without that.
///
/// Red-check: the calls after it go on as soon as the wait is sent.
/// ```diff
/// src/mcp/waits.rs
///          let events = events.clone();
/// +        let _ = events.send(Event::Queued(ticket));
/// ```
#[test]
fn a_call_after_a_wait_is_made_once_the_app_queued_the_wait() {
    let (waits, wait_is) = GatedApp::app();
    let (acts, act) = GatedApp::app();
    waits.queue_nothing();
    let mut client = Client::start(Grant::default(), vec![waits, acts]);
    let waited = client.send("tools/call", &wait());
    wait_is.is_asked("wait.until");
    let tapped_by = client.send("tools/call", &tap());
    act.is_asked_nothing(&mut client);

    wait_is.answer(satisfied());
    answered(&client, waited);
    act.is_asked("element.tap");
    act.answer(tapped());
    answered(&client, tapped_by);
}

/// An app has room for so many conversations. A wait past those the server takes is made once one of
/// them ends, answered or cancelled, and holds up nothing meanwhile either.
#[test]
fn a_wait_too_many_lets_the_others_by() {
    let (mut agents, asked): (Vec<_>, Vec<_>) = (0..5).map(|_| never()).unzip();
    let (first_waits, gated_app) = GatedApp::app();
    agents[0] = first_waits;
    agents.insert(3, app(|_, _| tapped()));
    let mut client = Client::start(Grant::default(), agents);
    let waits: Vec<u64> = (0..5).map(|_| client.send("tools/call", &wait())).collect();
    gated_app.is_asked("wait.until");
    for asked in &asked[1..3] {
        asked.recv_timeout(LIMIT).expect("three are made at once");
    }
    let first = client.send("tools/call", &tap());
    answered(&client, first);
    assert_eq!(asked[3].try_recv(), Err(TryRecvError::Empty), "too many");

    gated_app.answer(satisfied());
    answered(&client, waits[0]);
    asked[3].recv_timeout(LIMIT).expect("there is room again");
    client.write(cancelled(waits[2]));
    asked[4].recv_timeout(LIMIT).expect("and again");
    let second = client.send("tools/call", &tap());
    answered(&client, second);
}

/// An app that takes no connection more, as one with many clients, is asked to wait over the one that
/// reads: the wait is made all the same, and at once, and holds up what comes after it as every call.
#[test]
fn a_wait_an_app_has_no_room_for_is_a_call_like_the_others() {
    let full = ErrorObject::new(ErrorCode::Busy, "it serves as many as it takes");
    let full = ScriptedAgent::start_refusing(full).expect("it binds its endpoint");
    let (reads, gated_app) = GatedApp::app();
    let mut client = Client::start(Grant::default(), vec![reads, full, app(|_, _| tapped())]);
    let log = json!({ "name": "window_log", "arguments": {} });
    let read = client.send("tools/call", &log);
    gated_app.is_asked("window.log");
    gated_app.answer(Reply::Result(json!({ "entries": [] })));
    answered(&client, read);
    let wait = client.send("tools/call", &wait());
    let since = Instant::now();
    gated_app.is_asked("wait.until");
    let took = since.elapsed();
    assert!(took < LIMIT / 4, "made after {took:?}");
    let tap = client.send("tools/call", &tap());
    gated_app.answer(satisfied());
    answered(&client, wait);
    answered(&client, tap);
}

/// A server that has only acted has no connection that reads. An app that takes no more is asked to
/// wait over the one that acts, and at once: it is there.
#[test]
fn a_wait_goes_over_the_connection_that_acts_where_it_is_the_only_one() {
    let full = ErrorObject::new(ErrorCode::Busy, "it serves as many as it takes");
    let full = ScriptedAgent::start_refusing(full).expect("it binds its endpoint");
    let (acts, gated_app) = GatedApp::app();
    let mut client = Client::start(Grant::default(), vec![acts, full]);
    let tap = client.send("tools/call", &tap());
    gated_app.is_asked("element.tap");
    gated_app.answer(tapped());
    answered(&client, tap);
    let wait = client.send("tools/call", &wait());
    let since = Instant::now();
    gated_app.is_asked("wait.until");
    let took = since.elapsed();
    assert!(took < LIMIT / 4, "made after {took:?}");
    gated_app.answer(satisfied());
    answered(&client, wait);
}

/// Such a wait whose app goes is made anew over a connection that reads: the seat of the next run is a
/// person's to take.
#[test]
fn a_wait_that_lost_the_connection_that_acts_takes_no_seat() {
    let full = ErrorObject::new(ErrorCode::Busy, "it serves as many as it takes");
    let full = ScriptedAgent::start_refusing(full).expect("it binds its endpoint");
    let (acts, gated_app) = GatedApp::app();
    let mut client = Client::start(Grant::default(), vec![acts, full, app(|_, _| satisfied())]);
    let tap = client.send("tools/call", &tap());
    gated_app.is_asked("element.tap");
    gated_app.answer(tapped());
    answered(&client, tap);
    let wait = client.send("tools/call", &wait());
    gated_app.is_asked("wait.until");
    gated_app.answer(Reply::Close);
    answered(&client, wait);
    assert_eq!(client.role_of(2), Some(ClientRole::Observer));
}

/// An app in `run` whose next wait ends by `reply`; and what it was asked for.
fn once(run: Epoch, reply: Reply) -> (ScriptedAgent, Receiver<String>) {
    let (asks, asked) = mpsc::channel();
    let mut reply = Some(reply);
    let agent = process_by(1, run, move |name, _| {
        let _ = asks.send(name.to_owned());
        reply.take().unwrap_or(Reply::Close)
    });
    (agent, asked)
}

/// An app that is restarted takes the waits in it down. One is made anew in the app that follows, once,
/// and before the calls whose turn has not come; one for an element of the run before is refused.
#[test]
fn a_wait_outlives_a_restart_of_the_app() {
    let (before, _) = once(run(1), Reply::Close);
    let (after, _) = once(run(2), satisfied());
    let mut client = Client::start(Grant::default(), vec![before, after]);
    let id = client.send("tools/call", &wait());
    let result = answered(&client, id);
    assert!(says_the_app_is_another(&result), "{result}");

    let closing = (1..=2).map(|nth| once(run(nth), Reply::Close).0);
    let mut client = Client::start(Grant::default(), closing.collect());
    let error = client.refused("wait_until", wait()["arguments"].clone());
    assert_eq!(
        (&error["code"], &error["kind"]),
        (&json!("gone"), &json!("process"))
    );

    let (before, _) = once(run(1), Reply::Close);
    let (after, asked) = once(run(2), satisfied());
    let mut client = Client::start(Grant::default(), vec![before, after]);
    let settles = json!({ "condition": { "appears": { "role": "button" } }, "window": "w1@0001" });
    let error = client.refused("wait_until", settles);
    assert_eq!(error["code"], "stale", "{error}");
    let sent = asked.try_iter().next();
    assert_eq!(sent, None, "it was meant for the run before");
}

/// The connection of a wait may be the first to reach another run: those that read and act are to the
/// run before, and go on answering for it unless they are closed.
#[test]
fn a_wait_that_finds_another_run_leaves_no_connection_to_the_one_before() {
    let log = |run| process_by(1, run, |_, _| Reply::Result(json!({ "entries": [] })));
    let (waits, _) = once(run(2), satisfied());
    let agents = vec![
        log(run(1)),
        process_by(1, run(1), |_, _| tapped()),
        waits,
        log(run(2)),
        process_by(1, run(2), |_, _| tapped()),
    ];
    let mut client = Client::start(Grant::default(), agents);
    client.call("window_log", json!({}));
    client.call("element_tap", tap_by_name());
    let result = client.call("wait_until", wait()["arguments"].clone());
    assert!(says_the_app_is_another(&result), "{result}");
    let result = client.call("window_log", json!({ "window": "w1@0002" }));
    assert_eq!(
        (&result["isError"], &result["_meta"]),
        (&json!(false), &Value::Null),
        "it is read from the new run, which was said: {result}"
    );
    client.call("element_tap", tap_by_name());
    assert_eq!(client.role_of(4), Some(ClientRole::Driver), "it acts there");
}

/// A wait that lost its app was asked for before the calls whose turn has not come, and stays before
/// them: they may be what makes it false.
#[test]
fn a_wait_made_anew_is_made_before_the_calls_after_it() {
    let ((waits, wait_ends), (acts, act), (again, anew)) =
        (GatedApp::app(), GatedApp::app(), GatedApp::app());
    let mut client = Client::start(Grant::default(), vec![waits, acts, again]);
    let wait = client.send("tools/call", &with_token(wait(), json!("wait")));
    wait_ends.is_asked("wait.until");
    let first = client.send("tools/call", &tap());
    act.is_asked("element.tap");
    let second = client.send("tools/call", &tap());
    wait_ends.answer(Reply::Close);
    // It waits for its turn again once the client is told that it is behind a call.
    let is_behind = |line: &Value| {
        let said = line["params"]["message"].as_str();
        said.is_some_and(|said| said.starts_with("wait_until, behind element_tap"))
    };
    let mut lines = std::iter::repeat_with(|| client.answer());
    assert!(lines.any(|line| is_behind(&line)));
    act.answer(tapped());
    assert!(lines.any(|line| line["id"] == first));
    anew.is_asked("wait.until");
    act.is_asked("element.tap");
    act.answer(tapped());
    assert!(lines.any(|line| line["id"] == second));
    anew.answer(satisfied());
    let answer = lines.find(|line| line["id"] == wait);
    assert_eq!(answer.expect("an answer")["result"]["isError"], false);
}

/// A server whose client leaves withdraws the waits, and answers one that ends soon.
#[test]
fn a_wait_does_not_keep_the_server() {
    let ((waits, gated_app), (never, asked)) = (GatedApp::app(), never());
    let mut client = Client::start(Grant::default(), vec![waits, never]);
    let id = client.send("tools/call", &wait());
    client.send("tools/call", &wait());
    gated_app.is_asked("wait.until");
    asked.recv_timeout(LIMIT).expect("the second is made too");
    let left = Instant::now();
    client.leaves();
    gated_app.answer(satisfied());
    answered(&client, id);
    drop(client);
    let took = left.elapsed();
    assert!(took < LIMIT / 2, "ended after {took:?}");
}

/// A client that left and still reads is told of its waits no more: each line it took would keep the
/// server for as long as an answer does.
#[test]
fn a_client_that_left_is_not_told_that_a_wait_goes_on() {
    let (agents, asked): (Vec<_>, Vec<_>) = (0..2).map(|_| never()).unzip();
    let mut client = Client::start(Grant::default(), agents);
    for (nth, asked) in asked.iter().enumerate() {
        client.send("tools/call", &with_token(wait(), json!(nth)));
        asked.recv_timeout(LIMIT).expect("it is made");
        // One is told of between two tellings of the other.
        hold_for(Duration::from_secs(1));
    }
    let left = Instant::now();
    client.leaves();
    drop(client);
    let took = left.elapsed();
    assert!(took < LIMIT / 2, "ended after {took:?}");
}

/// A model that waits is not silent: the connections beside its wait are let go after the idle time
/// without a call, not counting the time the wait took.
#[test]
fn a_wait_does_not_make_the_other_connections_idle() {
    let idle_timeout = Duration::from_secs(1);
    let (asks, asked) = mpsc::channel();
    let acts = app(move |name, _| match name {
        "session.holds" => {
            let _ = asks.send(Instant::now());
            Reply::Result(json!({ "windows": [], "app_subscriptions": [] }))
        }
        _ => tapped(),
    });
    let (waits, gated_app) = GatedApp::app();
    let grant = Grant {
        idle_timeout: Some(idle_timeout),
        ..Grant::default()
    };
    let mut client = Client::start(grant, vec![acts, waits]);
    client.call("element_tap", tap_by_name());
    let wait = client.send("tools/call", &wait());
    gated_app.is_asked("wait.until");
    hold_for(idle_timeout * 3 / 2);
    gated_app.answer(satisfied());
    answered(&client, wait);
    let ended = Instant::now();
    let asked_at = asked.recv_timeout(LIMIT).expect("it is let go in the end");
    let silence = asked_at.saturating_duration_since(ended);
    assert!(silence > idle_timeout / 2, "let go after {silence:?}");
}

/// A client may give up on a call it hears nothing of. One that asked for it is told every two seconds
/// that a call goes on, or what it is behind, with a number that grows; not of a call that was answered,
/// and no faster than it reads.
#[test]
fn a_client_is_told_that_a_call_goes_on() {
    let (acts, act) = GatedApp::app();
    let mut client = Client::start_on_a_full_pipe(Grant::default(), vec![acts, never().0]);
    let first = client.send("tools/call", &with_token(tap(), json!("act")));
    client.send("tools/call", &with_token(wait(), json!(7)));
    client.send("tools/call", &tap());
    client.send("tools/call", &with_token(tap(), json!({ "no": "token" })));
    act.is_asked("element.tap");
    // The first line is written, or waits in the pipe, for as long as nobody reads it.
    hold_for(Duration::from_secs(5));
    let mut early = Vec::new();
    let mut late = Vec::new();
    while late.len() < 2 {
        let line = client.answer();
        assert_eq!(line["method"], "notifications/progress", "{line}");
        let said = &line["params"];
        let (token, seconds) = (said["progressToken"].clone(), &said["progress"]);
        let seconds = seconds.as_u64().expect("a number of seconds");
        let at = if token == "act" {
            "element_tap"
        } else {
            assert_eq!(token, 7);
            "wait_until, behind element_tap"
        };
        assert_eq!(said["message"], format!("{at}: {seconds} s"));
        assert!(seconds >= 2, "{said}");
        let told = if seconds < 5 { &mut early } else { &mut late };
        // What was not read is not written: before the client read, each call was told of once at most.
        let is_new = !told.contains(&token);
        assert!(is_new || seconds >= 5, "{said} once more");
        if is_new {
            told.push(token);
        }
    }
    act.answer(tapped());
    let answer = std::iter::repeat_with(|| client.answer()).find(|line| line["id"] == first);
    assert_eq!(answer.expect("an answer")["result"]["isError"], false);
}
