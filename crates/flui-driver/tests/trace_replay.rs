//! What a replay compares, and what it says of a trace it cannot compare whole.

use flui_driver::protocol::input::InputPath;
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::protocol::inspect::{InspectHandle, InspectParams};
use flui_driver::protocol::method::{
    InspectRenderTree, Method as _, WindowRenderedScreenshot, WindowScreenshot,
};
use flui_driver::testing::ScriptedLane;
use flui_driver::trace::{self, Trace, TraceOptions};
use flui_driver::{Driver, InputPolicy, Isolation, Launch, Locator, TapParams, method};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::{Column, RawButton, Row, Text};
use serde_json::{Value, json};

use crate::scenarios::element_of;
use crate::trace::{count, record, rewrite, stepper, tap_once, trace_dir};
use crate::waits::{holds, is_named};

/// `value` with each node of a render tree it names numbered as another run numbered them.
fn of_another_run(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if let Ok(node) = text.parse::<InspectHandle>()
                && let Some(number) = node.to_string().strip_prefix('r')
            {
                *text = format!("r9{number}");
            }
        }
        serde_json::Value::Array(values) => values.iter_mut().for_each(of_another_run),
        serde_json::Value::Object(fields) => fields.values_mut().for_each(of_another_run),
        _ => {}
    }
}

/// The nodes of an inspected tree are numbered anew in each run: a replay takes one for the other
/// where a tree is read, sends its own where the trace names one, and still sees one answer name a node
/// by the name another gave a different one.
#[test]
fn a_replay_reads_the_nodes_of_an_inspected_tree_as_its_own() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "inspected");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let mut params = InspectParams::new(driver.main_window()?.id());
        let whole = driver.call::<InspectRenderTree>(params.clone())?;
        let last = whole.nodes.iter().last().expect("a node").id.clone();
        params.root = Some(last.clone());
        let part = driver.call::<InspectRenderTree>(params)?;
        assert_eq!(part.nodes.first().map(|node| node.id.clone()), Some(last));
        Ok(())
    });
    rewrite(&dir, of_another_run);
    let replayed = || {
        let trace = Trace::open(&dir).expect("it reads");
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let report = replayed();
    assert!(report.matched(), "{report:?}");

    // The second tree starts at a node the first held somewhere else.
    let mut root = None;
    let mut trees = 0;
    rewrite(&dir, |row| {
        let Some(starts_at) = row.pointer_mut("/result/ok/nodes/0/id") else {
            return;
        };
        trees += 1;
        match root.take() {
            None => root = Some(starts_at.clone()),
            Some(root) => *starts_at = root,
        }
    });
    assert_eq!(trees, 2);
    let divergence = replayed().divergence.expect("it starts at the last node");
    assert_eq!(divergence.at, "/nodes/0/id");
}

/// A replay matches a whole trace only: one cut short, one with a command it holds no answer to
/// and one that holds no command show nothing of what the app did.
#[test]
fn a_trace_cut_short_unanswered_or_empty_never_matches_its_replay() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "whole");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), tap_once);
    let text = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    let lines: Vec<&str> = text.lines().collect();
    let replayed = |lines: &[&str]| {
        std::fs::write(dir.join("trace.jsonl"), lines.join("\n") + "\n").expect("the rows");
        let trace = Trace::open(&dir).expect("it reads");
        let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
        assert_eq!(report.divergence, None, "{report:?}");
        (
            report.matched(),
            report.complete,
            report.unanswered,
            report.replayed,
        )
    };
    let [.., answer, end] = lines[..] else {
        panic!("a trace ends with an answer and its end: {text}");
    };
    assert!(answer.contains("\"result\"") && end.contains("\"end\""));
    let whole = lines.len();
    assert_eq!(replayed(&lines), (true, true, None, 4));
    assert_eq!(
        replayed(&lines[..whole - 1]),
        (false, false, None, 4),
        "every answer matched, and the trace has no end"
    );
    assert_eq!(
        replayed(&lines[..whole - 2]),
        (false, false, Some(4), 4),
        "the last command is sent, its answer compared with nothing"
    );
    assert_eq!(
        replayed(&[&lines[..whole - 2], &[end]].concat()),
        (false, true, Some(4), 4),
        "an end does not make up for an answer"
    );
    assert_eq!(
        replayed(&[lines[0], end]),
        (false, true, None, 0),
        "nothing was replayed"
    );
}

