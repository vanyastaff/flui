//! What a trace keeps of the window around each command: its elements and its pixels, as the command
//! is sent and after it.

use crate::hold::hold_for;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use flui_driver::pixels::CaptureSource;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::protocol::method::{self, Method as _};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::snapshot::SNAPSHOT_NODES;
use flui_driver::protocol::window::{Pixels, Screenshot};
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::trace::{GapReason, Row, Step, Trace, TraceOptions, WindowEvidence};
use flui_driver::{Driver, Error, GestureOptions, Locator, TapParams, TypeTextParams};
use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::trace::{counter, notes, record, tap_once, trace_dir};

/// The step of `trace` that called `method`, the only one that did.
fn step<'a>(trace: &'a Trace, method: &str) -> Step<'a> {
    let mut found = trace
        .steps()
        .into_iter()
        .filter(|step| step.command.method == method);
    let step = found.next().expect("the step");
    assert!(found.next().is_none(), "one call of `{method}`");
    step
}

/// The names of the elements a window `window_evidence` had.
fn names(trace: &Trace, window_evidence: Option<&WindowEvidence>) -> Vec<String> {
    let tree = trace
        .tree(window_evidence.expect("the window was looked at"))
        .expect("the tree reads")
        .expect("a tree");
    let nodes = tree.nodes.into_nodes_at_depths();
    nodes.filter_map(|(_, node)| node.name).collect()
}

/// A step holds what it acted on and what came of it, the element it acted on among the elements
/// before it. A reading holds neither: the row before it says how the window was.
#[test]
fn a_step_holds_the_window_before_and_after_it() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "shown");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut counter(), &dir, options, |driver| {
        tap_once(driver)?;
        driver.main_window()?.read().map(drop)
    });

    let tap = step(&trace, method::ElementTap::NAME);
    assert!(names(&trace, tap.before).contains(&"Count: 0".to_owned()));
    assert!(names(&trace, tap.after()).contains(&"Count: 1".to_owned()));
    let answer = tap.result.and_then(|result| result.ok.as_ref());
    let element = answer.and_then(|answer| answer["element"].as_str());
    let before = trace.tree(tap.before.expect("a look")).expect("it reads");
    let nodes = before.expect("a tree").nodes.into_nodes_at_depths();
    let window = tap.before.expect("a look").window;
    let ids: Vec<String> = nodes
        .map(|(_, node)| format!("{window}/{}", node.id))
        .collect();
    let element = element.expect("the element it acted on");
    assert!(ids.iter().any(|id| id == element), "{element} in {ids:?}");

    let wait = step(&trace, method::WaitUntil::NAME);
    assert_eq!(wait.before, tap.after());
    assert!(names(&trace, wait.after()).contains(&"Count: 1".to_owned()));

    let read = step(&trace, method::WindowSnapshot::NAME);
    assert_eq!(read.before, wait.after());
    assert_eq!(read.after(), None);
}

/// A command that found nothing holds the window it looked in, which says why.
#[test]
fn a_command_that_failed_holds_the_window_it_failed_in() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "failed");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut counter(), &dir, options, |driver| {
        let mut window = driver.main_window()?;
        let soon = GestureOptions::default().timeout_ms(20);
        let missing = TapParams::new(Locator::named("Increase")).options(soon);
        let refused = window.act::<method::ElementTap>(missing);
        assert!(refused.is_err(), "{refused:?}");
        Ok(())
    });
    let tap = step(&trace, method::ElementTap::NAME);
    assert!(tap.result.is_some_and(|result| result.error.is_some()));
    assert!(names(&trace, tap.after()).contains(&"Increment".to_owned()));
}

/// A trace that keeps no text holds none in its trees, and names each file by what is in it: by a tree
/// that was redacted already.
#[test]
fn a_tree_is_named_after_its_text_is_redacted() {
    let secret = "correct-horse-battery-staple";
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "redacted");
    let trace = record(&mut notes(), &dir, TraceOptions::new(&dir), |driver| {
        let mut window = driver.main_window()?;
        window
            .act::<method::ElementTypeText>(TypeTextParams::new(
                Locator::identifier("note"),
                secret,
            ))
            .map(drop)
    });
    let typed = step(&trace, method::ElementTypeText::NAME);
    assert!(names(&trace, typed.after()).contains(&REDACTED.to_owned()));
    let kept: Vec<_> = std::fs::read_dir(dir.join("evidence"))
        .expect("the evidence")
        .map(|entry| entry.expect("a file").path())
        .collect();
    assert_eq!(kept.len(), 2, "before and after: {kept:?}");
    for file in kept {
        let text = std::fs::read_to_string(&file).expect("a tree");
        assert!(!text.contains(secret), "{text}");
        let hash = Sha256::digest(&text);
        let name = hash
            .iter()
            .fold(String::new(), |name, byte| format!("{name}{byte:02x}"));
        assert_eq!(
            file.file_stem().and_then(|stem| stem.to_str()),
            Some(&*name)
        );
    }
}

