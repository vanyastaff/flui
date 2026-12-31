//! The session's input policy, the scenario's window rule and the OS-input announcement
//! (ADR-0238 §5, §11), on the headless target with a scripted OS lane.

use flui_foundation::sync::CrossThreadMutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::{
    self, ActivityGuard, ForeignInput, Lane, LaneCapabilities, PositionFidelity,
};
use flui_driver::os_input::{OsDevice, OsInputLock};
use flui_driver::protocol::act::{ActOutcome, ActionabilityCheck, EffectKind};
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::geometry::LogicalPoint;
use flui_driver::protocol::input::{
    ActionSequence, InputSource, PointerAction, PointerButton, PointerDevice, ScrollPrecision,
    ScrollUnit, TapParams, TypeMode, WheelAction,
};
use flui_driver::protocol::input_recording::Brightness;
use flui_driver::protocol::locator::Target;
use flui_driver::protocol::method::{self, Authority, DialogAnswerPath, Method};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::session::{Empty, Platform};
use flui_driver::protocol::tree::{ElementRef, WindowId};
use flui_driver::protocol::verdict::Verdict;
use flui_driver::protocol::window::Environment;
use flui_driver::steps::OsEvent;
use flui_driver::testing::{LaneLog, Reply, ScriptedAgent, ScriptedLane};
use flui_driver::{
    ActParams, ActionName, DragParams, Driver, Error, GestureOptions, InputPath, InputPolicy,
    Isolation, Launch, Locator, LongPressParams, PinchParams, PressKeysParams, Scenario,
    ScrollIntoViewParams, SwipeParams, TypeTextParams, WindowSpec,
};

use flui_platform::TargetPlatform;
use serde_json::json;

use crate::fixtures::{Counter, Probe};
use crate::form::Form;
use crate::scenarios::point_of;

fn counter(probe: &Probe) -> Launch {
    let probe = probe.clone();
    Launch::headless(move || Counter { probe })
}

/// A counter whose session has a guarded scripted lane on the shared desktop, and the lane's log.
fn with_lane(probe: &Probe, dir: &tempfile::TempDir) -> (Driver, LaneLog) {
    lane_over(counter(probe), dir)
}

/// `app` with a guarded scripted lane on the shared desktop, which records what it is sent and
/// delivers none of it, and the lane's log.
fn lane_over(app: Launch, dir: &tempfile::TempDir) -> (Driver, LaneLog) {
    let (lane, log) = ScriptedLane::new(Isolation::Shared);
    let driver = Driver::launch(app)
        .expect("the headless app starts")
        .with_os_input_lock(dir.path().join("os-input.lock"))
        .with_lane(lane.guarded())
        .expect("the lane starts");
    (driver, log)
}

/// The session says what its lane can do, the accessibility API it reads through included; a
/// session with no lane has none.
#[test]
fn a_session_reports_what_its_lane_can_do() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let bare = Driver::launch(counter(&probe)).expect("the headless app starts");
    assert_eq!(bare.lane_capabilities(), None);
    let (driver, _log) = with_lane(&probe, &dir);
    let capabilities = driver.lane_capabilities().expect("a lane is attached");
    assert_eq!(capabilities.isolation, Isolation::Shared);
    assert_eq!(
        capabilities.accessibility, None,
        "the scripted lane reads no tree"
    );
    let read = lane::LaneCapabilities::new(
        vec![PointerDevice::Mouse],
        true,
        Isolation::Xvfb,
        lane::PositionFidelity::Exact,
    )
    .accessibility(lane::AccessibilityApi::AtSpi);
    assert_eq!(read.accessibility, Some(lane::AccessibilityApi::AtSpi));
}

fn a_move() -> ActionSequence {
    ActionSequence::new(vec![InputSource::Pointer {
        id: "p".into(),
        device: PointerDevice::Mouse,
        actions: vec![PointerAction::Move {
            to: LogicalPoint::new(5.0, 5.0),
            duration_ms: 0,
            pressure: None,
        }],
    }])
}

#[test]
fn a_default_session_never_selects_os_input() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let (mut driver, log) = with_lane(&probe, &dir);
    assert_eq!(driver.input_policy(), InputPolicy::default());
    assert_eq!(driver.input_policy().prefer, InputPath::Synthetic);
    assert!(!driver.input_policy().require);
    assert!(
        driver.capabilities().paths.contains(&InputPath::Os),
        "the target can take OS input: the lane is there"
    );

    let mut window = driver.main_window().expect("a window");
    let tapped = window
        .act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")))
        .expect("a tap");
    assert_eq!(tapped.via, InputPath::Synthetic);
    let performed = window.perform(a_move()).expect("a move");
    assert_eq!(performed.via, InputPath::Synthetic);
    // A path preferred and missing falls back, and never to the OS: an action sequence has no
    // semantic form, so it goes synthetic.
    let fallen_back = window
        .perform_via(a_move(), InputPolicy::prefer(InputPath::Semantic))
        .expect("a move");
    assert_eq!(fallen_back.via, InputPath::Synthetic);

    assert!(log.sent().is_empty(), "the lane sent nothing");
    assert_eq!(log.arms(), 0, "its guard never armed");
    assert!(
        driver.take_announcements().is_empty(),
        "nothing was announced"
    );
    assert_eq!(probe.presses(), 1);
}

#[test]
fn a_certification_scenario_takes_the_os_path_announced_once_before_its_first_event() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let (mut driver, log) = with_lane(&probe, &dir);
    let scenario = Scenario::new("increments")
        .takes(
            [OsDevice::Mouse, OsDevice::Keyboard],
            Duration::from_secs(40),
        )
        .certification();
    let mut report = Report::new();
    driver.run_scenario(&mut report, "increments", |driver, report| {
        driver.declare(scenario)?;
        assert_eq!(driver.input_policy(), InputPolicy::require(InputPath::Os));
        let mut window = driver.main_window()?;
        for _ in 0..2 {
            let tapped = report.check("tap", || {
                window.act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")))
            })?;
            assert_eq!(tapped.via, InputPath::Os);
        }
        Ok(())
    });
    assert_eq!(report.verdict(), Verdict::Pass, "{report}");
    assert_eq!(report.isolation(), Some(Isolation::Shared));
    assert_eq!(report.lane(), Some("scripted"), "the report names the lane");
    assert_eq!(
        serde_json::to_value(&report).expect("a report serializes")["lane"],
        "scripted"
    );
    let announced = report.announcements();
    assert_eq!(
        announced.len(),
        1,
        "announced once per session: {announced:?}"
    );
    assert!(
        announced[0].contains("mouse and keyboard") && announced[0].contains("40 s"),
        "the scenario's devices and duration: {}",
        announced[0]
    );
    let sent = log.sent();
    assert!(
        matches!(sent.first(), Some(OsEvent::PointerMove { .. })),
        "{sent:?}"
    );
    assert_eq!(log.arms(), 2, "the guard watched each run");
}

/// Over the operating system's input the driver replaces a field's text as a person does: the chord
/// that selects all by the conventions the window follows, then the text, or a deletion where there is
/// none. At the caret it sends no chord, and it taps no field that already holds the focus.
#[test]
fn text_over_the_os_lane_takes_the_place_of_a_selection_of_all() {
    let key = |down: bool, name: &str| {
        if down {
            OsEvent::KeyDown(name.to_owned())
        } else {
            OsEvent::KeyUp(name.to_owned())
        }
    };
    let chord = |modifier: &str| {
        vec![
            key(true, modifier),
            key(true, "a"),
            key(false, "a"),
            key(false, modifier),
        ]
    };
    let text = vec![OsEvent::Text("hi".to_owned())];
    let deletion = vec![key(true, "Backspace"), key(false, "Backspace")];
    let (neutral, macos) = (TargetPlatform::Unknown, TargetPlatform::MacOS);
    let rows = [
        (
            neutral,
            "hi",
            TypeMode::Replace,
            [chord("Control"), text.clone()].concat(),
        ),
        (
            neutral,
            "",
            TypeMode::Replace,
            [chord("Control"), deletion].concat(),
        ),
        (neutral, "hi", TypeMode::Insert, text.clone()),
        (
            macos,
            "hi",
            TypeMode::Replace,
            [chord("Meta"), text].concat(),
        ),
    ];
    for (platform, typed, mode, wanted) in rows {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let app = Launch::headless(|| Form)
            .window_platform(platform)
            .expect("a headless window follows any platform");
        let (driver, log) = lane_over(app, &dir);
        let mut driver = driver.with_input_policy(InputPolicy::require(InputPath::Os));
        driver
            .main_window()
            .expect("a window")
            .act::<method::ElementTypeText>(
                TypeTextParams::new(Locator::identifier("name"), typed).mode(mode),
            )
            .unwrap_or_else(|error| panic!("{platform:?} {typed:?} {mode:?}: {error:?}"));
        assert_eq!(log.sent(), wanted, "{platform:?} {typed:?} {mode:?}");
    }
}

