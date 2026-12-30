//! A window's emulated preferences over the driver (ADR-0605): the audit it composes for a caller of
//! any method by name, what it gives back once its caller stops waiting, and a replay.

use std::sync::mpsc;
use std::time::Duration;

use flui_driver::protocol::audit::{AuditParams, AuditReport, AuditRule};
use flui_driver::protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_driver::protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_driver::protocol::input_recording::Brightness;
use flui_driver::protocol::method::{
    AuditScreen, EmulationSetPreferences, WaitSettled, WindowEnvironment,
};
use flui_driver::protocol::session::WindowParams;
use flui_driver::protocol::wait::{SettledParams, WaitEnd, WaitOutcome};
use flui_driver::rows::unmet;
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::trace::{self, Trace, TraceOptions};
use flui_driver::{Driver, Interrupt, Launch};
use flui_view::prelude::*;
use flui_widgets::prelude::Alignment;
use flui_widgets::{Align, SizedBox, Text};
use serde_json::{Value, json};

use crate::trace::{record, rewrite, trace_dir};

/// A line of text whose box has room for it at once and a half its size, and none at twice.
#[derive(Clone, StatelessView)]
struct Line;

impl StatelessView for Line {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Align::new(Alignment::TOP_LEFT).child(SizedBox::new(300.0, 25.0).child(Text::new("Save")))
    }
}

fn line() -> Driver {
    Driver::launch(Launch::headless(|| Line).name("line")).expect("the headless app starts")
}

/// `emulated`, as the application answers that it stands.
fn stands(driver: &mut Driver) -> Option<EmulatedPreferences> {
    let window = driver.main_window().expect("its window").id();
    let environment = driver.call::<WindowEnvironment>(WindowParams::new(window));
    environment.expect("the window's environment").emulated
}

/// `flui drive` and `flui mcp` call a method by its name: the audit runs over the window the call
/// names, says what broke and from which scale, and leaves the window emulating what it did. A call
/// that names no window the app has sets nothing in the one it has.
#[test]
fn an_audit_of_larger_text_is_a_method_of_the_driver() {
    let mut driver = line();
    let window = driver.main_window().expect("its window").id();
    let dark = EmulatedPreferences::new().brightness(Brightness::Dark);
    driver
        .call::<EmulationSetPreferences>(EmulationParams::new(window, dark))
        .expect("the window is dark");

    let report = driver
        .call_value("audit.text_scale", json!({ "window": window }))
        .expect("the audit runs");
    assert_eq!(report["verdict"], "fail", "{report}");
    let findings = report["findings"].as_array().expect("its findings");
    assert_eq!(findings.len(), 1, "{report}");
    assert_eq!(findings[0]["text_scale"], 2.0, "{report}");
    let why = unmet("audit.text_scale", &report);
    assert_eq!(why.as_deref(), Some("the audit found 1 defect(s)"));
    assert_eq!(stands(&mut driver), Some(dark));

    let other = json!({ "window": "w99" });
    let refused = driver.call_value("audit.text_scale", other);
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(stands(&mut driver), Some(dark));
    let own = driver.call_value("audit.text_scale", json!({ "window": window }));
    assert!(own.is_ok(), "the window is driven after it: {own:?}");
}

/// Whoever asked stops waiting while the window settles at the first scale: no scale after it is set,
/// and what the window emulated before is set again all the same.
#[test]
fn an_audit_its_caller_leaves_gives_back_what_it_found() {
    let mut environment = {
        let mut driver = line();
        let window = driver.main_window().expect("its window").id();
        (driver.call_value("window.environment", json!({ "window": window })))
            .expect("the window's environment")
    };
    environment["emulated"] = json!({ "brightness": "dark" });
    let (sets, set) = mpsc::channel();
    let (begins, begun) = mpsc::channel();
    let script = move |method: &str, params: &Value| match method {
        "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
        "window.environment" => Reply::Result(environment.clone()),
        "emulation.set_preferences" => {
            let _ = sets.send(params["preferences"].clone());
            Reply::Result(environment.clone())
        }
        _ => {
            let _ = begins.send(method.to_owned());
            let mut let_go = ErrorObject::new(ErrorCode::Timeout, "let go");
            let_go.retry = Retry::Soon;
            Reply::ErrorOnceWithdrawn(let_go)
        }
    };
    let methods = [
        "window.list",
        "window.environment",
        "emulation.set_preferences",
        "wait.until",
        "wait.settled",
        "audit.screen",
    ];
    let agent = ScriptedAgent::start(&methods, Box::new(script)).expect("the agent starts");
    let mut driver =
        Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10)).expect("attach");

    let interrupt = Interrupt::new();
    let raised = interrupt.clone();
    let waited = std::thread::spawn(move || {
        let method = begun.recv().expect("the audit waits for the window");
        raised.raise();
        method
    });
    let audited = driver.interruptible(&interrupt, |driver| {
        driver.call_value("audit.text_scale", json!({ "window": "w1" }))
    });
    let failed = audited.expect_err("nobody waits for the audit");
    assert!(
        waited.join().expect("it raises").starts_with("wait."),
        "{failed}"
    );
    assert_eq!(
        set.try_iter().collect::<Vec<_>>(),
        [
            json!({ "text_scale": 1.0, "brightness": "dark" }),
            json!({ "brightness": "dark" }),
        ],
        "{failed}"
    );
}