/// A redacted trace does not hold the app's text, so a replay cannot see it change; it says how
/// many texts it passed over, and a trace that keeps text passes over none.
#[test]
fn a_replay_counts_the_texts_it_cannot_compare() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let reads = |driver: &mut Driver| driver.main_window()?.read().map(drop);
    let dir = trace_dir(&root, "redacted");
    let redacted = record(&mut stepper(1), &dir, TraceOptions::new(&dir), reads);
    // The same layout with other texts of the same size: a redacted trace holds neither.
    let mut renamed = Driver::launch(Launch::headless(|| {
        Column::new((
            Text::new("Count: 7"),
            RawButton::new(Text::new("Incremetn"))
                .identifier("increment")
                .on_pressed(|_| {}),
        ))
    }))
    .expect("the headless app starts");
    let report = trace::replay(&redacted, &mut renamed).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
    let names = std::fs::read_to_string(dir.join("trace.jsonl"))
        .expect("the rows")
        .matches(REDACTED)
        .count();
    assert_eq!(report.redacted_texts, names as u64, "{report:?}");
    assert!(names >= 2, "the count and the button's name");

    let dir = trace_dir(&root, "kept");
    let options = TraceOptions::new(&dir).keep_text(true);
    let kept = record(&mut stepper(1), &dir, options, reads);
    let same = trace::replay(&kept, &mut stepper(1)).expect("the replay runs");
    assert!(same.matched(), "{same:?}");
    assert_eq!(same.redacted_texts, 0);
    let report = trace::replay(&kept, &mut renamed).expect("the replay runs");
    assert!(report.divergence.is_some(), "{report:?}");
}

/// The app may show the redaction mark itself, which is a text like any other where text is kept.
#[test]
fn a_mark_the_app_shows_is_compared_when_the_trace_keeps_text() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let showing = |text: &'static str| {
        Driver::launch(Launch::headless(move || Text::new(text))).expect("the headless app starts")
    };
    let dir = trace_dir(&root, "mark");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut showing(REDACTED), &dir, options, |driver| {
        driver.main_window()?.read().map(drop)
    });
    let report = trace::replay(&trace, &mut showing(REDACTED)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
    assert_eq!(report.redacted_texts, 0);
    let report = trace::replay(&trace, &mut showing("?")).expect("the replay runs");
    assert!(report.divergence.is_some(), "{report:?}");

    let dir = trace_dir(&root, "no-mark");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut showing("?"), &dir, options, |driver| {
        driver.main_window()?.read().map(drop)
    });
    let report = trace::replay(&trace, &mut showing(REDACTED)).expect("the replay runs");
    assert!(report.divergence.is_some(), "{report:?}");
}

/// A command that broke in the middle of a trace has no answer; the replay stops there, and says
/// so, whatever came after it.
#[test]
fn a_replay_stops_at_a_command_that_was_never_answered() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "broken");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), tap_once);
    let path = dir.join("trace.jsonl");
    let text = std::fs::read_to_string(&path).expect("the rows");
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with(r#"{"result":{"seq":2,"#))
        .collect();
    assert_eq!(kept.len() + 1, text.lines().count(), "one answer went");
    std::fs::write(&path, kept.join("\n") + "\n").expect("the rows");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.complete && !report.matched(), "{report:?}");
    assert_eq!((report.unanswered, report.replayed), (Some(2), 2));
}

/// A recording and a subscription are named by a number of their window, one of which the trace's
/// own recording took: each stands for the replay's, as a handle does.
#[test]
fn a_replay_sends_its_own_number_of_a_recording_and_a_subscription() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "numbers");
    let trace = record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        let subscribed = driver.call_value(
            "events.subscribe",
            json!({ "events": [{ "event": "window.frame", "window": window }] }),
        )?;
        let recorded = driver.call_value(
            "recording.start",
            json!({ "window": window, "layers": ["input"] }),
        )?;
        driver.call_value("session.holds", json!({}))?;
        driver.call_value(
            "recording.stop",
            json!({ "window": window, "recording": recorded["recording"] }),
        )?;
        driver
            .call_value(
                "events.unsubscribe",
                json!({ "window": window, "subscription": subscribed["subscription"] }),
            )
            .map(drop)
    });
    let numbers: Vec<serde_json::Value> = trace
        .steps()
        .iter()
        .filter_map(|step| step.command.params.get("recording").cloned())
        .collect();
    assert_eq!(
        numbers,
        [json!(3)],
        "the trace's own recording is the first"
    );
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// Two of the driver's own failures are two causes, though neither has a wire code.
#[test]
fn a_replay_tells_the_drivers_own_failures_apart() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let interrupted = || {
        let (lane, _) = ScriptedLane::new(Isolation::Shared);
        stepper(1)
            .with_os_input_lock(root.path().join("os-input.lock"))
            .with_input_policy(InputPolicy::require(InputPath::Os))
            .with_lane(lane.foreign_input_after(1, "a mouse move"))
            .expect("the lane starts")
    };
    let dir = trace_dir(&root, "interrupted");
    let trace = record(
        &mut interrupted(),
        &dir,
        TraceOptions::new(&dir),
        |driver| {
            let tapped = driver
                .main_window()?
                .act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")));
            assert_eq!(tapped.expect_err("the user interrupts it").code(), None);
            Ok(())
        },
    );
    let report = trace::replay(&trace, &mut interrupted()).expect("the replay runs");
    assert!(report.matched(), "{report:?}");

    rewrite(&dir, |row| {
        if let Some(failure) = row.pointer_mut("/result/error/failure") {
            assert_eq!(*failure, "interrupted_by_user");
            *failure = "lane".into();
        }
    });
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut interrupted()).expect("the replay runs");
    let divergence = report.divergence.expect("another failure");
    assert_eq!(
        (&*divergence.at, divergence.expected, divergence.actual),
        ("/error", json!("lane"), json!("interrupted_by_user"))
    );
}