/// The keys go to whatever holds the focus, so the driver sends none until the app says the focus
/// is where they were meant for: a tap that never arrives leaves the text unsent.
#[test]
fn text_is_not_sent_where_the_tap_did_not_bring_the_focus() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (driver, log) = lane_over(Launch::headless(|| Form), &dir);
    let mut driver = driver.with_input_policy(InputPolicy::require(InputPath::Os));
    let mut window = driver.main_window().expect("a window");
    let typed = window.act::<method::ElementTypeText>(
        TypeTextParams::new(Locator::identifier("pin"), "1234")
            .options(GestureOptions::default().timeout_ms(200)),
    );
    assert!(
        matches!(
            &typed,
            Err(Error::NotActionable {
                failed: Some(ActionabilityCheck::Focused),
                effect: Some(effect),
                ..
            }) if effect.kind == EffectKind::Incidental
        ),
        "{typed:?}"
    );
    let sent = log.sent();
    assert!(
        matches!(sent.last(), Some(OsEvent::PointerUp { .. })),
        "the tap and nothing after it: {sent:?}"
    );
}

/// Keys press what holds the focus, and a tap would press it first: the driver gives an element the
/// focus by its focus action and sends the keys alone.
#[test]
fn keys_reach_an_element_without_a_tap() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (driver, log) = lane_over(Launch::headless(|| Form), &dir);
    let mut driver = driver.with_input_policy(InputPolicy::require(InputPath::Os));
    driver
        .main_window()
        .expect("a window")
        .act::<method::ElementPressKeys>(PressKeysParams::on(Locator::identifier("pin"), ["Enter"]))
        .expect("the element takes the focus, and the keys go out");
    assert_eq!(
        log.sent(),
        [
            OsEvent::KeyDown("Enter".to_owned()),
            OsEvent::KeyUp("Enter".to_owned())
        ]
    );
}

/// An act that needs its element to have the focus.
enum FocusAct {
    /// `Enter` pressed on it.
    Enter,
    /// `hi` typed into it.
    Type(TypeMode),
}

/// What a stand-in agent says of the focus, one reading after another, and what the driver made of
/// it.
struct FocusRow {
    what: &'static str,
    /// The place of the focus and whether a field there takes text; `None` for a focus no frame has
    /// drawn yet. The last one stands.
    readings: &'static [Option<(&'static str, bool)>],
    act: FocusAct,
    /// What was asked of the app, in order: its focus action, or the source of an injected input.
    asked: &'static [&'static str],
    refused: Option<(ActionabilityCheck, Option<EffectKind>)>,
}

/// The driver follows the app's own focus rule: a key reaches a text through the field it is shown
/// in, a focus not drawn yet is waited for and not taken by a tap, and a focus the select-all chord
/// moved away takes no text.
#[test]
fn a_composed_act_types_where_the_app_says_the_focus_is() {
    const WITHIN: Option<(&str, bool)> = Some(("within", true));
    let rows = [
        FocusRow {
            what: "keys on the text a focused field shows",
            readings: &[Some(("around", true))],
            act: FocusAct::Enter,
            asked: &["focus", "key"],
            refused: None,
        },
        FocusRow {
            what: "keys on a text of its own",
            readings: &[Some(("elsewhere", false))],
            act: FocusAct::Enter,
            asked: &["focus"],
            refused: Some((ActionabilityCheck::Focused, None)),
        },
        FocusRow {
            what: "text in a field whose focus is not drawn yet",
            readings: &[None, None, WITHIN],
            act: FocusAct::Type(TypeMode::Insert),
            asked: &["text"],
            refused: None,
        },
        FocusRow {
            what: "text in a field that takes none",
            readings: &[Some(("within", false))],
            act: FocusAct::Type(TypeMode::Insert),
            asked: &[],
            refused: Some((ActionabilityCheck::Editable, None)),
        },
        FocusRow {
            what: "a text that takes the place of what the field holds",
            readings: &[WITHIN],
            act: FocusAct::Type(TypeMode::Replace),
            asked: &["key", "text"],
            refused: None,
        },
        FocusRow {
            what: "a field whose select-all chord moves the focus on",
            readings: &[WITHIN, WITHIN, WITHIN, Some(("elsewhere", true))],
            act: FocusAct::Type(TypeMode::Replace),
            asked: &["key"],
            refused: Some((ActionabilityCheck::Focused, Some(EffectKind::Incidental))),
        },
    ];
    for FocusRow {
        what,
        readings,
        act,
        asked,
        refused,
    } in rows
    {
        let log = Arc::new(CrossThreadMutex::new(Vec::new()));
        let agent = focus_agent(readings, &[offers_no_focus], |_| ran(), Arc::clone(&log));
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let element: ElementRef = "w1/e1".parse().expect("an element handle");
        let mut window = driver.window(element.window);
        let soon = GestureOptions::default().timeout_ms(200);
        let answer = match act {
            FocusAct::Enter => window.act::<method::ElementPressKeys>(
                PressKeysParams::on(element, ["Enter"]).options(soon),
            ),
            FocusAct::Type(mode) => window.act::<method::ElementTypeText>(
                TypeTextParams::new(element, "hi").mode(mode).options(soon),
            ),
        };
        assert_eq!(*log.lock(), asked, "{what}: {answer:?}");
        assert_eq!(why_not_actionable(&answer), refused, "{what}");
    }
}

/// The focus of an element that offers it and refuses it is asked for again after each frame, up to the act's
/// deadline. Keys that reach the element as the focus stands do not wait for it.
#[test]
fn a_refused_focus_is_asked_for_until_it_is_taken() {
    // The first reading is the one that finds the element actionable.
    const ELSEWHERE: Option<(&str, bool)> = Some(("elsewhere", false));
    type Row = (
        &'static str,
        &'static [Option<(&'static str, bool)>],
        &'static [fn() -> Reply],
        fn(&[&str]) -> bool,
        Option<(ActionabilityCheck, Option<EffectKind>)>,
    );

    let rows: [Row; 3] = [
        (
            "taken at the third time of asking",
            &[ELSEWHERE, ELSEWHERE, Some(("within", false))],
            &[refuses_the_focus, refuses_the_focus, ran],
            |asked| asked == ["focus", "focus", "focus", "key"],
            None,
        ),
        (
            "refused up to the deadline",
            &[ELSEWHERE],
            &[refuses_the_focus],
            |asked| asked.len() > 2 && asked.iter().all(|&what| what == "focus"),
            Some((ActionabilityCheck::Focused, None)),
        ),
        (
            "a text in the field that has it",
            &[Some(("around", true))],
            &[refuses_the_focus],
            |asked| asked == ["focus", "key"],
            None,
        ),
    ];
    for (what, readings, focus, asked, refused) in rows {
        let log = Arc::default();
        let agent = focus_agent(readings, focus, |_| ran(), Arc::clone(&log));
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let element: ElementRef = "w1/e1".parse().expect("an element handle");
        let answer = driver
            .window(element.window)
            .act::<method::ElementPressKeys>(
                PressKeysParams::on(element, ["Enter"])
                    .options(GestureOptions::default().timeout_ms(200)),
            );
        let sent = log.lock().clone();
        assert!(asked(&sent), "{what}: {sent:?}");
        assert_eq!(why_not_actionable(&answer), refused, "{what}");
    }
}

/// The check that refused `answer` and the effect it names, `None` where the act was done.
fn why_not_actionable(
    answer: &Result<ActOutcome, Error>,
) -> Option<(ActionabilityCheck, Option<EffectKind>)> {
    match answer {
        Ok(_) => None,
        Err(Error::NotActionable { failed, effect, .. }) => Some((
            failed.expect("the refusal names its check"),
            effect.as_ref().map(|effect| effect.kind),
        )),
        Err(error) => panic!("{error:?}"),
    }
}

/// An agent of one window whose `w1/e1` is actionable, answers its focus action as `focus` does, one answer after
/// another and the last one from then on, and has the focus as `readings` say; what it is asked to do goes to
/// `log`, and each kind of input is answered as `inject` says.
fn focus_agent(
    readings: &'static [Option<(&'static str, bool)>],
    focus: &'static [fn() -> Reply],
    inject: fn(&str) -> Reply,
    log: Arc<CrossThreadMutex<Vec<&'static str>>>,
) -> ScriptedAgent {
    let (mut read, mut asked) = (0, 0);
    ScriptedAgent::start(
        &[
            method::WindowEnvironment::NAME,
            method::ElementActionability::NAME,
            method::ElementPerformAction::NAME,
            method::WaitUntil::NAME,
            method::InputInject::NAME,
        ],
        Box::new(move |name, params| match name {
            "element.actionability" => {
                let reading = readings[read.min(readings.len() - 1)];
                read += 1;
                let mut facts = json!({
                    "attached": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                    "visible": true,
                    "stable": true,
                    "enabled": true,
                    "receives": true,
                    "point": { "x": 5.0, "y": 5.0 },
                    "revision": 1,
                });
                if let Some((place, editable)) = reading {
                    facts["focus"] = json!(place);
                    facts["editable"] = json!(editable);
                }
                Reply::Result(facts)
            }
            "element.perform_action" => {
                log.lock().push("focus");
                let answer = focus[asked.min(focus.len() - 1)];
                asked += 1;
                answer()
            }
            "wait.until" => {
                std::thread::sleep(Duration::from_millis(5));
                Reply::Result(json!({
                    "end": "satisfied",
                    "frames": 1,
                    "observation": { "revision": 1, "count": 0 },
                }))
            }
            "input.inject" => {
                let played = params.to_string();
                let kinds = ["pointer", "text", "key"];
                let kind = kinds.into_iter().find(|kind| played.contains(kind));
                let kind = kind.expect("a kind of input");
                log.lock().push(kind);
                inject(kind)
            }
            _ => environment(Platform::Linux),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// What `window.environment` answers for `w1` on `platform`.
fn environment(platform: Platform) -> Reply {
    let window = "w1".parse().expect("a window handle");
    let mut environment = Environment::new(window, Brightness::Light);
    environment.platform = Some(platform);
    Reply::Result(json!(environment))
}

/// The answer to the focus action of an element that offers none.
fn offers_no_focus() -> Reply {
    let refusal = "element e1 does not offer focus";
    Reply::Error(ErrorObject::new(ErrorCode::ActionUnsupported, refusal))
}

/// The answer to the focus action of an element that did not do it.
fn refuses_the_focus() -> Reply {
    Reply::Result(json!({ "via": "semantic", "effect": { "kind": "declined" } }))
}

/// The answer to injected input that ran.
fn ran() -> Reply {
    Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } }))
}

