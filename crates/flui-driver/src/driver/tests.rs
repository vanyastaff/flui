//! What the driver makes of what its transport answers: each of its paths to the app's agent hands its
//! call's [`Method::repeats`] on (ADR-0421 §4), which a call left unanswered is reported by, and an app
//! that is shutting down is told by how it went.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::error::Retry;
use flui_protocol::method::{self, Method as _};
use flui_protocol::session::{Capabilities, Epoch, HelloReply, Isolation};
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::{Value, json};

use super::Driver;
use crate::connection::{Call, Reply, Transport, unanswered};
use crate::error::{Error, Result};
use crate::launch::AppProcess;

/// The calls a [`Silent`] transport was sent.
type Sent = Arc<CrossThreadMutex<Vec<Call>>>;

/// A transport whose agent serves `methods` and answers no call: each call fails as one whose
/// budget ran out, by the `repeats` it was sent with.
struct Silent {
    sent: Sent,
}

impl Transport for Silent {
    fn call(&mut self, call: Call) -> Result<Reply> {
        let answer = Err(unanswered(&call));
        self.sent.lock().push(call);
        answer
    }

    fn ended(&mut self) -> Option<String> {
        None
    }

    fn take_events(&mut self) -> (Vec<flui_protocol::events::Event>, u64) {
        (Vec::new(), 0)
    }

    fn keep_events_at_most(&mut self, _room: usize) {}

    fn clock(&self) -> Duration {
        Duration::ZERO
    }
}

/// A driver over a [`Silent`] agent that serves `methods`, and what it is sent.
fn silent(methods: &[&str]) -> (Driver, Sent) {
    let mut capabilities = Capabilities::default();
    capabilities.methods = methods.iter().map(|method| (*method).to_owned()).collect();
    let sent = Sent::default();
    let epoch = "0000001".parse::<Epoch>().expect("an epoch");
    let hello = HelloReply::new(PROTOCOL_VERSION, epoch).capabilities(capabilities);
    let transport = Silent {
        sent: Arc::clone(&sent),
    };
    let driver = Driver::new(
        Box::new(transport),
        hello,
        None,
        Isolation::InProcess,
        Duration::from_millis(5),
    );
    (driver, sent)
}

/// What a call left unanswered says: whether it may have run, and its retry.
fn unanswered_as<T: std::fmt::Debug>(outcome: Result<T>) -> (bool, Retry) {
    match outcome {
        Err(error @ Error::Timeout { retry, .. }) => (error.may_have_run(), retry),
        other => panic!("an unanswered call times out: {other:?}"),
    }
}

/// A call through each of the driver's paths that its agent leaves unanswered is asked again
/// (`soon`, nothing run) exactly when it repeats, and otherwise may have run and is not: the
/// untyped `call_value` and the typed `call` read the row from the parameters, the driver's own
/// typed calls (`windows`) read `M::repeats`, and a gesture the agent serves is an act.
/// Fails if any of them hands the transport another `repeats` than its row's.
#[test]
fn a_call_the_agent_leaves_unanswered_is_asked_again_only_when_it_repeats() {
    let (mut driver, sent) = silent(&[
        method::WindowList::NAME,
        method::WindowSnapshot::NAME,
        method::PerfStart::NAME,
        method::ElementTap::NAME,
    ]);
    let window = flui_protocol::tree::WindowId::nth(1).expect("a window handle");
    let again = (false, Retry::Soon);
    let ran = (true, Retry::Never);

    let read = driver.call_value(method::WindowSnapshot::NAME, json!({ "window": window }));
    assert_eq!(unanswered_as(read), again, "an untyped read");
    let start = driver.call_value(method::PerfStart::NAME, json!({ "window": window }));
    assert_eq!(unanswered_as(start), ran, "an untyped start");

    let read = driver.call::<method::WindowSnapshot>(
        serde_json::from_value(json!({ "window": window })).expect("a snapshot's parameters"),
    );
    assert_eq!(unanswered_as(read), again, "a typed read");
    let start = driver.call::<method::PerfStart>(
        serde_json::from_value(json!({ "window": window })).expect("a span's parameters"),
    );
    assert_eq!(unanswered_as(start), ran, "a typed start");

    assert_eq!(
        unanswered_as(driver.windows()),
        again,
        "the driver's own read"
    );

    let tap = driver.call_value(
        method::ElementTap::NAME,
        json!({ "target": { "locator": { "identifier": "go" } } }),
    );
    assert_eq!(unanswered_as(tap), ran, "a gesture the agent serves");

    assert_eq!(
        sent.lock()
            .iter()
            .map(|call| (call.method, call.repeats))
            .collect::<Vec<_>>(),
        [
            (method::WindowSnapshot::NAME, true),
            (method::PerfStart::NAME, false),
            (method::WindowSnapshot::NAME, true),
            (method::PerfStart::NAME, false),
            (method::WindowList::NAME, true),
            (method::ElementTap::NAME, false),
        ],
        "each call is sent once, with its row's `repeats`"
    );
}