/// How a scripted lane ends a run of input early.
type Ending = fn(ScriptedLane) -> ScriptedLane;

/// The trace names the failure that ended a run however much of it had gone out by then.
#[test]
fn a_trace_names_the_failure_that_ended_a_run_partly_sent() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let runs: [(&str, Ending, &str); 3] = [
        (
            "after-the-move",
            |lane| lane.foreign_input_after(1, "a mouse move"),
            "interrupted_by_user",
        ),
        (
            "after-the-press",
            |lane| lane.foreign_input_after(2, "a mouse move"),
            "interrupted_by_user",
        ),
        (
            "at-the-release",
            |lane| lane.guarded().failing_releases(1),
            "release_failed",
        ),
    ];
    for (name, ends, failure) in runs {
        let (lane, _) = ScriptedLane::new(Isolation::Shared);
        let mut driver = stepper(1)
            .with_os_input_lock(root.path().join("os-input.lock"))
            .with_input_policy(InputPolicy::require(InputPath::Os))
            .with_lane(ends(lane))
            .expect("the lane starts");
        let dir = trace_dir(&root, name);
        let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
            let tapped = driver
                .main_window()?
                .act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")));
            assert!(tapped.is_err(), "{name}: the run ends early");
            Ok(())
        });
        let named: Vec<&str> = trace
            .steps()
            .iter()
            .filter_map(|step| step.result?.error.as_ref()?.failure.as_deref())
            .collect();
        assert_eq!(named, [failure], "{name}");
    }
}

/// What the target answers is reported as the trace would keep it, where a failure was recorded
/// as anywhere else.
#[test]
fn a_replay_of_a_redacted_trace_reports_no_text() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "failed");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        driver.main_window()?.read().map(drop)
    });
    rewrite(&dir, |row| {
        if row.pointer("/result/ok/nodes").is_some() {
            let result = row["result"].as_object_mut().expect("a result");
            result.remove("ok");
            result.insert(
                "error".into(),
                json!({ "code": "busy", "message": REDACTED }),
            );
        }
    });
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    let divergence = report.divergence.expect("the read succeeds now");
    assert_eq!(divergence.expected["error"]["code"], "busy");
    let actual = divergence.actual.to_string();
    assert!(
        actual.contains("nodes") && !actual.contains("Count"),
        "{actual}"
    );
    // A refusal's message can quote the app too.
    let dir = trace_dir(&root, "refused");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        driver.main_window()?.read().map(drop)
    });
    rewrite(&dir, |row| {
        if row["command"]["method"] == "window.snapshot" {
            row["command"]["params"]["window"] = "w99".into();
        }
    });
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    let divergence = report.divergence.expect("there is no such window");
    assert_eq!(divergence.actual["error"]["message"], REDACTED);
}