/// A text that ran over a select-all chord nobody saw arrive may have replaced nothing, and one
/// refused after the chord leaves the field selected: the answer says both.
#[test]
fn what_an_act_did_before_its_text_is_in_its_answer() {
    let typed = |inject: fn(&str) -> Reply| {
        let log = Arc::default();
        let agent = focus_agent(
            &[Some(("within", true))],
            &[offers_no_focus],
            inject,
            Arc::clone(&log),
        );
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let element: ElementRef = "w1/e1".parse().expect("an element handle");
        let answer = driver
            .window(element.window)
            .act::<method::ElementTypeText>(TypeTextParams::new(element, "hi"));
        assert_eq!(*log.lock(), ["key", "text"], "{answer:?}");
        answer
    };
    let unseen = typed(|kind| match kind {
        "key" => Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "may_have_run" } })),
        _ => ran(),
    })
    .expect("the text went out");
    assert_eq!(unseen.effect.kind, EffectKind::MayHaveRun, "{unseen:?}");
    let refused = typed(|kind| match kind {
        "text" => Reply::Error(ErrorObject::new(ErrorCode::Busy, "the input queue is full")),
        _ => ran(),
    })
    .expect_err("the text was refused");
    assert_eq!(refused.code(), Some(ErrorCode::Busy), "{refused:?}");
    assert_eq!(
        refused.effect().map(|effect| effect.kind),
        Some(EffectKind::Incidental),
        "{refused:?}"
    );
}

