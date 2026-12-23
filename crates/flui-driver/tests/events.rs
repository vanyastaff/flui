//! Who hears the events an app sends: a sink on the connection's own thread
//! ([`Driver::observe_events`]). And the other two ends a session speaks to: the run that
//! started an app, and a forwarded port.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use flui_driver::protocol::events::Event;
use flui_driver::protocol::version::PROTOCOL_VERSION;
use flui_driver::testing::{AfterLines, Reply, ScriptedAgent};
use flui_driver::trace::TraceOptions;
use flui_driver::{Driver, Endpoint, Error};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(10);

/// A frame event numbered `number`, padded by `padding` bytes.
fn frame(number: u64, padding: usize) -> Value {
    json!({
        "event": "window.frame",
        "params": {
            "window": "w1", "frame": number, "presented": true, "padding": "x".repeat(padding),
        },
    })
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
    assert_eq!(frames.iter().collect::<Vec<_>>(), [1, 2]);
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
        writeln!(
            &stream,
            "{}",
            json!({ "hello": { "protocol": PROTOCOL_VERSION, "epoch": "0000001", "run_tag": "1" } })
        )
        .expect("the hello's answer");
        let mut rest = Vec::new();
        lines.read_to_end(&mut rest).map(|_| rest.len())
    });
    let driver = Driver::attach(
        &Endpoint::Forwarded(address),
        "0123456789abcdef0123456789abcdef",
        WAIT,
    )
    .expect("the driver attaches");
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