/// The numbers of a window's recordings and subscriptions come from one count, so a stop of one
/// that started before the trace may name one the replay started: it is not sent.
#[test]
fn a_replay_stops_nothing_the_trace_did_not_start() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "before");
    let mut driver = stepper(1);
    let window = driver.main_window().expect("a window").id();
    let subscribe = json!({ "events": [{ "event": "window.frame", "window": window }] });
    let before = driver
        .call_value("events.subscribe", subscribe.clone())
        .expect("a subscription before the trace");
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
        // The window is named inside the trace too, so its handle is paired.
        driver.main_window()?;
        driver.call_value("events.subscribe", subscribe)?;
        driver.call_value("events.unsubscribe", before)?;
        // What the trace did after the stop is not sent.
        driver.main_window()?.read().map(drop)
    });
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    let refused = report.refused.as_ref();
    let refused = refused.unwrap_or_else(|| panic!("the stop is refused: {report:?}"));
    assert_eq!(refused.method, "events.unsubscribe");
    let before = trace
        .steps()
        .iter()
        .filter(|step| step.command.seq < refused.seq)
        .count();
    assert_eq!(report.replayed, before as u64, "nothing is sent past it");
    assert!(
        refused.reason.contains("no command of the trace started"),
        "{refused:?}"
    );
    assert!(
        !report.matched() && report.divergence.is_none(),
        "{report:?}"
    );
}

/// A stop that failed in the trace names a hold all the same: a number no command of the trace was
/// answered may be one the replay's own start is, so the stop is refused; one that names none is
/// sent, and fails again.
#[test]
fn a_replay_sends_a_failed_stop_only_where_it_names_no_hold() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let replayed = |name: &str, stop: fn(serde_json::Value) -> serde_json::Value| {
        let dir = trace_dir(&root, name);
        let options = TraceOptions::new(&dir).keep_text(true);
        let trace = record(&mut stepper(1), &dir, options, |driver| {
            let window = json!(driver.main_window()?.id());
            let stopped = driver.call_value("events.unsubscribe", stop(window));
            assert!(stopped.is_err(), "{name}: nothing to stop");
            Ok(())
        });
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let unknown = replayed(
        "unknown",
        |window| json!({ "window": window, "subscription": 99 }),
    );
    let refused = unknown.refused.as_ref();
    let refused = refused.unwrap_or_else(|| panic!("the stop is refused: {unknown:?}"));
    assert_eq!(refused.method, "events.unsubscribe");
    let nameless = replayed("nameless", |window| json!({ "window": window }));
    assert!(nameless.matched(), "{nameless:?}");
}

/// A hold the app keeps past its stop shows in `session.holds`; the trace's own recording, which
/// it holds too, does not.
#[test]
fn a_replay_sees_a_hold_the_app_did_not_let_go() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let kept = |name: &str, start: &str, stop: &str| {
        let dir = trace_dir(&root, name);
        record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
            let window = driver.main_window()?.id();
            let started = if start == "perf.start" {
                driver.call_value(start, json!({ "window": window }))?;
                json!({ "window": window })
            } else {
                driver.call_value(
                    start,
                    json!({ "events": [{ "event": "window.frame", "window": window }] }),
                )?
            };
            driver.call_value(stop, started)?;
            driver.call_value("session.holds", json!({})).map(drop)
        });
        // The replay does not send the stop, as an app that lost it would act.
        let path = dir.join("trace.jsonl");
        let text = std::fs::read_to_string(&path).expect("the rows");
        let row = text
            .lines()
            .position(|line| line.contains(stop))
            .expect("the stop");
        let rows: Vec<&str> = text
            .lines()
            .enumerate()
            .filter(|(index, _)| *index != row && *index != row + 1)
            .map(|(_, line)| line)
            .collect();
        std::fs::write(&path, rows.join("\n") + "\n").expect("the rows");
        let trace = Trace::open(&dir).expect("it reads");
        let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
        report
            .divergence
            .unwrap_or_else(|| panic!("{start} is still held"))
    };
    let divergence = kept("subscription", "events.subscribe", "events.unsubscribe");
    assert_eq!(divergence.at, "/windows/0/subscriptions/0");
    assert!(divergence.expected.is_null(), "{divergence:?}");
    assert!(divergence.actual.is_u64(), "{divergence:?}");
    let divergence = kept("span", "perf.start", "perf.stop");
    assert_eq!(divergence.at, "/windows/0/span");
    assert_eq!(
        (divergence.expected, divergence.actual),
        (json!(false), json!(true))
    );
}