/// What the stand-in's tree says of the focus: the element that holds it, and whether that is the
/// focus its window has.
type Shown = (Option<&'static str>, bool);

/// A text aimed at a point goes to the element the point's own tap gave the focus, or to the one a
/// pointer there reaches that had it, and never to one the focus was already on its way to.
#[test]
fn text_at_a_point_goes_where_its_tap_put_the_focus() {
    struct Row {
        what: &'static str,
        /// What each look before the tap finds, the last from then on, and what the looks after it do.
        before: &'static [Shown],
        after: Shown,
        /// Whether a pointer at the point reaches what holds the focus.
        reached: bool,
        typed: bool,
    }
    let rows = [
        Row {
            what: "a tap that gives a field the focus",
            before: &[(None, true)],
            after: (Some("w1/e2"), true),
            reached: false,
            typed: true,
        },
        Row {
            what: "a tap that takes the focus from another field",
            before: &[(Some("w1/e3"), true)],
            after: (Some("w1/e2"), true),
            reached: false,
            typed: true,
        },
        Row {
            what: "a tap on the field that has the focus",
            before: &[(Some("w1/e2"), true)],
            after: (Some("w1/e2"), true),
            reached: true,
            typed: true,
        },
        Row {
            what: "a tap that moves nothing",
            before: &[(Some("w1/e2"), true)],
            after: (Some("w1/e2"), true),
            reached: false,
            typed: false,
        },
        Row {
            what: "a tap that moves nothing, as the focus arrives from nowhere",
            before: &[(None, false), (Some("w1/e2"), true)],
            after: (Some("w1/e2"), true),
            reached: false,
            typed: false,
        },
        Row {
            what: "a tap that takes the focus from everything",
            before: &[(Some("w1/e2"), true)],
            after: (None, true),
            reached: false,
            typed: false,
        },
    ];
    for Row {
        what,
        before,
        after,
        reached,
        typed,
    } in rows
    {
        let log = Arc::new(CrossThreadMutex::new(Vec::new()));
        let agent = point_agent(before, after, reached, Arc::clone(&log));
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let text = json!({
            "target": { "point": { "window": "w1", "at": { "x": 4.0, "y": 4.0 } } },
            "text": "hi",
            "mode": "insert",
            "timeout_ms": 100,
        });
        let answer = driver.call_value(method::ElementTypeText::NAME, text);
        if typed {
            answer.unwrap_or_else(|error| panic!("{what}: {error:?}"));
            assert_eq!(*log.lock(), ["pointer", "text"], "{what}");
        } else {
            let Err(Error::NotActionable { failed, effect, .. }) = &answer else {
                panic!("{what}: {answer:?}");
            };
            assert_eq!(*failed, Some(ActionabilityCheck::Focused), "{what}");
            let effect = effect.as_ref().map(|effect| effect.kind);
            assert_eq!(effect, Some(EffectKind::Incidental), "{what}");
            assert_eq!(*log.lock(), ["pointer"], "{what}");
        }
    }
}

/// An agent of one window that says where its focus is as the row of
/// [`text_at_a_point_goes_where_its_tap_put_the_focus`] does; the input it plays goes to `log`.
fn point_agent(
    before: &'static [Shown],
    after: Shown,
    reached: bool,
    log: Arc<CrossThreadMutex<Vec<&'static str>>>,
) -> ScriptedAgent {
    let mut looks = 0;
    let mut shown = before[0];
    ScriptedAgent::start(
        &[
            method::WindowEnvironment::NAME,
            method::ElementActionability::NAME,
            method::ElementLocate::NAME,
            method::WaitUntil::NAME,
            method::InputInject::NAME,
        ],
        Box::new(move |name, params| match name {
            "element.locate" => {
                let element = if params["locator"]["state"]["focused"] == true {
                    shown = if log.lock().is_empty() {
                        before[looks.min(before.len() - 1)]
                    } else {
                        after
                    };
                    looks += 1;
                    shown.0
                } else {
                    Some("w1/e1")
                };
                let found = element.map(|element| {
                    let id = element.trim_start_matches("w1/");
                    let node = json!({ "id": id, "role": "group", "native_role": "Group" });
                    json!({ "element": element, "revision": 1, "node": node })
                });
                Reply::Result(json!({
                    "matches": found.into_iter().collect::<Vec<_>>(),
                    "count": usize::from(element.is_some()),
                }))
            }
            "element.actionability" => {
                let mut facts = json!({
                    "attached": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                    "visible": true,
                    "stable": true,
                    "enabled": true,
                    "receives": reached,
                    "point": { "x": 4.0, "y": 4.0 },
                    "revision": 1,
                });
                let (focused, drawn) = shown;
                if drawn {
                    let holds = focused.is_some_and(|focused| params["element"] == focused);
                    facts["focus"] = json!(if holds { "within" } else { "elsewhere" });
                    facts["editable"] = json!(holds);
                }
                Reply::Result(facts)
            }
            "wait.until" => {
                std::thread::sleep(Duration::from_millis(5));
                Reply::Result(json!({
                    "end": "satisfied",
                    "frames": 1,
                    "observation": { "revision": 1, "count": 0 },
                }))
            }
            "input.inject" => {
                let played = params.to_string();
                let kinds = ["pointer", "text", "key"];
                let kind = kinds.into_iter().find(|kind| played.contains(kind));
                log.lock().push(kind.expect("a kind of input"));
                ran()
            }
            _ => environment(Platform::Linux),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// The chord that selects all is the window's: a Mac's fields select with the Command key.
#[test]
fn the_chord_that_selects_all_follows_the_windows_conventions() {
    for (platform, modifier) in [
        (Platform::Macos, "Meta"),
        (Platform::Ios, "Meta"),
        (Platform::Linux, "Control"),
    ] {
        let played = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&played);
        let agent = ScriptedAgent::start(
            &[method::WindowEnvironment::NAME, method::InputInject::NAME],
            Box::new(move |name, params| {
                if name == method::InputInject::NAME {
                    log.lock().push(params.clone());
                    return Reply::Result(
                        json!({ "via": "synthetic", "effect": { "kind": "ran" } }),
                    );
                }
                environment(platform)
            }),
        )
        .expect("the stand-in binds its endpoint");
        let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        let typed = json!({
            "target": { "point": { "window": "w1", "at": { "x": 4.0, "y": 4.0 } } },
            "text": "hi",
        });
        driver
            .call_value(method::ElementTypeText::NAME, typed)
            .unwrap_or_else(|error| panic!("{platform:?}: {error:?}"));
        let played = played.lock();
        assert_eq!(played.len(), 3, "a tap, a chord, a text: {played:?}");
        let chord = played[1].to_string();
        for other in ["Meta", "Control"] {
            assert_eq!(
                chord.contains(other),
                other == modifier,
                "{platform:?}: {chord}"
            );
        }
    }
}

#[test]
fn a_scenario_written_for_another_window_size_refuses_to_run() {
    let probe = Probe::default();
    let mut driver =
        Driver::launch(counter(&probe).window_size(640, 480)).expect("the headless app starts");
    let refused = driver.declare(Scenario::new("drop").window(WindowSpec::new(800.0, 600.0, 1.0)));
    match refused {
        Err(Error::InvalidArgument { ref message, .. }) => assert!(
            message.contains("800 x 600") && message.contains("640 x 480"),
            "it names what was expected and what the app has: {message}"
        ),
        other => panic!("{other:?}"),
    }
    let other_scale =
        driver.declare(Scenario::new("drop").window(WindowSpec::new(640.0, 480.0, 2.0)));
    assert!(
        matches!(other_scale, Err(Error::InvalidArgument { .. })),
        "{other_scale:?}"
    );
    driver
        .declare(Scenario::new("drop").window(WindowSpec::new(640.0, 480.0, 1.0)))
        .expect("the window it is written for");
}

#[test]
fn os_input_without_a_guard_runs_only_where_it_is_isolated() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    for (isolation, admitted) in [
        (Isolation::Shared, false),
        (Isolation::Xvfb, true),
        (Isolation::Emulator, true),
    ] {
        let (lane, log) = ScriptedLane::new(isolation);
        let mut driver = Driver::launch(counter(&probe))
            .expect("the headless app starts")
            .with_os_input_lock(dir.path().join(format!("{}.lock", isolation.name())))
            .with_input_policy(InputPolicy::require(InputPath::Os))
            .with_lane(lane)
            .expect("the lane starts");
        let tapped = driver
            .main_window()
            .expect("a window")
            .act::<method::ElementTap>(TapParams::new(Locator::identifier("increment")));
        if admitted {
            assert_eq!(tapped.expect("an isolated run").via, InputPath::Os);
            assert!(
                matches!(log.sent().first(), Some(OsEvent::PointerMove { .. })),
                "the lane sent the tap"
            );
        } else {
            match tapped {
                Err(Error::NotSupported {
                    capability: Some(ref capability),
                    ref message,
                    ..
                }) => {
                    assert_eq!(capability, "user_activity_guard");
                    assert!(message.contains("Xvfb"), "it names where to run: {message}");
                }
                other => panic!("{isolation:?}: {other:?}"),
            }
            assert!(
                log.sent().is_empty(),
                "nothing was sent on the shared desktop"
            );
            assert!(
                driver.take_announcements().is_empty(),
                "a refused run announces nothing"
            );
        }
    }
}

#[test]
fn a_lane_is_admitted_by_its_guard_and_where_its_input_lands_at_every_send() {
    let an_event = || OsEvent::KeyDown("a".to_owned());
    let rows = [
        (
            "in process, even guarded",
            Isolation::InProcess,
            true,
            Some("os_input"),
        ),
        (
            "shared, unguarded",
            Isolation::Shared,
            false,
            Some("user_activity_guard"),
        ),
        ("shared, guarded", Isolation::Shared, true, None),
        ("an emulator, unguarded", Isolation::Emulator, false, None),
        (
            "a device in someone's hands, unguarded",
            Isolation::Device,
            false,
            Some("user_activity_guard"),
        ),
        ("a device, guarded", Isolation::Device, true, None),
    ];
    for (row, isolation, guarded, refused) in rows {
        let (lane, log) = ScriptedLane::new(isolation);
        let mut lane = if guarded { lane.guarded() } else { lane };
        let sent = lane::send_guarded(&mut lane, &[an_event()]);
        match (refused, sent) {
            (None, Ok(())) => assert_eq!(log.sent().len(), 1, "{row}"),
            (
                Some(expected),
                Err(Error::NotSupported {
                    capability: Some(capability),
                    ..
                }),
            ) => {
                assert_eq!(capability, expected, "{row}");
                assert!(log.sent().is_empty(), "{row}: nothing was sent");
            }
            (expected, sent) => panic!("{row}: expected refusal {expected:?}, got {sent:?}"),
        }
    }
}

/// A run that ends early and then cannot release what it pressed answers with what stays held,
/// keeping why it ended as the first failure its verdict comes from: the person hears of the key
/// left down, and a run they interrupted stays cannot-verify.
#[test]
fn input_left_held_is_named_whatever_ended_the_run() {
    let an_event = || OsEvent::KeyDown("a".to_owned());
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane
        .foreign_input_after(1, "a mouse move")
        .failing_releases(1);
    match lane::send_guarded(&mut lane, &[an_event(), an_event()]) {
        Err(error @ Error::ReleaseFailed { .. }) => {
            assert!(error.is_cannot_verify(), "{error}");
            let Error::ReleaseFailed { held, message, .. } = error else {
                unreachable!("matched above");
            };
            assert_eq!(held, vec!["Control".to_owned()]);
            assert!(message.contains("a mouse move"), "{message}");
        }
        other => panic!("expected what stays held, got {other:?}"),
    }
    // A run that ends early and releases everything still answers why it ended.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.foreign_input_after(1, "a mouse move");
    match lane::send_guarded(&mut lane, &[an_event(), an_event()]) {
        Err(Error::PartlySent { first, .. }) => {
            assert!(matches!(*first, Error::InterruptedByUser { .. }), "{first}");
        }
        other => panic!("expected what the person interrupted, got {other:?}"),
    }
}

/// Whatever panics in a run, a lane's event, its guard or the release, the lane lets go before the
/// panic goes on to its caller, which gets the first one.
#[test]
fn a_run_that_panics_lets_go_before_the_panic_goes_on() {
    /// Panics at the steps it is told to, and keeps the steps it took.
    struct Panicking {
        at: &'static [&'static str],
        steps: Vec<&'static str>,
    }

    impl Panicking {
        fn step(&mut self, step: &'static str) {
            self.steps.push(step);
            assert!(!self.at.contains(&step), "{step} panics");
        }
    }

    impl ActivityGuard for Panicking {
        fn arm(&mut self) -> flui_driver::Result<()> {
            Ok(())
        }

        fn foreign_input(&mut self) -> Option<ForeignInput> {
            None
        }

        fn disarm(&mut self) {
            self.step("disarm");
        }
    }

    impl Lane for Panicking {
        fn name(&self) -> &'static str {
            "panicking"
        }

        fn capabilities(&self) -> LaneCapabilities {
            LaneCapabilities::new(Vec::new(), true, Isolation::Xvfb, PositionFidelity::Exact)
        }

        fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
            Some(self)
        }

        fn send(&mut self, _event: &OsEvent) -> flui_driver::Result<()> {
            self.step("send");
            Ok(())
        }

        fn release_all(&mut self) -> flui_driver::Result<()> {
            self.step("release");
            Ok(())
        }
    }

    // A release that panicked is tried once more.
    let rows: [(&[&str], &str, &[&str]); 5] = [
        (&["send"], "send panics", &["send", "disarm", "release"]),
        (&["disarm"], "disarm panics", &["send", "disarm", "release"]),
        (
            &["send", "disarm"],
            "send panics",
            &["send", "disarm", "release"],
        ),
        (
            &["release"],
            "release panics",
            &["send", "disarm", "release", "release"],
        ),
        (
            &["send", "disarm", "release"],
            "send panics",
            &["send", "disarm", "release", "release"],
        ),
    ];
    for (at, first, steps) in rows {
        let mut lane = Panicking {
            at,
            steps: Vec::new(),
        };
        let key = [OsEvent::KeyDown("a".to_owned())];
        let panicked = flui_foundation::panic::catch(|| lane::send_guarded(&mut lane, &key))
            .expect_err("the panic goes on");
        assert_eq!(panicked.text(), Some(first), "{at:?}");
        assert_eq!(lane.steps, steps, "{at:?}");
    }
}

/// A pause is waited out by the run, whole, unless a person uses the desktop in the middle of it.
#[test]
fn a_pause_is_waited_out_unless_a_person_comes() {
    /// Sees a person at the look it is told to.
    struct Watching {
        looks: usize,
        person_at: Option<usize>,
    }

    impl ActivityGuard for Watching {
        fn arm(&mut self) -> flui_driver::Result<()> {
            Ok(())
        }

        fn foreign_input(&mut self) -> Option<ForeignInput> {
            self.looks += 1;
            (self.person_at == Some(self.looks)).then(|| ForeignInput::new("a mouse move"))
        }

        fn disarm(&mut self) {}
    }

    impl Lane for Watching {
        fn name(&self) -> &'static str {
            "watching"
        }

        fn capabilities(&self) -> LaneCapabilities {
            LaneCapabilities::new(Vec::new(), true, Isolation::Shared, PositionFidelity::Exact)
        }

        fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
            Some(self)
        }

        fn send(&mut self, event: &OsEvent) -> flui_driver::Result<()> {
            panic!("a pause is not the lane's to wait out: {event:?}");
        }

        fn release_all(&mut self) -> flui_driver::Result<()> {
            Ok(())
        }
    }

    let run = |person_at, pause| {
        let mut lane = Watching {
            looks: 0,
            person_at,
        };
        let started = Instant::now();
        let ran = lane::send_guarded(&mut lane, &[OsEvent::Pause(pause)]);
        (ran, started.elapsed())
    };
    let pause = Duration::from_millis(120);
    let (ran, took) = run(None, pause);
    ran.expect("nobody came");
    assert!(took >= pause, "waited out: {took:?}");
    let (ran, took) = run(Some(4), Duration::from_mins(10));
    assert!(
        matches!(ran, Err(Error::InterruptedByUser { .. })),
        "{ran:?}"
    );
    assert!(
        took < Duration::from_mins(1),
        "ended by the person: {took:?}"
    );
}