/// What the stand-in app shows.
#[derive(Debug, Clone)]
struct Screen {
    /// Its windows with content, in order.
    windows: Vec<&'static str>,
    /// The number of its one element.
    element: u32,
    /// The colour of each; none while they are covered.
    color: Option<u8>,
    /// How often it was asked for its pixels.
    pictures: usize,
    /// How often it was asked for its elements, and for how many the last time.
    looks: usize,
    asked_for: Value,
    /// Whether it refuses to say what its windows hold.
    is_busy: bool,
    /// Whether it leaves an act unanswered.
    hangs: bool,
}

/// An app whose screen a test changes, which acts by setting its clock.
struct App {
    screen: Arc<CrossThreadMutex<Screen>>,
    _agent: ScriptedAgent,
    driver: Driver,
}

impl App {
    fn new() -> Self {
        let screen = Arc::new(CrossThreadMutex::new(Screen {
            windows: vec!["w1"],
            element: 1,
            color: Some(10),
            pictures: 0,
            looks: 0,
            asked_for: Value::Null,
            is_busy: false,
            hangs: false,
        }));
        let shown = Arc::clone(&screen);
        let agent = ScriptedAgent::start(
            &[
                method::WindowList::NAME,
                method::WindowPlacement::NAME,
                method::WindowSnapshot::NAME,
                method::WindowScreenshot::NAME,
                method::WindowLog::NAME,
                method::ClockSet::NAME,
                method::ElementPerformAction::NAME,
            ],
            Box::new(move |name, params| {
                let mut screen = shown.lock();
                let hangs = screen.hangs && name == method::ClockSet::NAME;
                let reply = screen.answer(name, params);
                drop(screen);
                if hangs {
                    // Past the budget the test gives the driver.
                    hold_for(Duration::from_millis(300));
                }
                reply
            }),
        )
        .expect("the stand-in binds its endpoint");
        let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        Self {
            screen,
            _agent: agent,
            driver,
        }
    }

    fn trace(&mut self, dir: &Path, options: TraceOptions, acts: &[Change]) -> Trace {
        let screen = Arc::clone(&self.screen);
        record(&mut self.driver, dir, options, |driver| {
            for change in acts {
                change(&mut screen.lock());
                driver.call_value("clock.set", json!({ "window": "w1" }))?;
            }
            Ok(())
        })
    }

    fn lock(&self) -> CrossThreadMutexGuard<'_, Screen> {
        self.screen.lock()
    }
}

/// What the app does by itself before it is asked to act.
type Change = fn(&mut Screen);

const NOTHING: Change = |_| {};

impl Screen {
    fn answer(&mut self, name: &str, params: &Value) -> Reply {
        let is_there = |window: &Value| self.windows.iter().any(|there| window == there);
        Reply::Result(match name {
            "window.list" => json!({ "windows": self.windows }),
            _ if params["window"].is_string() && !is_there(&params["window"]) => {
                return Reply::Error(ErrorObject::new(ErrorCode::Gone, "the window closed"));
            }
            "window.placement" => json!({
                "window": params["window"], "size": { "width": 2.0, "height": 1.0 }, "scale": 1.0,
                "visible": true, "focused": true,
            }),
            "window.snapshot" if self.is_busy => {
                let busy = "the runtime is busy";
                return Reply::Error(ErrorObject::new(ErrorCode::Timeout, busy));
            }
            "window.snapshot" => {
                self.looks += 1;
                self.asked_for = params["query"]["max_nodes"].clone();
                json!({
                    "revision": self.looks,
                    "nodes": [{
                        "depth": 0, "id": format!("e{}", self.element), "role": "window", "native_role": "Window",
                    }],
                    "truncated": false,
                })
            }
            "window.screenshot" => {
                self.pictures += 1;
                let Some(color) = self.color else {
                    let covered = "the window is covered";
                    return Reply::Error(ErrorObject::new(ErrorCode::Gone, covered));
                };
                let pixels = Pixels::rgba8([color, 0, 0, 255].repeat(2));
                let shot = Screenshot::new(CaptureSource::Presented, 2, 1, 1.0, pixels);
                return Reply::Screenshot(shot);
            }
            "clock.set" => {
                // A dialog that closes at the tap of its button.
                if self.element == 100 {
                    self.windows = vec!["w2"];
                }
                json!({ "time_scale": 1.0, "at_ms": 0.0, "paused": false })
            }
            "window.log" => json!({ "entries": [] }),
            // Its one button is in the second window.
            "element.perform_action" => json!({
                "element": "w2/e4", "via": "semantics", "effect": { "kind": "ran" },
                "observed": { "from": 1, "to": 1 },
            }),
            other => panic!("nobody asks this of the app: {other}"),
        })
    }
}