/// What a recording starts from is the host's, as `session.capabilities` is: another host has
/// other preferences.
#[test]
fn a_replay_compares_no_environment_a_recording_starts_in() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "environment");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        driver
            .call_value(
                "recording.start",
                json!({ "window": window, "layers": ["input"] }),
            )
            .map(drop)
    });
    rewrite(&dir, |row| {
        if let Some(header) = row.pointer_mut("/result/ok/header") {
            header["preferences"] = json!({ "revision": 7 });
            header["windows"][0]["window"] = 9.into();
        }
    });
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// What the host tells the app of itself is another host's otherwise: the process and the machine of a
/// build, the user's preferences and what the widgets make of them. The platform a window follows
/// decides what its keys do, and a motion policy that changed under the same preference is the
/// application's: both are compared.
#[test]
fn a_replay_compares_no_host_an_app_and_a_window_name() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let replayed_after = |name: &str, change: fn(&mut Value)| {
        let dir = trace_dir(&root, name);
        record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
            driver.app_build()?;
            driver.main_window()?.environment().map(drop)
        });
        let mut changed = 0;
        rewrite(&dir, |row| {
            if let Some(answer) = row.pointer_mut("/result/ok")
                && (answer.get("flui").is_some() || answer.get("brightness").is_some())
            {
                change(answer);
                changed += 1;
            }
        });
        assert_eq!(changed, 2, "both answers are in the trace");
        let trace = Trace::open(&dir).expect("it reads");
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let elsewhere = replayed_after("elsewhere", |answer| {
        if answer.get("flui").is_some() {
            answer["pid"] = 9.into();
            answer["arch"] = "riscv64".into();
            answer["flui"] = "0.0.1".into();
        } else {
            answer["brightness"] = "dark".into();
            answer["locales"] = json!(["ar-EG"]);
            answer["motion_preference"] = "reduce".into();
            answer["motion"] = "reduce".into();
            answer["text_scale"] = 1.5.into();
            answer["text_sizing"] = json!({ "kind": "linear", "factor": 1.5 });
        }
    });
    assert!(elsewhere.matched(), "{elsewhere:?}");
    let differs_at = |name: &str, change: fn(&mut Value)| {
        let report = replayed_after(name, change);
        report.divergence.expect("the change is seen").at
    };
    let platform = differs_at("platform", |answer| {
        if answer.get("brightness").is_some() {
            answer["platform"] = "ios".into();
        }
    });
    assert_eq!(platform, "/platform");
    let motion = differs_at("motion", |answer| {
        if answer.get("brightness").is_some() {
            answer["motion"] = "reduce".into();
        }
    });
    assert_eq!(motion, "/motion");
    let sizing = differs_at("sizing", |answer| {
        if answer.get("brightness").is_some() {
            answer["text_sizing"] = json!({ "kind": "linear", "factor": 2.0 });
        }
    });
    assert_eq!(sizing, "/text_sizing/factor");
}

/// A trace written before the driver named its own failures and redacted every text of today's
/// still matches an app that did not change.
#[test]
fn a_replay_reads_a_trace_of_an_older_driver() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "older");
    let interrupted = || {
        let (lane, _) = ScriptedLane::new(Isolation::Shared);
        stepper(1)
            .with_os_input_lock(root.path().join("os-input.lock"))
            .with_input_policy(InputPolicy::require(InputPath::Os))
            .with_lane(lane.foreign_input_after(1, "a mouse move"))
            .expect("the lane starts")
    };
    record(
        &mut interrupted(),
        &dir,
        TraceOptions::new(&dir),
        |driver| {
            let mut window = driver.main_window()?;
            window.read()?;
            window
                .act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")))
                .expect_err("the user interrupts it");
            Ok(())
        },
    );
    let mut texts = 0;
    rewrite(&dir, |row| {
        if let Some(error) = row.pointer_mut("/result/error") {
            let fields = error.as_object_mut().expect("an error");
            fields.remove("failure").expect("the failure's name");
        }
        if let Some(name) = row.pointer_mut("/result/ok/nodes/1/name") {
            *name = "Count: 0".into();
            texts += 1;
        }
    });
    assert_eq!(texts, 1, "the read names the count");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut interrupted()).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// A call for a capture holds no text, so a redacted trace of one replays, even where the app
/// serves none.
#[test]
fn a_replay_sends_the_captures_of_a_redacted_trace() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "captures");
    let trace = record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        for name in [WindowScreenshot::NAME, WindowRenderedScreenshot::NAME] {
            // Served or not, it is a command of the trace.
            let _ = driver.call_value(name, json!({ "window": window }));
        }
        Ok(())
    });
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// Turns the time and frame of every answer into another run's.
fn another_runs_clock(value: &mut serde_json::Value, shift: u64, changed: &mut u32) {
    match value {
        serde_json::Value::Object(fields) => {
            for (name, value) in fields {
                if ["time_us", "time_ms", "frame"].contains(&name.as_str()) && value.is_number() {
                    *value = shift.into();
                    *changed += 1;
                } else {
                    another_runs_clock(value, shift, changed);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                another_runs_clock(item, shift, changed);
            }
        }
        _ => {}
    }
}

/// When the app took an input and where its animation clock stood are the run's, under whatever
/// name the wire gives them.
#[test]
fn a_replay_compares_no_time_of_the_run() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "times");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        tap_once(driver)?;
        let window = driver.main_window()?.id();
        driver.call_value("input.journal", json!({ "window": window }))?;
        driver
            .call_value("clock.set", json!({ "window": window }))
            .map(drop)
    });
    let mut changed = 0;
    rewrite(&dir, |row| {
        if let Some(answer) = row.pointer_mut("/result/ok") {
            another_runs_clock(answer, 987_654, &mut changed);
        }
    });
    assert!(changed >= 2, "the journal and the clock name their times");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// A perf span measures the run, so its report is never compared; that it stopped is.