/// Whatever ends a run once an input of it reached the device says how many events went out, on
/// every lane: the guard's interruption between events, the guard's look after the last one, a
/// release that fails after every event went out, and an event cut part way come as
/// `PartlySent`, with the typed count and no retry. The count holds every event taken whole, a
/// move and a pause included, and the failing event where part of it went out; moves and pauses
/// alone are no input that reached the device.
#[test]
fn a_run_ended_after_an_event_went_out_says_how_many_on_every_lane() {
    use flui_driver::protocol::act::{EffectKind, EffectUnit};
    use flui_driver::protocol::error::Retry;

    let key = |name: &str| {
        [
            OsEvent::KeyDown(name.to_owned()),
            OsEvent::KeyUp(name.to_owned()),
        ]
    };
    let partly = |error: &Error, sent: u32, total: u32| {
        assert!(matches!(error, Error::PartlySent { .. }), "{error:?}");
        let effect = error.effect().expect("an effect");
        assert_eq!(
            (effect.kind, effect.sent, effect.total, effect.unit),
            (
                EffectKind::Partial,
                Some(sent),
                Some(total),
                Some(EffectUnit::Event)
            )
        );
        assert_eq!(error.retry(), Retry::Never);
    };
    // Interrupted between the key's press and its release.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.foreign_input_after(1, "a key");
    let refused = lane::send_guarded(&mut lane, &key("a")).expect_err("interrupted");
    partly(&refused, 1, 2);
    assert!(refused.is_cannot_verify(), "{refused}");
    // Interrupted after the last event.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.foreign_input_after(2, "a key");
    let refused = lane::send_guarded(&mut lane, &key("a")).expect_err("interrupted");
    partly(&refused, 2, 2);
    // Every event went out, and the release failed.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().failing_releases(1);
    let refused = lane::send_guarded(&mut lane, &key("a")).expect_err("held");
    partly(&refused, 2, 2);
    // A tap, its move and its pause included, went out whole, and the release failed.
    let at = DevicePoint::new(10, 10);
    let tap = [
        OsEvent::PointerMove {
            pointer: "touch".to_owned(),
            device: PointerDevice::Touch,
            to: at,
        },
        OsEvent::PointerDown {
            pointer: "touch".to_owned(),
            device: PointerDevice::Touch,
            button: PointerButton::Primary,
            at,
        },
        OsEvent::Pause(Duration::from_millis(1)),
        OsEvent::PointerUp {
            pointer: "touch".to_owned(),
            device: PointerDevice::Touch,
            button: PointerButton::Primary,
            at,
        },
    ];
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().failing_releases(1);
    let refused = lane::send_guarded(&mut lane, &tap).expect_err("held");
    partly(&refused, 4, 4);
    // Interrupted after the tap's press: its move and its press went out.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.foreign_input_after(2, "a touch");
    let refused = lane::send_guarded(&mut lane, &tap).expect_err("interrupted");
    partly(&refused, 2, 4);
    // Text cut after two of its keystrokes, after a key that went out whole: the cut text is an
    // event partly sent, counted with the key's two.
    let mut run = key("a").to_vec();
    run.push(OsEvent::Text("hello".to_owned()));
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().losing_focus_after_keystrokes(2);
    let refused = lane::send_guarded(&mut lane, &run).expect_err("the focus went");
    partly(&refused, 3, 3);
    assert!(
        matches!(&refused, Error::PartlySent { first, .. } if matches!(**first, Error::NotForeground { .. })),
        "{refused:?}"
    );
    // The same text cut before its first keystroke, with nothing before it: nothing went out.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().losing_focus_after_keystrokes(0);
    let refused = lane::send_guarded(&mut lane, &[OsEvent::Text("hello".to_owned())])
        .expect_err("the focus went");
    assert!(
        matches!(refused, Error::NotForeground { .. }),
        "{refused:?}"
    );
    assert!(!refused.may_have_run());
    // A person took the focus as the text was typed: the run ends as theirs, not as an app that
    // lost it.
    for (keystrokes, sent) in [(2, Some(1)), (0, None)] {
        let (lane, _log) = ScriptedLane::new(Isolation::Shared);
        let mut lane = lane
            .losing_focus_after_keystrokes(keystrokes)
            .focus_taken_by("a mouse button");
        let refused = lane::send_guarded(&mut lane, &[OsEvent::Text("hello".to_owned())])
            .expect_err("the person took the focus");
        assert!(refused.is_cannot_verify(), "{refused:?}");
        assert!(refused.to_string().contains("a mouse button"), "{refused}");
        match sent {
            Some(sent) => partly(&refused, sent, 1),
            None => assert!(!refused.may_have_run(), "{refused:?}"),
        }
    }
    // One budget across two text events: the second is cut after its first keystroke.
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().losing_focus_after_keystrokes(3);
    let refused = lane::send_guarded(
        &mut lane,
        &[
            OsEvent::Text("ab".to_owned()),
            OsEvent::Text("cd".to_owned()),
        ],
    )
    .expect_err("the focus went in the second text");
    partly(&refused, 2, 2);
    // A scripted OS that hangs answers before any keystroke: the timeout, nothing typed or
    // logged.
    let (lane, log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane
        .guarded()
        .hanging_sends()
        .losing_focus_after_keystrokes(2);
    let refused = lane::send_guarded(&mut lane, &[OsEvent::Text("hello".to_owned())])
        .expect_err("the OS hangs");
    assert!(matches!(refused, Error::Timeout { .. }), "{refused:?}");
    assert_eq!(log.sent(), Vec::<OsEvent>::new());
    // Only a move went out before the interruption: nothing that acts was sent.
    let moved = tap[0].clone();
    let (lane, _log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.foreign_input_after(1, "a key");
    let refused = lane::send_guarded(&mut lane, &[moved.clone(), moved]).expect_err("interrupted");
    assert!(
        matches!(refused, Error::InterruptedByUser { .. }),
        "{refused:?}"
    );
    assert!(!refused.may_have_run());
}

#[test]
fn an_rtl_windows_button_is_aimed_at_from_the_surfaces_physical_left() {
    use flui_foundation::TextDirection;
    use flui_widgets::{Directionality, RawButton, Row, Text};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let (lane, log) = ScriptedLane::new(Isolation::Shared);
    let mut driver = Driver::launch(Launch::headless(|| {
        Directionality::new(
            TextDirection::Rtl,
            Row::new((
                RawButton::new(Text::new("First"))
                    .identifier("first")
                    .on_pressed(|_| {}),
                RawButton::new(Text::new("Second")).on_pressed(|_| {}),
            )),
        )
    }))
    .expect("the headless app starts")
    .with_os_input_lock(dir.path().join("os-input.lock"))
    .with_input_policy(InputPolicy::require(InputPath::Os))
    .with_lane(lane.guarded())
    .expect("the lane starts");
    let point = point_of(&mut driver, "first").expect("the first button");
    let mut window = driver.main_window().expect("a window");
    assert!(
        point.x > 400.0,
        "an RTL row puts its first child on the right: {point:?}"
    );
    window
        .act::<method::ElementTap>(TapParams::new(Locator::identifier("first")))
        .expect("an OS tap");
    let first_move = log.sent().into_iter().find_map(|event| match event {
        OsEvent::PointerMove { to, .. } => Some(to),
        _ => None,
    });
    // The scripted lane's screen is the surface, at scale 1: the device pixel is the point's.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a point inside an 800 by 600 surface"
    )]
    let expected = (point.x.floor() as i32, point.y.floor() as i32);
    assert_eq!(
        first_move.map(|to| (to.x, to.y)),
        Some(expected),
        "the OS path maps the point the app published, with no mirroring"
    );
}

/// A sequence the lane says it cannot send is refused before its guard arms and before any event
/// goes out, as a lane refuses a key it has no code for or a shell hotkey.
#[test]
fn a_sequence_the_lane_cannot_send_is_refused_before_any_event() {
    let (lane, log) = ScriptedLane::new(Isolation::Shared);
    let mut lane = lane.guarded().refusing("os_shell_hotkey");
    let events = [
        OsEvent::KeyDown("Meta".into()),
        OsEvent::KeyUp("Meta".into()),
    ];
    let refused = lane::send_guarded(&mut lane, &events);
    assert!(
        matches!(
            &refused,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "os_shell_hotkey"
        ),
        "{refused:?}"
    );
    assert!(log.sent().is_empty(), "nothing was sent");
    assert_eq!(log.arms(), 0, "the guard never armed");
    assert_eq!(log.releases(), 0, "nothing was pressed to release");
}