fn files(dir: &Path, extension: &str) -> usize {
    std::fs::read_dir(dir.join("evidence")).map_or(0, |entries| {
        let paths = entries.map(|entry| entry.expect("a file").path());
        paths
            .filter(|path| path.extension() == Some(extension.as_ref()))
            .count()
    })
}

/// A look asks for so many elements and no more: an answer longer than a connection takes ends the
/// session, which without the trace would have gone on. What is not a file is not opened, since a pipe
/// would hold its reader.
#[test]
fn a_look_is_bounded_as_it_is_taken_and_as_it_is_read() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "bounded");
    let mut app = App::new();
    let trace = app.trace(&dir, TraceOptions::new(&dir), &[NOTHING]);
    assert_eq!(app.lock().asked_for, SNAPSHOT_NODES);

    let window_evidence = trace.steps()[0].before.expect("a look");
    let file = dir.join(window_evidence.tree.as_ref().expect("a tree"));
    std::fs::remove_file(&file).expect("the file was there");
    std::fs::create_dir(&file).expect("a directory of its name");
    let refused = trace.tree(window_evidence);
    assert!(
        matches!(refused, Err(Error::Unreadable { .. })),
        "{refused:?}"
    );
}

/// Before an act the window is looked at again: a row holds it where it is not as the row before said,
/// and nothing is held twice, though each look finds the same elements at a later revision.
#[test]
fn an_app_that_moved_on_by_itself_is_shown_as_the_act_found_it() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "moved-on");
    let mut app = App::new();
    let moved: Change = |screen| (screen.element, screen.color) = (2, Some(20));
    let options = TraceOptions::new(&dir).keep_captures(true);
    let trace = app.trace(&dir, options, &[NOTHING, NOTHING, moved]);
    let steps = trace.steps();
    let has_moved: Vec<bool> = steps
        .iter()
        .map(|step| step.command.shown.is_some())
        .collect();
    assert_eq!(has_moved, [true, false, true], "the first look, and news");
    let red = |window_evidence: Option<&WindowEvidence>| {
        let window_evidence = window_evidence.expect("a look");
        let picture = trace
            .picture(window_evidence)
            .expect("it reads")
            .expect("a picture");
        picture.pixel(0, 0).expect("a pixel")[0]
    };
    let around: Vec<_> = steps
        .iter()
        .map(|step| (red(step.before), red(step.after())))
        .collect();
    assert_eq!(around, [(10, 10), (10, 10), (20, 20)]);
    assert_eq!((files(&dir, "png"), files(&dir, "json")), (2, 2));

    // Pixels change where no element does, as a picture that loads.
    let dir = trace_dir(&root, "recoloured");
    let recoloured: Change = |screen| screen.color = Some(30);
    let options = TraceOptions::new(&dir).keep_captures(true);
    let trace = App::new().trace(&dir, options, &[NOTHING, recoloured]);
    let last = trace.steps()[1];
    let before = last.before.expect("a look");
    let picture = trace.picture(before).expect("it reads").expect("a picture");
    assert_eq!(picture.pixel(0, 0).expect("a pixel")[0], 30);
    assert_eq!((files(&dir, "png"), files(&dir, "json")), (2, 1));
}

