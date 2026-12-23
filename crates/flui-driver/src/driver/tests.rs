//! The driver's own reads of [`Method::repeats`] (ADR-0421 §4): each of its paths to the app's
//! agent hands its call's `repeats` to the transport, which a call left unanswered is reported by.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::error::Retry;
use flui_protocol::method::{self, Method as _};
use flui_protocol::session::{Capabilities, Epoch, HelloReply, Isolation, RunTag};
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::json;

use super::Driver;
use crate::connection::{Call, Reply, Transport, unanswered};
use crate::error::{Error, Result};

/// The calls a [`Silent`] transport was sent: each one's method and whether it repeats.
type Sent = Arc<CrossThreadMutex<Vec<(&'static str, bool)>>>;

/// A transport whose agent serves `methods` and answers no call: each call fails as one whose
/// budget ran out, by the `repeats` it was sent with.
struct Silent {
    sent: Sent,
}

impl Transport for Silent {
    fn call(&mut self, call: Call) -> Result<Reply> {
        self.sent.lock().push((call.method, call.repeats));
        Err(unanswered(&call))
    }

    fn ended(&mut self) -> Option<String> {
        None
    }

    fn take_events(&mut self) -> (Vec<flui_protocol::events::Event>, u64) {
        (Vec::new(), 0)
    }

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
    let hello = HelloReply::new(PROTOCOL_VERSION, epoch, RunTag::FIRST).capabilities(capabilities);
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
    let window = flui_protocol::tree::WindowId::from_u64(1).expect("a window handle");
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
        *sent.lock(),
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