/// A scripted agent whose hello serves `element.tap`, answering it after `delay`, and the
/// methods it was asked.
fn serving_taps(delay: Duration) -> (ScriptedAgent, Arc<CrossThreadMutex<Vec<String>>>) {
    let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementLocate::NAME,
            method::ElementTap::NAME,
        ],
        Box::new(move |name, _| {
            log.lock().push(name.to_owned());
            match name {
                "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
                "element.tap" => {
                    std::thread::sleep(delay);
                    Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } }))
                }
                _ => Reply::Error(ErrorObject::new(ErrorCode::NotFound, "nothing matches")),
            }
        }),
    )
    .expect("the stand-in binds its endpoint");
    (agent, asked)
}

fn tap_increment() -> TapParams {
    TapParams::new(Target::Locator(Locator::identifier("increment")))
}

/// A gesture the app's agent lists in its hello goes to the agent, unless the call or the
/// session asks for the `os` path, which the driver composes with its lane; the capabilities list
/// a served gesture once and the driver's compositions of the rest.
#[test]
fn a_gesture_the_agent_serves_goes_to_it_except_on_the_os_path() {
    let (agent, asked) = serving_taps(Duration::ZERO);
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");

    let capabilities = driver.capabilities();
    let listed = |name: &str| {
        capabilities
            .methods
            .iter()
            .filter(|method| method.as_str() == name)
            .count()
    };
    assert_eq!(listed(method::ElementTap::NAME), 1, "{capabilities:?}");
    assert_eq!(
        listed(method::ElementDoubleTap::NAME),
        1,
        "{capabilities:?}"
    );

    let tapped = driver
        .call::<method::ElementTap>(tap_increment())
        .expect("the agent answers the tap");
    assert_eq!(tapped.via, InputPath::Synthetic);
    let taps = |asked: &CrossThreadMutex<Vec<String>>| {
        asked
            .lock()
            .iter()
            .filter(|name| name.as_str() == method::ElementTap::NAME)
            .count()
    };
    assert_eq!(taps(&asked), 1, "the served tap went to the agent");

    let mut on_os = tap_increment();
    on_os.options.via = Some(InputPolicy::require(InputPath::Os));
    let composed = driver.call::<method::ElementTap>(on_os);
    assert!(composed.is_err(), "the session has no lane: {composed:?}");
    driver.set_input_policy(InputPolicy::require(InputPath::Os));
    let composed = driver.call::<method::ElementTap>(tap_increment());
    assert!(composed.is_err(), "the session has no lane: {composed:?}");
    assert_eq!(
        taps(&asked),
        1,
        "a tap on the `os` path, the call's or the session's, is the driver's"
    );
}

/// The driver waits for a served gesture as long as its act may hold, past its own reply bound:
/// an agent that answers a tap after the bound but within the tap's timeout is answered.
#[test]
fn a_served_gesture_is_waited_for_as_long_as_its_act_may_hold() {
    // The attached driver waits 15 s past what the app may hold a request for.
    let (agent, _asked) = serving_taps(Duration::from_secs(17));
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let mut tap = tap_increment();
    tap.options.timeout_ms = Some(10_000);
    let tapped = driver
        .call::<method::ElementTap>(tap)
        .expect("the tap's act timeout extends the reply's deadline");
    assert_eq!(tapped.via, InputPath::Synthetic);
}

/// The app may hold a semantics action until its element is there, so its answer is waited for that much
/// longer too.
#[test]
fn a_semantics_action_is_waited_for_as_long_as_it_may_be_held() {
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::ElementPerformAction::NAME],
        Box::new(|name, _| {
            if name == method::WindowList::NAME {
                return Reply::Result(json!({ "windows": ["w1"] }));
            }
            std::thread::sleep(Duration::from_millis(600));
            Reply::Result(json!({ "via": "semantic", "effect": { "kind": "ran" } }))
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    driver.set_reply_budget(Duration::from_millis(300));
    let press = ActParams::new(Locator::identifier("increment"), ActionName::Invoke);
    let pressed = driver
        .call::<method::ElementPerformAction>(press.timeout_ms(10_000))
        .expect("the act's timeout extends the reply's deadline");
    assert_eq!(pressed.via, InputPath::Semantic);
}

/// A gesture asked of a window, on a locator or at a point, goes to the app's agent
/// whole on the synthetic path when the agent serves it: the driver neither locates, checks
/// actionability nor injects.
#[test]
fn a_windows_gesture_on_the_synthetic_path_is_sent_to_the_agent_not_composed() {
    let (agent, asked) = serving_taps(Duration::ZERO);
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let window = "w1".parse::<WindowId>().expect("a window handle");
    let tapped = driver
        .window(window)
        .act::<method::ElementTap>(
            TapParams::new(Locator::identifier("increment"))
                .options(GestureOptions::default().via(InputPolicy::prefer(InputPath::Synthetic))),
        )
        .expect("the agent answers the tap");
    assert_eq!(tapped.via, InputPath::Synthetic);
    driver
        .window(window)
        .tap_at(LogicalPoint::new(4.0, 4.0))
        .expect("the agent answers a tap at a point");
    let asked = asked.lock();
    assert_eq!(
        asked
            .iter()
            .filter(|name| name.as_str() == method::ElementTap::NAME)
            .count(),
        2,
        "{asked:?}"
    );
    assert!(
        asked.iter().all(|name| {
            name.as_str() != method::ElementLocate::NAME
                && name.as_str() != method::ElementActionability::NAME
                && name.as_str() != method::InputInject::NAME
        }),
        "nothing of the composition was asked: {asked:?}"
    );
}

/// A scripted agent whose hello serves every gesture, answering each that it ran, and the
/// methods it was asked.
fn serving_every_gesture() -> (ScriptedAgent, Arc<CrossThreadMutex<Vec<String>>>) {
    let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementTap::NAME,
            method::ElementDoubleTap::NAME,
            method::ElementLongPress::NAME,
            method::ElementDragTo::NAME,
            method::ElementSwipe::NAME,
            method::ElementFling::NAME,
            method::ElementPinch::NAME,
            method::ElementScrollIntoView::NAME,
            method::ElementTypeText::NAME,
            method::ElementPressKeys::NAME,
        ],
        Box::new(move |name, _| {
            log.lock().push(name.to_owned());
            match name {
                "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
                _ => Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } })),
            }
        }),
    )
    .expect("the stand-in binds its endpoint");
    (agent, asked)
}

/// Each gesture sends the agent that serves it its own method, whole: a
/// swipe is `element.swipe` and a fling `element.fling`, and nothing of a composition (a locate,
/// an actionability read, an injection) is asked.
#[test]
fn each_gesture_the_agent_serves_reaches_it_as_its_own_method() {
    use flui_driver::protocol::input::Direction;

    let (agent, asked) = serving_every_gesture();
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let window = "w1".parse::<WindowId>().expect("a window handle");
    let mut window = driver.window(window);
    let on = || Locator::identifier("increment");
    let by = GestureOptions::default().via(InputPolicy::prefer(InputPath::Synthetic));
    let up = SwipeParams::new(on(), Direction::Up).options(by);
    let calls: [(&str, Result<ActOutcome, Error>); 10] = [
        (
            method::ElementTap::NAME,
            window.act::<method::ElementTap>(TapParams::new(on()).options(by)),
        ),
        (
            method::ElementDoubleTap::NAME,
            window.act::<method::ElementDoubleTap>(TapParams::new(on()).options(by)),
        ),
        (
            method::ElementLongPress::NAME,
            window.act::<method::ElementLongPress>(LongPressParams::new(on()).options(by)),
        ),
        (
            method::ElementDragTo::NAME,
            window.act::<method::ElementDragTo>(DragParams::new(on(), on()).options(by)),
        ),
        (
            method::ElementSwipe::NAME,
            window.act::<method::ElementSwipe>(up.clone()),
        ),
        (
            method::ElementFling::NAME,
            window.act::<method::ElementFling>(up),
        ),
        (
            method::ElementPinch::NAME,
            window.act::<method::ElementPinch>(PinchParams::new(on(), 2.0).options(by)),
        ),
        (
            method::ElementScrollIntoView::NAME,
            window
                .act::<method::ElementScrollIntoView>(ScrollIntoViewParams::new(on()).options(by)),
        ),
        (
            method::ElementTypeText::NAME,
            window.act::<method::ElementTypeText>(TypeTextParams::new(on(), "a").options(by)),
        ),
        (
            method::ElementPressKeys::NAME,
            window.act::<method::ElementPressKeys>(PressKeysParams::on(on(), ["a"]).options(by)),
        ),
    ];
    let asked = asked.lock();
    let gestures: Vec<&str> = asked
        .iter()
        .map(String::as_str)
        .filter(|name| *name != method::WindowList::NAME)
        .collect::<Vec<&str>>();
    let sent: Vec<&str> = calls.iter().map(|(name, _)| *name).collect::<Vec<&str>>();
    assert_eq!(
        gestures, sent,
        "each entry sent its own method, and only it"
    );
    for (name, answer) in calls {
        let outcome = answer.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(outcome.via, InputPath::Synthetic, "{name}");
    }
}