/// A look the app refuses says which window it was and no more: what an earlier look found is not what
/// the act found. The act goes on.
#[test]
fn a_look_the_app_refuses_is_not_taken_for_the_last_one() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "refused");
    let busy: Change = |screen| (screen.element, screen.is_busy) = (2, true);
    let mut app = App::new();
    let options = TraceOptions::new(&dir).keep_captures(true);
    let trace = app.trace(&dir, options, &[NOTHING, busy]);
    let steps = trace.steps();
    assert!(steps[1].result.is_some_and(|result| result.ok.is_some()));
    for window_evidence in [steps[1].before, steps[1].after()] {
        let window_evidence = window_evidence.expect("the window it was");
        assert_eq!(window_evidence.window.to_string(), "w1");
        assert_eq!(
            (&window_evidence.tree, &window_evidence.picture),
            (&None, &None)
        );
    }
    let gaps = trace.rows().iter().any(|row| matches!(row, Row::Gap(_)));
    assert!(!gaps, "the trace lost nothing it was given");

    // Nor is another window shown for it.
    let dir = trace_dir(&root, "refused-of-two");
    let mut app = App::new();
    (app.lock().windows, app.lock().is_busy) = (vec!["w1", "w2"], true);
    let trace = record(&mut app.driver, &dir, TraceOptions::new(&dir), |driver| {
        driver.call_value("clock.set", json!({ "window": "w2" }))?;
        Ok(())
    });
    let before = trace.steps()[0].before.expect("the window it was");
    assert_eq!(before.window.to_string(), "w2");
}

/// An act on a window that has closed is shown in the trace's own, each time it is tried: what the
/// window showed while it was open is not what the act met.
#[test]
fn an_act_on_a_closed_window_is_shown_in_the_one_that_is_there() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "gone");
    let mut app = App::new();
    app.lock().windows = vec!["w1", "w2"];
    let screen = Arc::clone(&app.screen);
    let trace = record(&mut app.driver, &dir, TraceOptions::new(&dir), |driver| {
        let act = json!({ "window": "w2" });
        driver.call_value("clock.set", act.clone())?;
        screen.lock().windows.pop();
        for _ in 0..2 {
            let refused = driver.call_value("clock.set", act.clone());
            assert!(matches!(refused, Err(Error::Gone { .. })), "{refused:?}");
        }
        Ok(())
    });
    let before = trace.steps().into_iter().map(|step| {
        let window_evidence = step.before.expect("a look");
        (
            window_evidence.window.to_string(),
            window_evidence.tree.is_some(),
        )
    });
    let expected = ["w2", "w1", "w1"].map(|window| (window.to_owned(), true));
    assert_eq!(before.collect::<Vec<_>>(), expected);
}

/// A trace that can hold nothing more does not have the app looked at: the acts go on as without it.
#[test]
fn a_trace_that_failed_looks_no_more() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "failed");
    let mut app = App::new();
    let act = || json!({ "window": "w1" });
    let (options, screen) = (TraceOptions::new(&dir), Arc::clone(&app.screen));
    app.driver.start_trace(options).expect("the trace starts");
    std::fs::write(dir.join("evidence"), "a file").expect("something in its place");
    let acted = app.driver.call_value("clock.set", act());
    acted.expect("the app acts");
    let until_then = screen.lock().looks;
    let acted = app.driver.call_value("clock.set", act());
    acted.expect("the app acts");
    assert_eq!((until_then, screen.lock().looks), (1, 1));
    let finished = app.driver.finish_trace(&mut Report::new());
    assert!(finished.is_err(), "{finished:?}");
}

/// An app that leaves a command unanswered is not asked what it shows: it would leave that so too. What
/// the command did after all is not said to be the next one's work.
#[test]
fn an_app_that_hangs_is_not_looked_at_after() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "hangs");
    let mut app = App::new();
    app.driver.set_reply_budget(Duration::from_millis(50));
    app.lock().hangs = true;
    let trace = record(&mut app.driver, &dir, TraceOptions::new(&dir), |driver| {
        let unanswered = driver.call_value("clock.set", json!({ "window": "w1" }));
        assert!(unanswered.is_err(), "{unanswered:?}");
        driver.set_reply_budget(Duration::from_secs(10));
        driver.call_value("window.log", json!({ "window": "w1" }))?;
        Ok(())
    });
    assert_eq!(app.lock().looks, 1, "before the command alone");
    let step = step(&trace, method::ClockSet::NAME);
    let before = step.before.expect("it answered until then");
    assert!(before.tree.is_some());
    assert!(step.result.is_some_and(|result| result.error.is_some()));
    let next = trace.steps()[1].before;
    for window_evidence in [step.after(), next] {
        let window_evidence = window_evidence.expect("the window it was");
        assert_eq!(
            (window_evidence.window, &window_evidence.tree),
            (before.window, &None)
        );
    }
}