/// Whoever asked stops waiting once every scale is judged, while the window comes back to its own frame:
/// the report is whole and is answered.
#[test]
fn an_audit_its_caller_leaves_at_its_end_is_answered() {
    let environment = {
        let mut driver = line();
        let window = driver.main_window().expect("its window").id();
        (driver.call_value("window.environment", json!({ "window": window })))
            .expect("the window's environment")
    };
    let mut settled = WaitOutcome::default();
    settled.end = WaitEnd::Satisfied;
    let settled = serde_json::to_value(settled).expect("it is written");
    let sound = AuditReport::new(AuditRule::LAYOUT.to_vec(), Vec::new());
    let sound = serde_json::to_value(sound.text_scale(Some(TextScale::DOUBLE)));
    let sound = sound.expect("it is written");
    let (begins, begun) = mpsc::channel();
    let mut sets = 0;
    let script = move |method: &str, _: &Value| match method {
        "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
        "window.environment" => Reply::Result(environment.clone()),
        "emulation.set_preferences" => {
            sets += 1;
            Reply::Result(environment.clone())
        }
        "audit.screen" => Reply::Result(sound.clone()),
        _ if sets < 2 => Reply::Result(settled.clone()),
        _ => {
            let _ = begins.send(());
            let mut let_go = ErrorObject::new(ErrorCode::Timeout, "let go");
            let_go.retry = Retry::Soon;
            Reply::ErrorOnceWithdrawn(let_go)
        }
    };
    let methods = [
        "window.list",
        "window.environment",
        "emulation.set_preferences",
        "wait.until",
        "audit.screen",
    ];
    let agent = ScriptedAgent::start(&methods, Box::new(script)).expect("the agent starts");
    let mut driver =
        Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10)).expect("attach");

    let interrupt = Interrupt::new();
    let raised = interrupt.clone();
    let waited = std::thread::spawn(move || {
        begun.recv().expect("the audit waits for the last frame");
        raised.raise();
    });
    let audited = driver.interruptible(&interrupt, |driver| {
        driver.call_value(
            "audit.text_scale",
            json!({ "window": "w1", "scales": [2.0] }),
        )
    });
    let report = audited.expect("every scale was judged");
    assert_eq!(report["verdict"], "pass", "{report}");
    waited.join().expect("it raises");
}

/// A trace keeps the set among its commands, so its replay finds the text as large as the
/// recording did, and as authored where the trace names another scale.
#[test]
fn a_replay_emulates_what_its_recording_names() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "emulated");
    record(&mut line(), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        let large = EmulatedPreferences::new().text_scale(TextScale::DOUBLE);
        driver.call::<EmulationSetPreferences>(EmulationParams::new(window, large))?;
        driver.call::<WaitSettled>(SettledParams::new(window))?;
        let mut params = AuditParams::new(window);
        params.rules = vec![AuditRule::TextCut, AuditRule::ContentOverflow];
        let audited = driver.call::<AuditScreen>(params)?;
        assert_eq!(
            audited.findings.len(),
            1,
            "the text has no room: {audited:?}"
        );
        Ok(())
    });
    let replayed = || {
        let trace = Trace::open(&dir).expect("it reads");
        trace::replay(&trace, &mut line()).expect("the replay runs")
    };
    let report = replayed();
    assert!(report.matched(), "{report:?}");

    // The same trace, its set and the answer to it at the scale 1: what is found after it is
    // not what the trace says.
    let mut other = line();
    let window = other.main_window().expect("its window").id();
    let authored = json!({ "text_scale": 1.0 });
    let set = json!({ "window": window, "preferences": authored });
    let mut answer = (other.call_value("emulation.set_preferences", set)).expect("it is answered");
    let mut edited = 0;
    rewrite(&dir, |row| {
        if row.pointer("/command/method") == Some(&json!("emulation.set_preferences")) {
            row["command"]["params"]["preferences"] = authored.clone();
            edited += 1;
        }
        if let Some(ok) = row.pointer_mut("/result/ok")
            && ok.get("emulated").is_some()
        {
            answer["window"] = ok["window"].clone();
            *ok = answer.clone();
            edited += 1;
        }
    });
    assert_eq!(edited, 2, "the trace holds the set and its answer");
    let diverged = replayed().divergence.expect("the text has its room");
    assert_eq!(diverged.method, "audit.screen", "{diverged:?}");
}