/// `element.scroll_into_view` is a semantics action: composed by the driver, a call that
/// requires another path is refused naming it, before the agent is asked anything.
#[test]
fn a_composed_scroll_into_view_refuses_a_path_it_has_no_form_on() {
    let (agent, asked) = serving_taps(Duration::ZERO);
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    for path in [InputPath::Synthetic, InputPath::Os] {
        let mut params: flui_driver::protocol::input::ScrollIntoViewParams =
            serde_json::from_value(json!({ "target": { "locator": { "identifier": "row" } } }))
                .expect("scroll into view reads");
        params.options.via = Some(InputPolicy::require(path));
        let refused = driver.call::<method::ElementScrollIntoView>(params);
        assert!(
            matches!(
                &refused,
                Err(Error::NotSupported { capability: Some(capability), .. })
                    if *capability == format!("{}_input", path.name())
            ),
            "{path:?}: {refused:?}"
        );
    }
    let asked = asked.lock();
    assert!(
        asked
            .iter()
            .all(|name| name.as_str() == method::WindowList::NAME),
        "nothing was located or acted on: {asked:?}"
    );
}

/// One request the agent heard: its method and the `via` it carried.
type Asked = (String, Option<InputPolicy>);

/// A scripted agent whose hello serves `element.tap`, `element.long_press` and
/// `element.scroll_until_visible`, answering each that it ran synthetically, and each method it was asked
/// with the `via` it was asked with.
fn recording_via() -> (ScriptedAgent, Arc<CrossThreadMutex<Vec<Asked>>>) {
    let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[
            method::WindowList::NAME,
            method::ElementTap::NAME,
            method::ElementLongPress::NAME,
            method::ElementScrollUntilVisible::NAME,
        ],
        Box::new(move |name, params| {
            let via = params
                .get("via")
                .map(|via| serde_json::from_value::<InputPolicy>(via.clone()).expect("a policy"));
            log.lock().push((name.to_owned(), via));
            match name {
                "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
                _ => Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } })),
            }
        }),
    )
    .expect("the stand-in binds its endpoint");
    (agent, asked)
}

fn a_long_press() -> flui_driver::protocol::input::LongPressParams {
    serde_json::from_value(json!({ "target": { "locator": { "identifier": "row" } } }))
        .expect("a long press reads")
}

fn a_scroll_until() -> flui_driver::protocol::input::ScrollUntilVisibleParams {
    serde_json::from_value(json!({
        "target": { "locator": { "identifier": "list" } },
        "until": { "identifier": "row" },
    }))
    .expect("a scroll until reads")
}

/// The method the agent was asked last, and its `via`.
fn last_asked(asked: &CrossThreadMutex<Vec<Asked>>) -> Option<Asked> {
    asked.lock().last().cloned()
}

/// The driver chooses a served gesture's path, and the agent, which knows no session, receives it
/// as the gesture's `via`: a session that requires the semantic path has it required in the app,
/// and a gesture with no semantic form is refused before the agent hears of it, as the agent
/// refuses it.
#[test]
fn a_session_that_requires_a_path_has_it_required_by_the_agent() {
    let (agent, asked) = recording_via();
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let refused_semantic = |answer: &Result<ActOutcome, Error>| {
        matches!(
            answer,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "semantic_input"
        )
    };

    driver.set_input_policy(InputPolicy::require(InputPath::Semantic));
    driver
        .call::<method::ElementTap>(tap_increment())
        .expect("the agent answers the tap");
    assert_eq!(
        last_asked(&asked),
        Some((
            method::ElementTap::NAME.to_owned(),
            Some(InputPolicy::require(InputPath::Semantic))
        )),
        "a tap has a semantic form: the session's requirement reaches the agent"
    );
    let before = asked.lock().len();
    let pressed = driver.call::<method::ElementLongPress>(a_long_press());
    assert!(refused_semantic(&pressed), "{pressed:?}");
    let scrolled = driver.call::<method::ElementScrollUntilVisible>(a_scroll_until());
    assert!(refused_semantic(&scrolled), "{scrolled:?}");
    assert_eq!(
        asked.lock().len(),
        before,
        "a gesture with no semantic form is refused before the agent is asked"
    );
}

/// A session that prefers `os` with no lane falls back to synthetic, as `choose_path` says, and a
/// gesture the agent serves is then the agent's, which composes it with the window's own settings
/// rather than the driver's windowless defaults.
#[test]
fn a_session_that_prefers_os_with_no_lane_has_the_agent_play_its_gestures() {
    let (agent, asked) = recording_via();
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let synthetic = Some(InputPolicy::prefer(InputPath::Synthetic));

    driver.set_input_policy(InputPolicy::prefer(InputPath::Os));
    driver
        .call::<method::ElementLongPress>(a_long_press())
        .expect("the agent answers the long press");
    assert_eq!(
        last_asked(&asked),
        Some((method::ElementLongPress::NAME.to_owned(), synthetic)),
    );
    driver
        .call::<method::ElementScrollUntilVisible>(a_scroll_until())
        .expect("the agent answers the scroll");
    assert_eq!(
        last_asked(&asked),
        Some((
            method::ElementScrollUntilVisible::NAME.to_owned(),
            synthetic
        ))
    );
}

/// A counter whose session sends every input by the OS path through a guarded scripted lane on
/// the shared desktop, its lock at `dir`'s `os-input.lock`.
fn on_the_os_path(probe: &Probe, dir: &tempfile::TempDir) -> (Driver, LaneLog) {
    let (lane, log) = ScriptedLane::new(Isolation::Shared);
    let driver = Driver::launch(counter(probe))
        .expect("the headless app starts")
        .with_os_input_lock(dir.path().join("os-input.lock"))
        .with_input_policy(InputPolicy::require(InputPath::Os))
        .with_lane(lane.guarded())
        .expect("the lane starts");
    (driver, log)
}

/// `count` moves of a mouse that name no duration.
fn moves(count: u32) -> ActionSequence {
    ActionSequence::new(vec![InputSource::Pointer {
        id: "p".to_owned(),
        device: PointerDevice::Mouse,
        actions: (0..count)
            .map(|step| PointerAction::Move {
                to: LogicalPoint::new(5.0 + f64::from(step % 10), 5.0),
                duration_ms: 0,
                pressure: None,
            })
            .collect(),
    }])
}

/// With no scenario to name its duration, the announcement states how long the events play: a
/// move that names no duration plays for a step, which the sequence's own span does not count.
#[test]
fn an_announcement_with_no_scenario_states_how_long_its_events_play() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let (mut driver, log) = on_the_os_path(&probe, &dir);
    let moves = moves(200);
    assert_eq!(moves.span(), Duration::ZERO);
    let mut window = driver.main_window().expect("a window");
    let performed = window.perform(moves).expect("the moves are sent");
    assert_eq!(performed.via, InputPath::Os);
    let announced = driver.take_announcements();
    let [line] = announced.as_slice() else {
        panic!("announced once: {announced:?}");
    };
    assert!(
        line.contains("mouse") && line.contains("about 3 s"),
        "200 steps of 16 ms play for 3.2 s: {line}"
    );
    assert_ne!(log.sent().len(), 0, "the moves were sent");
}

/// Input no OS lane sends is refused before the desktop is locked, the window located or the run
/// announced: the next session takes the lock at once.
#[test]
fn input_no_lane_sends_is_refused_before_the_desktop_is_locked() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let (mut driver, log) = on_the_os_path(&probe, &dir);
    let line_scroll = ActionSequence::new(vec![InputSource::Wheel {
        id: "w".to_owned(),
        actions: vec![WheelAction::Scroll {
            at: LogicalPoint::new(5.0, 5.0),
            delta_x: 0.0,
            delta_y: 3.0,
            unit: ScrollUnit::Line,
            precision: ScrollPrecision::Unknown,
            phase: None,
        }],
    }]);
    let mut window = driver.main_window().expect("a window");
    let refused = window.perform(line_scroll);
    assert!(
        matches!(&refused, Err(Error::NotSupported { capability: Some(capability), .. })
            if capability == "os_line_scroll"),
        "{refused:?}"
    );
    drop(
        flui_driver::os_input::OsInputLock::acquire(&dir.path().join("os-input.lock"))
            .expect("the refused call took no lock"),
    );
    assert!(
        driver.take_announcements().is_empty(),
        "nothing was announced"
    );
    assert!(log.sent().is_empty(), "nothing was sent");
}