/// A call the run of the app holds is waited for as long as a build takes, and an exploration for as long
/// again as its client has it look and shorten: the run answers within that.
#[test]
fn an_exploration_is_waited_for_as_long_as_it_takes() {
    let (mut driver, sent) = silent(&[
        method::AppReload::NAME,
        method::AppExplore::NAME,
        method::AppCheck::NAME,
    ]);
    for (method, params) in [
        (method::AppReload::NAME, json!({})),
        (method::AppExplore::NAME, json!({})),
        (method::AppExplore::NAME, Value::Null),
        (method::AppExplore::NAME, json!({ "seconds": 600 })),
        (method::AppCheck::NAME, json!({})),
        (method::AppCheck::NAME, Value::Null),
        (method::AppCheck::NAME, json!({ "seconds": 45 })),
    ] {
        let _ = unanswered_as(driver.call_value(method, params));
    }
    let build = Duration::from_mins(10) + Duration::from_millis(5);
    let waited: Vec<_> = sent
        .lock()
        .iter()
        .map(|call| call.budget.checked_sub(build))
        .collect();
    assert_eq!(
        waited,
        [0, 30 + 60, 30 + 60, 600 + 60, 60 + 100, 60 + 100, 90 + 100]
            .map(|seconds| Some(Duration::from_secs(seconds))),
        "past the build"
    );
}

/// An app that goes: it answers that it is shutting down until it has been asked `left` more times, and is
/// then gone with `exit`.
struct Going {
    left: u32,
    exit: Option<i32>,
}

impl Transport for Going {
    fn call(&mut self, _call: Call) -> Result<Reply> {
        if self.left == 0 {
            return Err(Error::process_gone("it went", None));
        }
        self.left -= 1;
        Err(Error::ShuttingDown {
            message: "the app is ending".to_owned(),
            retry: Retry::Never,
        })
    }

    fn ended(&mut self) -> Option<String> {
        (self.left == 0).then(|| "it went".to_owned())
    }

    fn exit_code(&self) -> Option<i32> {
        self.exit
    }

    fn take_events(&mut self) -> (Vec<flui_protocol::events::Event>, u64) {
        (Vec::new(), 0)
    }

    fn keep_events_at_most(&mut self, _room: usize) {}

    fn clock(&self) -> Duration {
        Duration::ZERO
    }
}

/// What a driver answers that waits for an app to settle which goes as [`Going`] does; `process` is the app's,
/// where the driver started it.
fn settled(going: Going, process: Option<AppProcess>) -> Result<()> {
    let epoch = "0000001".parse::<Epoch>().expect("an epoch");
    let mut capabilities = Capabilities::default();
    capabilities.methods = vec![method::WindowList::NAME.to_owned()];
    let hello = HelloReply::new(PROTOCOL_VERSION, epoch).capabilities(capabilities);
    let budget = Duration::from_millis(300);
    let going = Box::new(going);
    Driver::new(going, hello, process, Isolation::InProcess, budget).settle(Duration::ZERO)
}

/// An app that says it is shutting down is waited for until it is gone, and how it went is told: a panic of
/// its last turns is not taken for an app that left. One that does not go, or of which nobody can say how it
/// went, is still told as shutting down.
#[test]
fn an_app_that_is_going_is_told_by_how_it_went() {
    for exit in [101, 0] {
        let gone = settled(
            Going {
                left: 3,
                exit: Some(exit),
            },
            None,
        );
        assert!(
            matches!(gone, Err(Error::Gone { exit: Some(code), .. }) if code == exit),
            "{gone:?}"
        );
    }
    for (left, exit) in [(u32::MAX, Some(101)), (3, None)] {
        let going = settled(Going { left, exit }, None);
        assert!(
            matches!(going, Err(Error::ShuttingDown { .. })),
            "{going:?}"
        );
    }
}

/// A process the driver started tells how it went once it has ended, however long after its connection, and
/// one that is not through by then is still going, not gone without a word.
#[cfg(unix)]
#[test]
fn a_process_that_closes_its_connection_first_is_waited_for() {
    let run = |does: &str| {
        let mut shell = std::process::Command::new("/bin/sh");
        shell.args(["-c", does]);
        let process = AppProcess::spawn(shell, None).expect("a shell starts");
        let going = Going {
            left: 1,
            exit: None,
        };
        settled(going, Some(process))
    };
    let gone = run("exit 3");
    assert!(
        matches!(gone, Err(Error::Gone { exit: Some(3), .. })),
        "{gone:?}"
    );
    let killed = run("kill -9 $$");
    assert!(
        matches!(killed, Err(Error::Gone { exit: None, .. })),
        "{killed:?}"
    );
    let going = run("sleep 60");
    assert!(
        matches!(going, Err(Error::ShuttingDown { .. })),
        "{going:?}"
    );
}