#[test]
fn a_replay_compares_no_measure_of_a_perf_span() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "span");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        let asked = json!({ "window": window, "timeline": true });
        driver.call_value("perf.start", asked)?;
        tap_once(driver)?;
        driver.call_value("perf.explain", json!({ "window": window }))?;
        let work = json!({ "window": window, "journal": "work" });
        driver.call_value("perf.read", work)?;
        driver
            .call_value("perf.stop", json!({ "window": window }))
            .map(drop)
    });
    let mut reports = 0;
    rewrite(&dir, |row| {
        if let Some(answer) = row.pointer_mut("/result/ok")
            && answer.get("frame_time").is_some()
        {
            *answer = json!({
                "frames": 90,
                "frame_time": { "count": 90, "p50": 1.0, "p90": 2.0, "p95": 3.0, "p99": 4.0, "max": 5.0 },
                "refresh_period_ms": 8.3,
                "dropped": 7,
                "janky": 3,
                "track_ticks": { "shown": 40, "passed_over": 2 },
                "worst": [{ "frame": 4, "ms": 5.0 }],
            });
            reports += 1;
        }
        if let Some(answer) = row.pointer_mut("/result/ok")
            && let Some(measured) = ["budget_ms", "origin_us"]
                .iter()
                .find(|name| answer.get(name).is_some())
        {
            *answer = json!({ *measured: 1, "frames": [], "of_another_run": true });
            reports += 1;
        }
    });
    assert_eq!(reports, 3, "the span is explained, read and stopped");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// Which lines of the application ran is its build's: a trace keeps no act's trail, and what
/// `app.trail` answered is not compared, so a replay on the next build matches.
#[test]
fn a_replay_compares_no_line_of_the_application_that_ran() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "trail");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        tap_once(driver)?;
        let ran = driver.call_value("app.trail", json!({ "include_framework": true }))?;
        let ran = ran["entries"].as_array().map_or(0, Vec::len);
        assert!(ran > 0, "the tap ran the app's code");
        Ok(())
    });
    let mut readings = 0;
    rewrite(&dir, |row| {
        assert_eq!(row.pointer("/result/ok/trail"), None, "{row}");
        if let Some(entries) = row.pointer_mut("/result/ok/entries") {
            *entries = json!([{ "id": "t900", "kind": "mark", "text": "of another build" }]);
            readings += 1;
        }
    });
    assert_eq!(readings, 1, "the reading is in the trace");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// A span the trace did not start is no span of the replay's: its stop is not sent, and one the
/// app refused in the trace, having none, is.
#[test]
fn a_replay_stops_no_perf_span_the_trace_did_not_start() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let replayed = |name: &str, running: bool| {
        let dir = trace_dir(&root, name);
        let mut driver = stepper(1);
        let window = driver.main_window().expect("a window").id();
        if running {
            driver
                .call_value("perf.start", json!({ "window": window }))
                .expect("a span before the trace");
        }
        let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
            driver.main_window()?;
            let _ = driver.call_value("perf.stop", json!({ "window": window }));
            Ok(())
        });
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let report = replayed("running", true);
    let refused = report.refused.as_ref();
    let refused = refused.unwrap_or_else(|| panic!("the stop is refused: {report:?}"));
    assert_eq!(refused.method, "perf.stop");
    assert!(report.divergence.is_none(), "{report:?}");
    let report = replayed("none", false);
    assert!(report.matched(), "{report:?}");
}