/// The pointer devices a session takes are the ones its agent's hello says its injection
/// delivers, a virtual pointer among them; an agent that lists none (one older than protocol
/// 0.32) delivers a mouse, a touch contact and a pen.
#[test]
fn a_session_takes_the_pointers_its_agent_says_it_delivers() {
    let probe = Probe::default();
    let driver = Driver::launch(counter(&probe)).expect("the headless app starts");
    assert_eq!(
        driver.capabilities().pointers,
        [
            PointerDevice::Mouse,
            PointerDevice::Touch,
            PointerDevice::Pen,
            PointerDevice::Virtual,
        ]
    );
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::InputInject::NAME],
        Box::new(|_, _| Reply::Result(json!({ "windows": ["w1"] }))),
    )
    .expect("the stand-in binds its endpoint");
    let older = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    assert_eq!(
        older.capabilities().pointers,
        [
            PointerDevice::Mouse,
            PointerDevice::Touch,
            PointerDevice::Pen
        ]
    );
}

/// A strict locator the driver resolves for a gesture it composes asks the agent for no more
/// matches than the candidates it names, and counts every element it matched, those the agent left
/// out of its answer included, as the agent's own resolution does
/// (`flui_protocol::locator::resolve_strict`): a locator matching 120 000 elements, whose every
/// match reported would pass the longest line the driver reads (16 MiB), answers `ambiguous`
/// with that count and the first ten.
#[test]
fn a_composed_gesture_refuses_a_strict_locator_with_its_true_count() {
    const MATCHED: u64 = 120_000;
    let agent = ScriptedAgent::start(
        &[method::WindowList::NAME, method::ElementLocate::NAME],
        Box::new(move |name, params| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            "element.locate" => {
                // As the agent does: at most `max_matches` reported, the rest counted.
                let reported = params
                    .get("max_matches")
                    .and_then(serde_json::Value::as_u64)
                    .map_or(MATCHED, |most| most.min(MATCHED));
                let matches: Vec<serde_json::Value> = (1..=reported)
                    .map(|n| {
                        json!({ "element": format!("w1/e{n}"), "revision": 1, "node": {
                            "id": format!("e{n}"), "role": "button", "native_role": "Button",
                            "name": "a row whose name makes each reported match long enough",
                        } })
                    })
                    .collect();
                Reply::Result(json!({ "matches": matches, "omitted": MATCHED - reported }))
            }
            _ => Reply::Close,
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the driver attaches");
    let tap = TapParams::new(Target::Locator(Locator::identifier("row")));
    let refused = driver.call::<method::ElementTap>(tap);
    match refused {
        Err(Error::Ambiguous {
            message,
            candidates,
            ..
        }) => {
            assert!(message.starts_with("120000 elements"), "{message}");
            assert_eq!(candidates.len(), 10, "{candidates:?}");
        }
        other => panic!("a strict locator matching 120 000 elements is refused: {other:?}"),
    }
}

/// A session a front end took authorities from reaches the desktop by no path, and says so of itself.
#[test]
fn a_session_without_the_os_authority_has_no_lane() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let probe = Probe::default();
    let (mut driver, log) = with_lane(&probe, &dir);
    let os = InputPolicy::require(InputPath::Os);
    let lock = dir.path().join("os-input.lock");
    let mut window = driver.main_window().expect("a window");
    window.perform_via(a_move(), os).expect("the lane takes it");
    let sent = log.sent().len();
    assert!(OsInputLock::acquire(&lock).is_err(), "the session has it");
    driver.restrict_to(&[Authority::Files]);
    drop(OsInputLock::acquire(&lock).expect("the desktop is another session's to use"));
    // What was taken away does not come back, nor does another lane bring it.
    driver.restrict_to(Authority::ALL);
    let (another, _) = ScriptedLane::new(Isolation::Shared);
    let mut driver = driver.with_lane(another).expect("it is dropped");

    assert_eq!(driver.lane_capabilities(), None);
    assert!(!driver.capabilities().paths.contains(&InputPath::Os));
    let mut window = driver.main_window().expect("a window");
    let refused = window
        .perform_via(a_move(), os)
        .expect_err("the session has no lane");
    assert!(
        matches!(&refused, Error::NotSupported { capability, .. } if capability.as_deref() == Some("os_input")),
        "{refused}"
    );
    assert_eq!(log.sent().len(), sent, "the lane sent nothing more");
}

/// The check stands where the app is reached, whichever way the method is called.
#[test]
fn a_method_whose_authority_was_not_granted_never_reaches_the_app() {
    let asked = Arc::new(AtomicUsize::new(0));
    let heard = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &["dialog.answer_path"],
        Box::new(move |_, _| {
            heard.fetch_add(1, Ordering::SeqCst);
            Reply::Result(json!({}))
        }),
    )
    .expect("a scripted agent");
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("the agent takes the driver");
    let answer = json!({ "window": "w1", "dialog": "d1", "paths": ["/tmp/report.csv"] });
    driver
        .call_value("dialog.answer_path", answer.clone())
        .expect("a session starts with every authority");
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    driver.restrict_to(&[Authority::Os]);
    let listed = driver
        .call::<method::SessionCapabilities>(Empty {})
        .expect("the session's own to say, though the other end serves it too")
        .methods;
    assert!(
        !listed.contains(&"dialog.answer_path".to_owned()),
        "{listed:?}"
    );
    let typed = serde_json::from_value(answer.clone()).expect("the parameters");
    for refused in [
        driver.call_value("dialog.answer_path", answer).map(drop),
        driver.call::<DialogAnswerPath>(typed).map(drop),
    ] {
        let refused = refused.expect_err("`files` was taken away");
        assert!(
            matches!(&refused, Error::NotSupported { capability, .. } if capability.as_deref() == Some("authority.files")),
            "{refused}"
        );
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1, "the app heard no more");

    // The driver's own rows are held to it as the app's are.
    driver.restrict_to(&[]);
    for row in method::METHODS {
        let Some(needed) = row.needs else { continue };
        let refused = driver.call_value(row.name, json!({})).expect_err(row.name);
        let expected = format!("authority.{}", needed.name());
        assert!(
            matches!(&refused, Error::NotSupported { capability: Some(told), .. } if *told == expected),
            "{}: {refused}",
            row.name
        );
    }
}

#[test]
fn composed_type_text_and_press_keys_refuse_unsupported_policy_before_focusing() {
    let asked: Arc<CrossThreadMutex<Vec<String>>> = Arc::new(CrossThreadMutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = ScriptedAgent::start(
        &[
            "element.locate",
            "element.actionability",
            "element.perform_action",
            "input.inject",
        ],
        Box::new(move |method, _| {
            log.lock().push(method.to_owned());
            match method {
                "element.locate" => Reply::Result(json!({
                    "matches": [{
                        "element": "w1/e1",
                        "revision": 1,
                        "node": {
                            "id": "e1",
                            "role": "text_field",
                            "native_role": "TextField",
                            "name": "name"
                        }
                    }],
                    "omitted": 0
                })),
                "element.actionability" => Reply::Result(json!({
                    "attached": true,
                    "rect": { "x": 10.0, "y": 10.0, "width": 100.0, "height": 30.0 },
                    "visible": true,
                    "stable": true,
                    "enabled": true,
                    "receives": true,
                    "focus": "elsewhere",
                    "editable": true,
                    "point": { "x": 60.0, "y": 25.0 },
                    "revision": 1
                })),
                "element.perform_action" => Reply::Result(json!({
                    "via": "semantic",
                    "effect": { "kind": "ran" }
                })),
                _ => Reply::Result(json!({})),
            }
        }),
    )
    .expect("scripted agent");

    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
        .expect("attach driver");

    let mut type_params = TypeTextParams::new(Locator::identifier("name"), "hello");
    type_params.options.via = Some(InputPolicy::require(InputPath::Semantic));
    let refused_type = driver
        .call::<method::ElementTypeText>(type_params)
        .expect_err("type_text cannot run semantically");
    assert!(
        matches!(
            &refused_type,
            Error::NotSupported {
                capability: Some(cap),
                ..
            } if cap == "semantic_input"
        ),
        "expected NotSupported(semantic_input), got {refused_type:?}"
    );

    let mut keys_sem = PressKeysParams::on(Locator::identifier("name"), ["Enter"]);
    keys_sem.options.via = Some(InputPolicy::require(InputPath::Semantic));
    let refused_keys_sem = driver
        .call::<method::ElementPressKeys>(keys_sem)
        .expect_err("press_keys cannot run semantically");
    assert!(
        matches!(
            &refused_keys_sem,
            Error::NotSupported {
                capability: Some(cap),
                ..
            } if cap == "semantic_input"
        ),
        "expected NotSupported(semantic_input), got {refused_keys_sem:?}"
    );

    let mut keys_os = PressKeysParams::on(Locator::identifier("name"), ["Enter"]);
    keys_os.options.via = Some(InputPolicy::require(InputPath::Os));
    let refused_keys_os = driver
        .call::<method::ElementPressKeys>(keys_os)
        .expect_err("press_keys requires an OS lane");
    assert!(
        matches!(
            &refused_keys_os,
            Error::NotSupported {
                capability: Some(cap),
                ..
            } if cap == "os_input"
        ),
        "expected NotSupported(os_input), got {refused_keys_os:?}"
    );

    let calls = asked.lock().clone();
    assert!(
        !calls.iter().any(|m| m == "element.perform_action"
            || m == "element.locate"
            || m == "element.actionability"),
        "unsupported InputPolicy must fail before locating or focusing elements, but agent heard: {calls:?}"
    );
}