/// An app may have closed its windows by the time it is asked: that nobody knows what they show is not
/// what the last look found.
#[test]
fn an_act_without_a_window_is_not_shown_in_the_last_one() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "closed");
    let mut app = App::new();
    app.lock().windows.clear();
    let screen = Arc::clone(&app.screen);
    let trace = record(&mut app.driver, &dir, TraceOptions::new(&dir), |driver| {
        screen.lock().windows.push("w2");
        driver.call_value("clock.set", json!({ "window": "w2" }))?;
        screen.lock().windows.clear();
        let named = json!({ "name": { "match": "exact", "text": "Buy" } });
        let act = json!({ "target": { "locator": named }, "action": "invoke" });
        driver.call_value("element.perform_action", act)?;
        Ok(())
    });
    let before = trace.steps()[1].before.expect("the window it was");
    assert_eq!(before.window.to_string(), "w2");
    assert_eq!(before.tree, None);
}

/// A command is shown with the window it is about: the one it names, in a trace of another, and the
/// one of the element that it found where it names none.
#[test]
fn a_command_in_another_window_is_shown_there() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "other");
    let mut app = App::new();
    app.lock().windows = vec!["w1", "w2"];
    let trace = record(&mut app.driver, &dir, TraceOptions::new(&dir), |driver| {
        driver.call_value("clock.set", json!({ "window": "w2" }))?;
        driver.call_value("window.log", json!({ "window": "w1" }))?;
        driver.call_value("clock.set", json!({ "window": "w1" }))?;
        driver.call_value("window.log", json!({ "window": "w2" }))?;
        let named = json!({ "name": { "match": "exact", "text": "Buy" } });
        driver.call_value(
            "element.perform_action",
            json!({
                "target": { "locator": named }, "action": "invoke",
            }),
        )?;
        Ok(())
    });
    let window = |window_evidence: Option<&WindowEvidence>| {
        window_evidence.map(|window_evidence| window_evidence.window.to_string())
    };
    let windows: Vec<_> = trace
        .steps()
        .iter()
        .map(|step| (window(step.before), window(step.after())))
        .collect();
    let (w1, w2) = (|| Some("w1".to_owned()), || Some("w2".to_owned()));
    let expected = [
        (w2(), w2()),
        (None, None),
        (w1(), w1()),
        (w2(), None),
        (w1(), w2()),
    ];
    assert_eq!(windows, expected);
}

/// Pictures are kept as captures are: not unless the person asked, and none of a covered window, whose
/// elements the trace has still.
#[test]
fn a_window_that_gives_no_picture_is_shown_by_its_elements() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let covered: Change = |screen| screen.color = None;
    for (name, keeps, change) in [("private", false, NOTHING), ("covered", true, covered)] {
        let dir = trace_dir(&root, name);
        let mut app = App::new();
        let options = TraceOptions::new(&dir).keep_captures(keeps);
        let trace = app.trace(&dir, options, &[change]);
        let step = step(&trace, method::ClockSet::NAME);
        let window_evidence = step.after().expect("a look");
        assert_eq!(
            trace.picture(window_evidence).expect("nothing to read"),
            None
        );
        assert!(trace.tree(window_evidence).expect("it reads").is_some());
        let gaps = trace.rows().iter().any(|row| matches!(row, Row::Gap(_)));
        assert!(!gaps, "{name}: nothing was lost");
        assert_eq!(app.lock().pictures > 0, keeps, "{name}");
    }
}

/// An act that closes its window is followed by the one that is left.
#[test]
fn the_window_that_is_left_is_shown_after_the_other_closed() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "closed");
    let closes: Change = |screen| screen.element = 100;
    let trace = App::new().trace(&dir, TraceOptions::new(&dir), &[closes]);
    let step = step(&trace, method::ClockSet::NAME);
    let windows =
        [step.before, step.after()].map(|window_evidence| window_evidence.expect("a look").window);
    assert_eq!(windows.map(|window| window.to_string()), ["w1", "w2"]);
}

/// A look past the budget is counted in a gap, before the row it is missing from, and the row says
/// which window it was.
#[test]
fn a_look_past_the_budget_is_a_gap() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "budget");
    let options = TraceOptions::new(&dir).evidence_budget(16);
    let trace = App::new().trace(&dir, options, &[NOTHING]);
    let rows = trace.rows();
    let [
        Row::Gap(before),
        Row::Command(command),
        Row::Gap(after),
        Row::Result(result),
    ] = &rows[..4]
    else {
        panic!("{rows:?}");
    };
    for gap in [before, after] {
        assert_eq!((gap.rows, gap.reason), (1, GapReason::EvidenceLost));
    }
    for window_evidence in [&command.shown, &result.shown] {
        let window_evidence = window_evidence.as_ref().expect("the window it was");
        assert_eq!(trace.tree(window_evidence).expect("nothing to read"), None);
    }
    assert_eq!(files(&dir, "json"), 0);
}
