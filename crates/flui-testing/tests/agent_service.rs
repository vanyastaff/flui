//! The driver agent served in process (ADR-0288): each service is a run of its own.

use std::collections::BTreeSet;
use std::time::Duration;

use flui_protocol::envelope::ServerLine;
use flui_protocol::session::{AppDescription, Epoch};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_testing::agent_service::HeadlessAgentService;
use serde_json::{Value, json};
use web_time::Instant;

const TOKEN: &str = "a-token-long-enough-for-the-launch-0123456789";

/// The epoch a new service names in its hello, twice, on two connections.
fn epochs_of_a_service() -> [Epoch; 2] {
    let service = HeadlessAgentService::new(
        TOKEN,
        AppDescription::new("counter", "headless"),
        Duration::from_secs(5),
    );
    let now = Instant::now();
    let epoch = || {
        let mut conversation = service.connect(now).expect("room for a conversation");
        let hello = json!({ "hello": {
            "token": TOKEN,
            "protocol": PROTOCOL_VERSION.to_string(),
            "role": "observer",
        } });
        conversation.receive(format!("{hello}\n").as_bytes(), now);
        conversation.poll(now);
        let answer = conversation.transmit().expect("the hello is answered");
        let [line, _] = answer.into_runs();
        match serde_json::from_slice::<ServerLine<Value>>(&line).expect("a line") {
            ServerLine::Hello { hello } => hello.epoch,
            other => panic!("not a hello: {other:?}"),
        }
    };
    [epoch(), epoch()]
}

/// A handle one headless service gave is told apart from the next's: no two services of a
/// process share an epoch, and every connection to one is told the same. Fails if the epoch is a
/// constant, or drawn for each connection.
#[test]
fn each_headless_service_is_a_run_of_its_own() {
    let mut epochs = BTreeSet::new();
    for _ in 0..3 {
        let [first, second] = epochs_of_a_service();
        assert_eq!(first, second, "one service, two runs");
        assert!(
            epochs.insert(first.to_string()),
            "{first} names another service of {epochs:?}"
        );
    }
}

/// The kit mounts a view, not an application with an `AppConfig`: its service answers what it is
/// a build of, and claims no configuration (ADR-0403 §6).
#[test]
fn the_headless_service_claims_no_configuration() {
    let service = HeadlessAgentService::new(
        TOKEN,
        AppDescription::new("counter", "headless"),
        Duration::from_secs(5),
    );
    let now = Instant::now();
    let mut conversation = service.connect(now).expect("room for a conversation");
    let hello = json!({ "hello": {
        "token": TOKEN,
        "protocol": PROTOCOL_VERSION.to_string(),
        "role": "observer",
    } });
    let asked = [
        hello,
        json!({ "id": 1, "method": "app.build", "params": {} }),
        json!({ "id": 2, "method": "app.config", "params": {} }),
    ];
    let mut answers = Vec::new();
    for line in asked {
        conversation.receive(format!("{line}\n").as_bytes(), now);
        conversation.poll(now);
        while let Some(frame) = conversation.transmit() {
            let [line, _] = frame.into_runs();
            answers.push(serde_json::from_slice::<Value>(&line).expect("a line"));
        }
    }
    let [hello, build, config] = answers.as_slice() else {
        panic!("each line has one answer: {answers:?}");
    };
    let methods = hello["hello"]["capabilities"]["methods"]
        .as_array()
        .expect("the hello lists the methods served");
    assert!(!methods.contains(&json!("app.config")), "{methods:?}");
    assert_eq!(build["result"]["name"], "counter", "{build}");
    assert_eq!(config["error"]["code"], "not_supported", "{config}");
}
