//! Who hears the events an app sends: a sink on the connection's own thread
//! ([`Driver::observe_events`]). And the other two ends a session speaks to: the run that
//! started an app, and a forwarded port.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::events::Event;
use flui_driver::protocol::framing::{BlobId, Frame};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::version::PROTOCOL_VERSION;
use flui_driver::testing::{AfterLines, Reply, ScriptedAgent};
use flui_driver::trace::TraceOptions;
use flui_driver::{Driver, Endpoint, Error};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(10);

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// The hello of an app that names nothing of itself.
fn greeting() -> Value {
    json!({ "hello": { "protocol": PROTOCOL_VERSION, "epoch": "0000001" } })
}

/// A frame event numbered `number`, padded by `padding` bytes.
fn frame(number: u64, padding: usize) -> Value {
    json!({
        "event": "window.frame",
        "params": {
            "window": "w1", "frame": number, "presented": true, "padding": "x".repeat(padding),
        },
    })
}

/// What `frames` carries until its sink is dropped, which has to come within [`WAIT`].
fn until_dropped(frames: &mpsc::Receiver<u64>) -> Vec<u64> {
    let mut heard = Vec::new();
    loop {
        match frames.recv_timeout(WAIT) {
            Ok(frame) => heard.push(frame),
            Err(mpsc::RecvTimeoutError::Disconnected) => return heard,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the sink lives on after {heard:?}"),
        }
    }
}

fn attach(agent: &ScriptedAgent) -> Driver {
    Driver::attach(&agent.endpoint(), agent.token(), WAIT).expect("the driver attaches")
}

/// A session with `agent` whose frames go to the receiver, by their number.
fn frames_of(agent: &ScriptedAgent) -> (Driver, mpsc::Receiver<u64>) {
    let (sent, frames) = mpsc::channel();
    let session = Driver::observe_events(&agent.endpoint(), agent.token(), WAIT, move |event| {
        if let Event::WindowFrame(frame) = event {
            let _ = sent.send(frame.frame);
        }
    })
    .expect("the driver attaches");
    (session, frames)
}

/// A stand-in app on a loopback port: it greets one client, answers its first request with the
/// bytes `answer` makes of the request's id, all in one write, and stays until the client leaves.
fn answering(
    answer: impl FnOnce(&Value) -> Vec<u8> + Send + 'static,
) -> (Endpoint, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let endpoint = Endpoint::Forwarded(listener.local_addr().expect("the port's address"));
    let app = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a client");
        let mut out = stream.try_clone().expect("a second handle");
        let mut lines = BufReader::new(stream).lines();
        let mut next = || lines.next().expect("a line").expect("a line of text");
        next();
        let mut hello = greeting();
        hello["hello"]["capabilities"] = json!({
            "paths": [], "pointers": [], "captures": [], "methods": ["window.list"],
        });
        writeln!(out, "{hello}").expect("the hello's answer");
        let asked: Value = serde_json::from_str(&next()).expect("a request");
        out.write_all(&answer(&asked["id"])).expect("the answer");
        // Until the driver leaves.
        let _ = lines.next();
    });
    (endpoint, app)
}

/// `lines`, each ended.
fn joined(lines: &[Value]) -> Vec<u8> {
    lines
        .iter()
        .flat_map(|line| format!("{line}\n").into_bytes())
        .collect()
}

/// The answer to `window.list` as request `id`.
fn windows(id: &Value) -> Value {
    json!({ "id": id, "result": { "windows": ["w1"] } })
}

/// However many events come before an answer, and whether or not the caller reads any, each is
/// with the sink, in order, when the answer is with the caller. A session without one keeps the
/// newest 1024.
#[test]
fn a_sink_has_every_event_sent_before_an_answer() {
    const SENT: u64 = 5_000;
    let agent = || {
        ScriptedAgent::start(
            &["window.list"],
            Box::new(|_, _| Reply::LinesThenResult {
                lines: (1..=SENT).map(|number| frame(number, 0)).collect(),
                result: json!({ "windows": ["w1"] }),
            }),
        )
        .expect("the stand-in binds its endpoint")
    };
    let heard = agent();
    let (mut session, frames) = frames_of(&heard);
    session.windows().expect("the answer");
    assert_eq!(
        frames.try_iter().collect::<Vec<_>>(),
        (1..=SENT).collect::<Vec<_>>()
    );
    let (events, dropped) = session.take_events();
    assert_eq!((events.len(), dropped), (0, 0), "the sink had them all");

    let unheard = agent();
    let mut session = attach(&unheard);
    session.windows().expect("the answer");
    let (events, dropped) = session.take_events();
    assert_eq!((events.len(), dropped), (1024, SENT - 1024));
}