/// A recording, a subscription or a perf span from before the trace changes nothing in the app, so
/// a replay without it matches; a clock another rate runs at changes what the app does, and is a
/// divergence.
#[test]
fn a_replay_compares_a_hold_from_before_the_trace_only_when_it_changes_the_app() {
    let root = tempfile::tempdir().expect("a temporary directory");
    // Each call made before the trace, whose parameters name the window of its own app.
    let replayed = |name: &str, before: &[(&str, serde_json::Value)]| {
        let dir = trace_dir(&root, name);
        let mut driver = stepper(1);
        let window = driver.main_window().expect("a window").id();
        for (method, params) in before {
            let mut params = params.clone();
            match *method {
                "events.subscribe" => params["events"][0]["window"] = json!(window),
                _ => params["window"] = json!(window),
            }
            driver
                .call_value(method, params)
                .unwrap_or_else(|error| panic!("{method} before the trace: {error}"));
        }
        let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
            driver.main_window()?;
            driver.call_value("session.holds", json!({})).map(drop)
        });
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let measures = [
        ("perf.start", json!({})),
        ("recording.start", json!({ "layers": ["input"] })),
        (
            "events.subscribe",
            json!({ "events": [{ "event": "window.frame" }] }),
        ),
    ];
    let report = replayed("measures", &measures);
    assert!(report.matched(), "{report:?}");
    let paused = [("clock.set", json!({ "request": { "rate": 0.0 } }))];
    let report = replayed("paused", &paused);
    let divergence = report.divergence.expect("the paused clock");
    assert_eq!(divergence.method, "session.holds");
    assert_eq!(divergence.at, "/windows/0/clock_rate");
    assert_eq!(divergence.expected, json!(0.0));
}

/// A counter whose button may have an identifier, and which may show a notice before it, so that
/// the button has another handle than in a run without one.
#[derive(Clone, StatefulView)]
struct Noticed {
    notice: bool,
    identified: bool,
}

struct NoticedState(Signal<u32>);

impl StatefulView for Noticed {
    type State = NoticedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NoticedState(ctx.signal(0))
    }
}

impl ViewState<Noticed> for NoticedState {
    fn build(&self, view: &Noticed, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.0;
        let button = RawButton::new(Text::new("Increment"))
            .on_pressed(move |ctx| count.update(ctx, |n| *n += 1));
        let button = if view.identified {
            button.identifier("increment")
        } else {
            button
        };
        let notices: Vec<Text> = view
            .notice
            .then(|| Text::new("A notice"))
            .into_iter()
            .collect();
        let count = Text::new(format!("Count: {}", count.get(ctx)));
        Column::new((count, Row::new((Row::new(notices), button))))
    }
}

/// An element the trace names before any answer does, as one found before the recording began, is
/// found in the replay by the locator beside its handle, for the app may give it another handle by
/// then. One whose locator the trace holds redacted keeps the handle, and the replay says that the
/// app did something else.
#[test]
fn a_replay_finds_an_element_no_answer_named_by_its_locator() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let replayed = |name: &str, identified: bool, keep_text: bool| {
        let app = |notice: bool| {
            let launch = Launch::headless(move || Noticed { notice, identified });
            let mut driver = Driver::launch(launch).expect("the headless app starts");
            let button = element_of(&mut driver, Locator::named("Increment")).expect("one button");
            (driver, button)
        };
        let dir = trace_dir(&root, name);
        let (mut driver, recorded) = app(false);
        let options = TraceOptions::new(&dir).keep_text(keep_text);
        let trace = record(&mut driver, &dir, options, |driver| {
            driver
                .main_window()?
                .act::<method::ElementTap>(TapParams::new(recorded))?;
            holds(driver, is_named(count(), "Count: 1"))
        });
        let (mut driver, now) = app(true);
        assert_ne!(recorded.element, now.element, "the button's handles");
        trace::replay(&trace, &mut driver).expect("the replay runs")
    };
    for (name, identified, keep_text) in [("identified", true, false), ("named", false, true)] {
        let report = replayed(name, identified, keep_text);
        assert!(report.matched(), "{name}: {report:?}");
    }
    let report = replayed("redacted", false, false);
    let divergence = report.divergence.as_ref();
    let divergence = divergence.unwrap_or_else(|| panic!("no count: {report:?}"));
    assert_eq!(divergence.method, "wait.until", "{divergence:?}");
}