/// A trace takes the events once a command has ended, so what a long one hears waits for it: more
/// events than a caller's room are all with the trace, and none is marked lost.
#[test]
fn a_trace_loses_none_of_the_events_a_long_command_heard() {
    const SENT: u64 = 5_000;
    let agent = ScriptedAgent::start(
        &["window.list"],
        Box::new(|_, _| Reply::LinesThenResult {
            lines: (1..=SENT).map(|number| frame(number, 0)).collect(),
            result: json!({ "windows": ["w1"] }),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut session = attach(&agent);
    let root = tempfile::tempdir().expect("a temporary directory");
    let trace = || TraceOptions::new(root.path().join("long.flui-trace"));
    session.start_trace(trace()).expect("the trace starts");
    session.windows().expect("the answer");
    let summary = session
        .finish_trace(&mut Report::new())
        .expect("the trace finishes");
    assert_eq!(summary.gaps, 0, "{summary:?}");

    // The room is the caller's again, after a trace and after one that did not start.
    let _ = session.take_events();
    for refuses_a_trace in [false, true] {
        if refuses_a_trace {
            assert!(session.start_trace(trace()).is_err(), "it holds a trace");
            let _ = session.take_events();
        }
        session.windows().expect("the answer");
        let (events, dropped) = session.take_events();
        assert_eq!((events.len(), dropped), (1024, SENT - 1024));
    }
}

/// An answer that comes after its call gave up, and the pixels it announced, are passed over, with a
/// sink as without: the next call reads its own answer.
#[test]
fn a_late_answer_and_its_payload_are_passed_over() {
    for with_sink in [true, false] {
        let (endpoint, app) = answering(|id| {
            // An earlier call's answer and its three bytes, then an event, then this call's answer.
            let blob = json!({ "blob": { "id": "b9", "bytes": 3 } });
            let late = Frame::Payload {
                id: BlobId::new(9),
                bytes: b"\n{\"".to_vec(),
            };
            let mut sent = joined(&[json!({ "id": 99, "result": blob })]);
            sent.extend(late.into_runs().concat());
            sent.extend(joined(&[frame(1, 0), windows(id)]));
            sent
        });
        let (sent, frames) = mpsc::channel();
        let mut session = if with_sink {
            Driver::observe_events(&endpoint, TOKEN, WAIT, move |event| {
                let _ = sent.send(event);
            })
        } else {
            Driver::observe(&endpoint, TOKEN, WAIT)
        }
        .expect("the driver attaches");
        assert_eq!(session.windows().expect("the answer").len(), 1);
        let events = session.take_events().0.len() + frames.try_iter().count();
        assert_eq!(events, 1, "the event behind the payload is one");
        drop(session);
        app.join().expect("the stand-in app");
    }
}

/// A sink that panics loses the event it held and no other, and the call goes on.
#[test]
fn a_sink_that_panics_loses_the_event_it_held() {
    let agent = ScriptedAgent::start(
        &["window.list"],
        Box::new(|_, _| Reply::LinesThenResult {
            lines: (1..=3).map(|number| frame(number, 0)).collect(),
            result: json!({ "windows": ["w1"] }),
        }),
    )
    .expect("the stand-in binds its endpoint");
    let (sent, frames) = mpsc::channel();
    let mut session =
        Driver::observe_events(&agent.endpoint(), agent.token(), WAIT, move |event| {
            let Event::WindowFrame(frame) = event else {
                return;
            };
            assert_ne!(frame.frame, 2, "the sink does not like this one");
            let _ = sent.send(frame.frame);
        })
        .expect("the driver attaches");
    session.windows().expect("the answer");
    assert_eq!(frames.try_iter().collect::<Vec<_>>(), [1, 3]);
    let (events, dropped) = session.take_events();
    assert_eq!((events.len(), dropped), (0, 1));
    assert_eq!(session.take_events().1, 0, "counted once");
}

/// A sink that blocks stops the reading: what the app sends backs up to the app, which holds it
/// within its own bound, and all of it arrives once the sink goes on.
#[test]
fn a_sink_that_blocks_stops_the_reading() {
    const SENT: u64 = 256;
    let agent = ScriptedAgent::start(
        &["window.list"],
        Box::new(|_, _| Reply::ResultThenLines {
            result: json!({ "windows": ["w1"] }),
            lines: (1..=SENT).map(|number| frame(number, 16 << 10)).collect(),
            then: AfterLines::Serve,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let (go_on, blocked) = mpsc::channel::<()>();
    let (sent, frames) = mpsc::channel();
    let mut session =
        Driver::observe_events(&agent.endpoint(), agent.token(), WAIT, move |event| {
            if let Event::WindowFrame(frame) = event {
                if frame.frame == 1 {
                    let _ = blocked.recv();
                }
                let _ = sent.send(frame.frame);
            }
        })
        .expect("the driver attaches");
    session.windows().expect("the answer before the events");
    let mut written = agent.lines_written();
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now = agent.lines_written();
        if now == written {
            break;
        }
        written = now;
    }
    let all = usize::try_from(SENT).expect("a small count") + 2;
    assert!(written < all, "the app wrote {written} of {all} lines");

    go_on.send(()).expect("the sink waits");
    let heard: Vec<u64> = (0..SENT)
        .map(|_| frames.recv_timeout(WAIT).expect("the next frame"))
        .collect();
    assert_eq!(heard, (1..=SENT).collect::<Vec<_>>());
}

/// The end of the conversation is the end of the sink, after the last event the app sent: who
/// waits for what it hands over learns that nothing more comes.
#[test]
fn a_sink_is_dropped_after_the_last_event_of_an_app_that_went() {
    let agent = ScriptedAgent::start(
        &["window.list"],
        Box::new(|_, _| Reply::ResultThenLines {
            result: json!({ "windows": ["w1"] }),
            lines: vec![frame(1, 0), frame(2, 0)],
            then: AfterLines::Close,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let (mut session, frames) = frames_of(&agent);
    session.windows().expect("the answer before the close");
    assert_eq!(until_dropped(&frames), [1, 2]);
    assert!(!session.is_connected());
}

/// A trace is made of the events of its recording, so a session whose sink takes them refuses to
/// record one, before it makes a file or asks the app for anything.
#[test]
fn a_session_with_a_sink_records_no_trace() {
    let agent = ScriptedAgent::start(&["window.list"], Box::new(|_, _| Reply::Close))
        .expect("the stand-in binds its endpoint");
    let (mut session, _frames) = frames_of(&agent);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = root.path().join("trace");
    let refused = session.start_trace(TraceOptions::new(&dir));
    assert!(
        matches!(refused, Err(Error::InvalidArgument { .. })),
        "{refused:?}"
    );
    assert!(!dir.exists());
    assert!(session.is_connected(), "the app was asked for nothing");
}

/// A line that cannot be read may have been an event, so a session with a sink ends there at once,
/// with the reason, and the sink has the events before it alone. One without a sink fails the call
/// that meets the line.
#[test]
fn a_line_that_cannot_be_read_ends_a_session_with_a_sink() {
    let agent = || {
        ScriptedAgent::start(
            &["window.list"],
            Box::new(|_, _| Reply::ResultThenLines {
                result: json!({ "windows": ["w1"] }),
                lines: vec![
                    frame(1, 0),
                    json!({ "event": "window.of_a_newer_app", "params": {} }),
                    frame(2, 0),
                ],
                then: AfterLines::Serve,
            }),
        )
        .expect("the stand-in binds its endpoint")
    };
    let heard = agent();
    let (mut session, frames) = frames_of(&heard);
    session.windows().expect("the answer before the events");
    assert_eq!(
        until_dropped(&frames),
        [1],
        "the sink is dropped while the app still serves"
    );
    let ended = session.ended().map(|why| why.to_string());
    assert!(
        ended
            .as_ref()
            .is_some_and(|why| why.contains("not one of the protocol's")),
        "{ended:?}"
    );

    let unheard = agent();
    let mut session = attach(&unheard);
    session.windows().expect("the answer before the events");
    let met = session.windows();
    assert!(matches!(met, Err(Error::Protocol { .. })), "{met:?}");

    // Met between two calls, it is one event lost: a trace made of them says where it has a hole.
    let read_between = agent();
    let mut session = attach(&read_between);
    session.windows().expect("the answer before the events");
    let (mut heard, mut lost) = (0, 0);
    let until = std::time::Instant::now() + WAIT;
    while heard < 2 && std::time::Instant::now() < until {
        assert!(session.is_connected(), "the app still serves");
        let (events, dropped) = session.take_events();
        heard += events.len();
        lost += dropped;
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!((heard, lost), (2, 1));
}

/// Once anybody hears that the conversation is over, a call is refused as not sent, and never
/// reported as one that may have run: here while the thread still drops the sink, which is how a
/// recording learns of it.
#[test]
fn a_call_after_the_end_was_not_sent() {
    /// Says that it is being dropped, and holds the thread there until it is let go.
    struct Dropping(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl Drop for Dropping {
        fn drop(&mut self) {
            let _ = self.0.send(());
            let _ = self.1.recv_timeout(WAIT);
        }
    }

    let agent = ScriptedAgent::start(
        &["window.list", "perf.start"],
        Box::new(|_, _| Reply::ResultThenClose(json!({ "windows": ["w1"] }))),
    )
    .expect("the stand-in binds its endpoint");
    let (dropping, dropped) = mpsc::channel();
    let (go_on, held) = mpsc::channel();
    let guard = Dropping(dropping, held);
    let mut session = Driver::observe_events(&agent.endpoint(), agent.token(), WAIT, move |_| {
        let _ = &guard;
    })
    .expect("the driver attaches");
    session.windows().expect("the answer before the close");
    dropped
        .recv_timeout(WAIT)
        .expect("the sink is dropped at the end");
    let refused = session.call_value("perf.start", json!({ "window": "w1" }));
    drop(go_on);
    assert!(
        matches!(&refused, Err(Error::Gone { effect: None, message, .. })
            if message == "the app closed the connection"),
        "{refused:?}"
    );
}

/// The end of a session waits for the event its sink holds and for none behind it, though all of
/// them were read at once.
#[test]
fn a_session_that_ends_leaves_the_events_not_yet_handed_over() {
    let (endpoint, app) = answering(|id| {
        let mut lines = vec![windows(id)];
        lines.extend((1..=64).map(|number| frame(number, 0)));
        joined(&lines)
    });
    let (holding, held) = mpsc::channel();
    let (go_on, blocked) = mpsc::channel::<()>();
    let (sent, frames) = mpsc::channel();
    let mut session = Driver::observe_events(&endpoint, TOKEN, WAIT, move |event| {
        if let Event::WindowFrame(frame) = event {
            let _ = holding.send(());
            let _ = blocked.recv();
            let _ = sent.send(frame.frame);
        }
    })
    .expect("the driver attaches");
    session.windows().expect("the answer before the events");
    held.recv_timeout(WAIT).expect("the sink holds the first");
    let leaving = std::thread::spawn(move || drop(session));
    // Long enough for the drop to begin, which nothing outside it can see.
    std::thread::sleep(Duration::from_millis(300));
    assert!(!leaving.is_finished(), "the sink still holds an event");
    drop(go_on);
    leaving.join().expect("the session ends");
    assert_eq!(until_dropped(&frames), [1]);
    app.join().expect("the app sees the driver leave");
}

/// An endpoint that takes a connection and closes it at the hello is one whose app has not bound its
/// socket yet (`adb` answers for it), is being replaced, or has no room: it is met again until the
/// wait is over, and then the reason is told. An answer that refuses the client is final.
#[test]
fn an_endpoint_that_closes_at_the_hello_is_met_again() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("the port's address");
    let app = std::thread::spawn(move || {
        for _ in 0..2 {
            drop(listener.accept().expect("a client"));
        }
        let (stream, _) = listener.accept().expect("a client");
        let mut lines = BufReader::new(stream.try_clone().expect("a second handle"));
        lines
            .read_line(&mut String::new())
            .expect("the client's hello");
        writeln!(&stream, "{}", greeting()).expect("the hello's answer");
        // From here on nobody is greeted.
        listener
    });
    let endpoint = Endpoint::Forwarded(address);
    let session = Driver::attach(&endpoint, TOKEN, WAIT);
    assert!(session.is_ok(), "{session:?}");

    let listener = app.join().expect("the stand-in app");
    let closing = std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            let mut hello = String::new();
            if BufReader::new(stream)
                .read_line(&mut hello)
                .is_ok_and(|read| read == 0)
            {
                break;
            }
        }
    });
    let waited = Duration::from_millis(700);
    let began = std::time::Instant::now();
    let refused = Driver::attach(&endpoint, TOKEN, waited);
    assert!(
        began.elapsed() >= waited,
        "gave up after {:?}",
        began.elapsed()
    );
    assert!(
        matches!(&refused, Err(Error::Protocol { message }) if message.contains("at the hello")),
        "{refused:?}"
    );
    drop(TcpStream::connect(address));
    closing.join().expect("the endpoint that greets nobody");

    let agent = ScriptedAgent::start_refusing(ErrorObject::new(
        ErrorCode::NotDriver,
        "another client drives the app",
    ))
    .expect("the stand-in binds its endpoint");
    let refused = Driver::attach(&agent.endpoint(), agent.token(), WAIT);
    assert!(
        matches!(refused, Err(Error::NotDriver { .. })),
        "{refused:?}"
    );
}

/// An endpoint that takes the hello and says nothing costs the caller's wait and no more than the
/// two seconds the last hello has, not the ten one may take where the wait is long.
#[test]
fn a_silent_endpoint_costs_the_wait_asked_for() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let endpoint = Endpoint::Forwarded(listener.local_addr().expect("the port's address"));
    let began = std::time::Instant::now();
    let refused = Driver::attach(&endpoint, TOKEN, Duration::from_millis(100));
    let took = began.elapsed();
    assert!(
        matches!(&refused, Err(Error::Protocol { message })
            if message == "the app did not answer the hello"),
        "{refused:?}"
    );
    assert!(
        (Duration::from_secs(2)..Duration::from_secs(8)).contains(&took),
        "{took:?}"
    );
}

/// The run that started an app serves `app.reload` at an endpoint of its own, and a build takes
/// longer than an app's agent may take to answer; an app's agent does not serve it.
#[test]
fn a_call_the_run_serves_waits_for_its_build() {
    let run = ScriptedAgent::start(
        &["app.reload"],
        Box::new(|_, _| {
            // Past the time an app's agent has for an answer.
            std::thread::sleep(Duration::from_millis(6_500));
            Reply::Result(json!({
                "outcome": { "failed": { "diagnostics": [], "omitted": 0 } }, "elapsed_ms": 6500,
            }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let answer = attach(&run)
        .call_value("app.reload", json!({}))
        .expect("the run answers once it has built");
    assert_eq!(answer["elapsed_ms"], 6500, "{answer}");

    let app = ScriptedAgent::start(&["window.list"], Box::new(|_, _| Reply::Close))
        .expect("the stand-in binds its endpoint");
    let refused = attach(&app).call_value("app.reload", json!({}));
    assert!(
        matches!(refused, Err(Error::NotSupported { .. })),
        "{refused:?}"
    );
}

/// A forwarded connection ends for the app when its driver leaves, though a program started
/// meanwhile still runs: a socket handle it inherited would keep the conversation open
/// (rust-lang/rust#70719).
#[test]
fn a_forwarded_connection_ends_with_its_driver_while_a_child_runs() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("the port's address");
    let app = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a client");
        stream.set_read_timeout(Some(WAIT)).expect("a read timeout");
        let mut lines = BufReader::new(stream.try_clone().expect("a second handle"));
        let mut hello = String::new();
        lines.read_line(&mut hello).expect("a hello");
        writeln!(&stream, "{}", greeting()).expect("the hello's answer");
        let mut rest = Vec::new();
        lines.read_to_end(&mut rest).map(|_| rest.len())
    });
    let driver =
        Driver::attach(&Endpoint::Forwarded(address), TOKEN, WAIT).expect("the driver attaches");
    let (program, argument) = if cfg!(windows) {
        ("findstr", Some("^"))
    } else {
        ("cat", None)
    };
    let mut child = Command::new(program)
        .args(argument)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("a program that runs until its input ends");

    drop(driver);
    let heard = app.join().expect("the stand-in app");
    drop(child.stdin.take());
    let _ = child.wait();
    assert_eq!(
        heard.map_err(|error| error.kind()),
        Ok(0),
        "the app reads the end of the conversation"
    );
}