/// A hold the trace's app had in a window the replay's has not is reported, for it changes what
/// the app does; a window called on one side alone, which holds nothing, is not.
#[test]
fn a_replay_misses_what_a_window_it_has_not_held() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let replayed = |name: &str, more: &[(&str, serde_json::Value)]| {
        let dir = trace_dir(&root, name);
        record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
            driver.main_window()?;
            driver.call_value("session.holds", json!({})).map(drop)
        });
        let mut answers = 0;
        rewrite(&dir, |row| {
            let windows = row.pointer_mut("/result/ok/windows");
            if let Some(windows) = windows.and_then(serde_json::Value::as_array_mut)
                && let Some(held) = windows.iter().find(|held| held.get("span").is_some())
            {
                let mut other = held.clone();
                other["window"] = json!("w9");
                for (field, value) in more {
                    other[*field] = value.clone();
                }
                windows.push(other);
                answers += 1;
            }
        });
        assert_eq!(answers, 1, "{name}: one answer lists what is held");
        let trace = Trace::open(&dir).expect("it reads");
        trace::replay(&trace, &mut stepper(1)).expect("the replay runs")
    };
    let report = replayed("nothing", &[]);
    assert!(report.matched(), "{report:?}");
    let report = replayed("a-recording", &[("recordings", json!([7]))]);
    assert!(
        report.matched(),
        "no command of the trace began it: {report:?}"
    );
    let report = replayed("a-key", &[("keys", json!(["Shift"]))]);
    let divergence = report.divergence.expect("the key held");
    assert_eq!(
        (&*divergence.method, &*divergence.at),
        ("session.holds", "/windows/1")
    );
}

/// Adds `by` to each number of a published tree in `value`; how many there were.
fn publish_more(value: &mut Value, by: u64) -> usize {
    match value {
        Value::Object(fields) => fields
            .iter_mut()
            .map(|(name, field)| {
                let number = if name == "delta" {
                    vec![field.get("from").cloned(), field.get("to").cloned()]
                } else {
                    Vec::new()
                };
                for (end, number) in ["from", "to"].into_iter().zip(number) {
                    let number = number.and_then(|number| number.as_u64());
                    field[end] = json!(number.expect("a delta's revision") + by);
                }
                let ends = if name == "delta" { 2 } else { 0 };
                match field.as_u64() {
                    Some(number) if name == "revision" => {
                        *field = json!(number + by);
                        1
                    }
                    _ => ends + publish_more(field, by),
                }
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(|item| publish_more(item, by)).sum(),
        _ => 0,
    }
}

/// How many trees the window published before an answer is the run's own: an application that drew
/// more frames then shows the same.
#[test]
fn a_replay_leaves_out_how_many_trees_were_published() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "published");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        driver.main_window()?.read()?;
        let button = json!({ "locator": Locator::named("Increment") });
        driver.call_value("element.locate", button.clone())?;
        driver
            .call_value(
                "element.tap",
                json!({ "target": button, "snapshot": "delta" }),
            )
            .map(drop)
    });
    let mut numbers = Vec::new();
    rewrite(&dir, |row| {
        if let Some(ok) = row.pointer_mut("/result/ok") {
            numbers.push(publish_more(ok, 7));
        }
    });
    numbers.retain(|&count| count > 0);
    assert_eq!(numbers, [1, 1, 2], "of the read, the match and the delta");
    let trace = Trace::open(&dir).expect("it reads");
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert!(report.matched(), "{report:?}");
}

/// A trace keeps no file a dialog was given, so the step that gave one is not sent, though the trace
/// keeps text: what stands in the place of the bytes is no file.
#[test]
fn a_replay_gives_no_file_the_trace_does_not_hold() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "file");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut stepper(1), &dir, options, |driver| {
        let window = driver.main_window()?.id();
        let file = json!({ "name": "a.txt", "contents": "aGVsbG8=" });
        let answer = json!({ "window": window, "dialog": "d1", "answer": { "files": [file] } });
        let answered = driver.call_value("dialog.answer", answer);
        assert!(answered.is_err(), "no dialog is open");
        Ok(())
    });
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    let refused = report.refused.as_ref();
    let refused = refused.unwrap_or_else(|| panic!("the answer is refused: {report:?}"));
    assert_eq!(refused.method, "dialog.answer");
    assert!(refused.reason.contains("digest"), "{refused:?}");
}

/// A path the trace names was chosen on the machine it was recorded on: a replay does not send it.
#[test]
fn a_replay_names_no_path_of_another_machine() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "path");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut stepper(1), &dir, options, |driver| {
        let window = driver.main_window()?.id();
        let answer = json!({ "window": window, "dialog": "d1", "paths": ["/home/me/a.txt"] });
        let answered = driver.call_value("dialog.answer_path", answer);
        assert!(answered.is_err(), "no dialog is open");
        Ok(())
    });
    let report = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    let refused = report.refused.as_ref();
    let refused = refused.unwrap_or_else(|| panic!("the path is refused: {report:?}"));
    assert_eq!(refused.method, "dialog.answer_path");
    assert!(refused.reason.contains("machine"), "{refused:?}");
}
