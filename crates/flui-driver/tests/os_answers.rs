//! What an act through an OS lane answers: how much of the input the app was delivered, and what
//! changed on the screen. The app is a stand-in that counts input as a window's journal does; the
//! lane is a stand-in that takes everything it is sent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_driver::lane::AccessibilityApi;
use flui_driver::pixels::{CaptureSource, Image};
use flui_driver::protocol::act::{ActOutcome, ActionabilityCheck, EffectKind, JournalSpan};
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::geometry::LogicalPoint;
use flui_driver::protocol::input::{
    ActionSequence, InputKind, InputSource, KeyAction, ScrollPrecision, ScrollUnit, WheelAction,
};
use flui_driver::protocol::method::{self, Method};
use flui_driver::protocol::snapshot::{Snapshot, SnapshotReading};
use flui_driver::protocol::tree::{ElementRef, WindowId};
use flui_driver::testing::{LaneLog, Reply, ScriptedAgent, ScriptedLane};
use flui_driver::{
    DragParams, Driver, Error, GestureOptions, InputPath, InputPolicy, Isolation, Result, TapParams,
};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::input::keyboard::Modifiers;
use serde_json::{Value, json};

/// Input the window had taken before any test's act: a session that is not new.
const EARLIER: u64 = 40;

/// How many of each kind that was, and how much text.
const EARLIER_OF_EACH: u64 = 10;

/// When what the lane sent reaches the stand-in app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Arrives {
    /// While the wait for it holds out.
    #[default]
    InTheWait,
    /// Right after that wait gave up.
    AfterTheWait,
    /// In the wait, and its window closes with it.
    ClosingTheWindow,
}

/// A stand-in app: one 800 by 600 window with the elements `e1` and `e2`.
#[derive(Default)]
struct App {
    /// What it is delivered of the input the lane takes, by kind, and the text typed, in UTF-16 code
    /// units.
    delivers: Vec<(InputKind, u64)>,
    types: u64,
    arrives: Arrives,
    /// Where `e1` is at each check, and where `e2` is; the last one from then on.
    elements_at: [Vec<f64>; 2],
    /// Whether it still answers `window.snapshot` once the input arrived.
    silent_after: bool,
    /// Whether the input came.
    arrived: bool,
    /// Every request, in order, with its parameters.
    asked: Vec<(String, Value)>,
}

impl App {
    /// An app delivered one press and one release.
    fn tapped() -> Self {
        Self {
            delivers: vec![(InputKind::PointerDown, 1), (InputKind::PointerUp, 1)],
            ..Self::default()
        }
    }

    fn count(&self, kind: InputKind) -> u64 {
        let new = self.delivers.iter().find(|(of, _)| *of == kind);
        EARLIER_OF_EACH + new.filter(|_| self.arrived).map_or(0, |(_, by)| *by)
    }

    fn typed(&self) -> u64 {
        EARLIER_OF_EACH + if self.arrived { self.types } else { 0 }
    }

    fn answer(&mut self, name: &str, params: &Value) -> Reply {
        self.asked.push((name.to_owned(), params.clone()));
        let closed = self.arrived && self.arrives == Arrives::ClosingTheWindow;
        Reply::Result(match name {
            "window.list" => json!({ "windows": ["w1"] }),
            _ if closed => {
                return Reply::Error(ErrorObject::new(ErrorCode::Gone, "the window closed"));
            }
            "window.placement" => json!({
                "window": "w1",
                "size": { "width": 800.0, "height": 600.0 },
                "scale": 1.0,
                "visible": true,
                "focused": true,
            }),
            "input.journal" => {
                let new: u64 = self.delivers.iter().map(|(_, by)| by).sum();
                let counts: Vec<Value> = InputKind::ALL
                    .iter()
                    .map(|&kind| json!({ "kind": kind, "count": self.count(kind) }))
                    .collect();
                json!({
                    "entries": [],
                    "last": EARLIER + if self.arrived { new } else { 0 },
                    "counts": counts,
                    "typed": self.typed(),
                })
            }
            "wait.until" => {
                self.arrived |= self.arrives != Arrives::AfterTheWait;
                let holds = self.holds(&params["condition"]);
                self.arrived = true;
                json!({
                    "end": if holds { "satisfied" } else { "unsatisfied" },
                    "frames": 0,
                    "observation": { "revision": 1, "count": 0 },
                })
            }
            "window.snapshot" if self.arrived && self.silent_after => {
                return Reply::Error(ErrorObject::new(ErrorCode::Timeout, "no answer"));
            }
            "window.snapshot" => {
                let window = json!({
                    "depth": 0, "id": "e9", "role": "window", "native_role": "Window",
                });
                let menu = json!({
                    "depth": 1, "id": "e2", "role": "menu", "native_role": "Menu", "name": "File",
                });
                json!({
                    "revision": if self.arrived { 8 } else { 7 },
                    "nodes": if self.arrived { vec![window, menu] } else { vec![window] },
                    "truncated": false,
                })
            }
            "element.actionability" => {
                let element = usize::from(params["element"] == "w1/e2");
                let at = &mut self.elements_at[element];
                let left = if at.len() > 1 {
                    at.remove(0)
                } else {
                    at.first().copied().unwrap_or(0.0)
                };
                json!({
                    "attached": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 800.0, "height": 10.0 },
                    "visible": true,
                    "stable": true,
                    "enabled": true,
                    "receives": true,
                    "point": { "x": left + 5.0, "y": 5.0 },
                    "revision": 1,
                })
            }
            other => panic!("the driver asked for `{other}`"),
        })
    }

    /// Whether `condition` holds of what the app counts and shows, as the agent evaluates it.
    fn holds(&self, condition: &Value) -> bool {
        let every = |all: &Value| all.as_array().expect("a list").clone();
        if let Some(input) = condition.get("input") {
            let kind = serde_json::from_value(input["kind"].clone()).expect("an input kind");
            return self.count(kind) >= input["count"].as_u64().expect("a count");
        }
        if let Some(typed) = condition.get("typed") {
            return self.typed() >= typed.as_u64().expect("a count");
        }
        if let Some(all) = condition.get("all") {
            return every(all).iter().all(|part| self.holds(part));
        }
        assert_eq!(condition, &json!({ "frames": 1 }));
        true
    }
}

/// `app` behind a stand-in agent, driven through a lane, and what each was asked.
struct Session {
    app: Arc<CrossThreadMutex<App>>,
    lane: LaneLog,
    driver: Driver,
    _agent: ScriptedAgent,
    _dir: tempfile::TempDir,
}

impl Session {
    fn new(app: App) -> Self {
        Self::through(app, |lane| lane)
    }

    /// `app` driven through the lane `prepared` makes of a new one.
    fn through(app: App, prepared: impl FnOnce(ScriptedLane) -> ScriptedLane) -> Self {
        let app = Arc::new(CrossThreadMutex::new(app));
        let serving = Arc::clone(&app);
        let agent = ScriptedAgent::start(
            &[
                method::WindowList::NAME,
                method::WindowPlacement::NAME,
                method::WindowSnapshot::NAME,
                method::InputJournal::NAME,
                method::WaitUntil::NAME,
                method::ElementActionability::NAME,
            ],
            Box::new(move |name, params| serving.lock().answer(name, params)),
        )
        .expect("the stand-in binds its endpoint");
        let dir = tempfile::tempdir().expect("a temporary directory");
        let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
        let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches")
            .with_os_input_lock(dir.path().join("os-input.lock"))
            .with_input_policy(InputPolicy::require(InputPath::Os))
            .with_lane(prepared(lane))
            .expect("the lane starts");
        Self {
            app,
            lane: log,
            driver,
            _agent: agent,
            _dir: dir,
        }
    }

    /// The names of what the app was asked, in order, without the listing of its windows.
    fn asked(&self) -> Vec<String> {
        let app = self.app.lock();
        app.asked
            .iter()
            .map(|(name, _)| name.clone())
            .filter(|name| name != "window.list")
            .collect()
    }

    fn tap(&mut self) -> Result<ActOutcome> {
        self.driver
            .window(window())
            .tap_at(LogicalPoint::new(10.0, 10.0))
    }

    fn perform(&mut self, sources: Vec<InputSource>) -> ActOutcome {
        self.driver
            .window(window())
            .perform(ActionSequence::new(sources))
            .expect("the input went out")
    }
}

fn window() -> WindowId {
    "w1".parse().expect("a window handle")
}

fn element(handle: &str) -> ElementRef {
    handle.parse().expect("an element handle")
}

fn text(text: &str) -> InputSource {
    InputSource::Text { text: text.into() }
}

/// The act reads how much the window was delivered, sends, and has the app hold its answer until
/// it was delivered that much more: no entry of the journal is read, however long the session.
#[test]
fn an_act_the_app_was_delivered_whole_ran() {
    let mut session = Session::new(App {
        delivers: vec![
            (InputKind::PointerMove, 1),
            (InputKind::PointerDown, 1),
            (InputKind::PointerUp, 1),
        ],
        ..App::default()
    });
    let outcome = session.tap().expect("the tap went out");
    assert_eq!(outcome.effect.kind, EffectKind::Ran, "{outcome:?}");
    assert_eq!(outcome.observed, Some(JournalSpan { from: 41, to: 43 }));
    assert!(outcome.snapshot.is_none() && !outcome.readback_failed);
    assert_eq!(
        session.asked(),
        [
            "window.placement",
            "input.journal",
            "wait.until",
            "input.journal"
        ]
    );
    let app = session.app.lock();
    for (name, params) in &app.asked {
        match name.as_str() {
            "input.journal" => assert_eq!(params["max_entries"], 0, "{params}"),
            "wait.until" => assert_eq!(
                params["condition"],
                json!({ "all": [
                    { "input": { "kind": "pointer_down", "count": 11 } },
                    { "input": { "kind": "pointer_up", "count": 11 } },
                ] })
            ),
            _ => {}
        }
    }
}

/// The OS took the input and the app did not get all of it: the answer says what arrived, so
/// whoever reads it does not act twice.
#[test]
fn an_act_the_app_was_delivered_in_part_says_which_part() {
    let mut session = Session::new(App {
        delivers: vec![(InputKind::PointerDown, 1)],
        ..App::default()
    });
    let outcome = session.tap().expect("the tap went out");
    assert_eq!(outcome.effect.kind, EffectKind::MayHaveRun);
    let detail = outcome.effect.detail.expect("what arrived");
    assert!(
        detail.contains("1 of 1 pointer_down, 0 of 1 pointer_up"),
        "{detail}"
    );
    assert_eq!(outcome.observed, Some(JournalSpan { from: 41, to: 41 }));
}

/// Input that arrives as the wait gives up arrived, and so did what closed its own window.
#[test]
fn input_that_arrives_late_or_closes_its_window_ran() {
    for arrives in [Arrives::AfterTheWait, Arrives::ClosingTheWindow] {
        let mut session = Session::new(App {
            arrives,
            ..App::tapped()
        });
        let outcome = session.tap().expect("the tap went out");
        assert_eq!(
            outcome.effect.kind,
            EffectKind::Ran,
            "{arrives:?}: {outcome:?}"
        );
    }
    let mut session = Session::new(App {
        delivers: vec![(InputKind::PointerDown, 1)],
        arrives: Arrives::ClosingTheWindow,
        ..App::default()
    });
    let outcome = session.tap().expect("the tap went out");
    assert_eq!(
        outcome.effect.kind,
        EffectKind::MayHaveRun,
        "a window that closed on the press was delivered no release it can say"
    );
}

/// A text has arrived once the app counts its length, whether keys typed it, an input method
/// committed it or the platform wrote it into the field; a line break is the one key that types it.
#[test]
fn a_typed_text_arrives_by_its_length() {
    // The text, its length and what the app was delivered of it.
    let rows = [
        ("Añ😀", 4, 4),
        ("Añ😀", 4, 2),
        ("a\r\nb\tc\rd", 7, 7),
        ("a\r\nb\tc\rd", 7, 6),
    ];
    for (typed, units, types) in rows {
        let mut session = Session::new(App {
            types,
            ..App::default()
        });
        let effect = session.perform(vec![text(typed)]).effect;
        if types == units {
            assert_eq!(effect.kind, EffectKind::Ran, "{typed:?}: {effect:?}");
        } else {
            assert_eq!(effect.kind, EffectKind::MayHaveRun, "{typed:?}: {effect:?}");
            let detail = effect.detail.expect("what arrived");
            let part = format!("{types} of {units} UTF-16 code units of text");
            assert!(detail.contains(&part), "{typed:?}: {detail}");
        }
        let app = session.app.lock();
        let asked = app.asked.iter().find(|(name, _)| name == "wait.until");
        let (_, params) = asked.expect("the act waits for its text");
        assert_eq!(
            params["condition"],
            json!({ "all": [{ "typed": EARLIER_OF_EACH + units }] }),
            "nothing but the text is waited for"
        );
    }
}

/// What each key of an act has the app count, by the rule the app counts by: one that types counts
/// its text, a shortcut and another named key their press, a named key and a space their release.
/// A host hands the app the scrolls of one turn as one.
#[test]
fn keys_count_as_the_app_counts_them() {
    const DOWN: InputKind = InputKind::KeyDown;
    const UP: InputKind = InputKind::KeyUp;
    let press = |keys: &[&str]| {
        keys.iter()
            .flat_map(|key| {
                let key = (*key).to_owned();
                [KeyAction::Down { key: key.clone() }, KeyAction::Up { key }]
            })
            .collect::<Vec<KeyAction>>()
    };
    let with = |modifier: &str, held: Vec<KeyAction>| {
        let key = modifier.to_owned();
        let mut actions = vec![KeyAction::Down { key: key.clone() }];
        actions.extend(held);
        actions.push(KeyAction::Up { key });
        actions
    };
    let keys = |actions| InputSource::Keys {
        id: "keys".into(),
        actions,
    };
    let scroll = || WheelAction::Scroll {
        at: LogicalPoint::new(5.0, 5.0),
        delta_x: 0.0,
        delta_y: 40.0,
        unit: ScrollUnit::default(),
        precision: ScrollPrecision::default(),
        phase: None,
    };
    let wheel = InputSource::Wheel {
        id: "wheel".into(),
        actions: vec![scroll(), scroll(), scroll()],
    };
    let mut repeated = press(&["a"]);
    repeated.insert(1, KeyAction::Down { key: "a".into() });
    let rows = [
        (vec![keys(press(&["Escape"]))], vec![(DOWN, 1), (UP, 1)], 0),
        (vec![keys(press(&["Enter"]))], vec![(UP, 1)], 1),
        (vec![keys(press(&["a", "é"]))], vec![], 2),
        (vec![keys(repeated)], vec![], 1),
        (vec![keys(press(&[" "]))], vec![(UP, 1)], 1),
        (vec![keys(with("Shift", press(&["a"])))], vec![], 1),
        (vec![keys(press(&["CapsLock", "a"]))], vec![], 1),
        (
            vec![keys(with("Control", press(&["a", "Enter"])))],
            vec![(DOWN, 2)],
            0,
        ),
        (vec![keys(with("Meta", press(&["a"])))], vec![(DOWN, 1)], 0),
        (
            vec![keys(with("Control", with("Alt", press(&["@"]))))],
            vec![],
            1,
        ),
        (
            vec![keys(press(&["Escape"])), text("ab\n")],
            vec![(DOWN, 1), (UP, 1)],
            3,
        ),
        (vec![wheel], vec![(InputKind::Scroll, 1)], 0),
    ];
    for (sources, delivers, types) in rows {
        let perform = |delivers: &[(InputKind, u64)], types| {
            let mut session = Session::new(App {
                delivers: delivers.to_vec(),
                types,
                ..App::default()
            });
            session.perform(sources.clone()).effect
        };
        let whole = perform(&delivers, types);
        assert_eq!(whole.kind, EffectKind::Ran, "{sources:?}: {whole:?}");
        // Without any one of them it has not all arrived.
        for missing in 0..delivers.len() {
            let mut delivers = delivers.clone();
            delivers[missing].1 -= 1;
            let part = perform(&delivers, types);
            assert_eq!(
                part.kind,
                EffectKind::MayHaveRun,
                "{sources:?}: {delivers:?}"
            );
        }
        if types > 0 {
            let part = perform(&delivers, types - 1);
            assert_eq!(
                part.kind,
                EffectKind::MayHaveRun,
                "{sources:?}: {types} typed"
            );
        }
    }
}

/// Whether a key pressed with others held types its text or is a shortcut is the platform
/// vocabulary's rule, whichever of the modifiers are held.
#[test]
fn a_key_is_a_shortcut_with_the_modifiers_an_app_takes_for_one() {
    const HELD: [(&str, Modifiers); 4] = [
        ("Meta", Modifiers::META),
        ("Control", Modifiers::CONTROL),
        ("Alt", Modifiers::ALT),
        ("AltGraph", Modifiers::ALT_GRAPH),
    ];
    for subset in 0_u32..16 {
        let held = HELD
            .iter()
            .zip(0..)
            .filter(|(_, bit)| subset >> bit & 1 == 1);
        let (names, held): (Vec<&str>, Vec<Modifiers>) = held.map(|(held, _)| *held).unzip();
        let modifiers = held.into_iter().fold(Modifiers::NONE, |all, one| all | one);
        let actions = names
            .iter()
            .chain(&["a"])
            .map(|key| KeyAction::Down {
                key: (*key).to_owned(),
            })
            .collect();
        let sources = vec![InputSource::Keys {
            id: "keys".into(),
            actions,
        }];
        let (delivers, types) = if modifiers.is_command() {
            (vec![(InputKind::KeyDown, 1)], 0)
        } else {
            (Vec::new(), 1)
        };
        let mut session = Session::new(App {
            delivers,
            types,
            ..App::default()
        });
        let effect = session.perform(sources).effect;
        assert_eq!(effect.kind, EffectKind::Ran, "{names:?}: {effect:?}");
    }
}

/// An act that asks for a delta answers what appeared, against the tree before its input was sent
/// and on a frame presented after it arrived; one whose tree cannot be read after it says so, and
/// still says it ran.
#[test]
fn an_act_reads_back_what_changed() {
    let mut session = Session::new(App::tapped());
    let outcome = session
        .driver
        .window(window())
        .act::<method::ElementTap>(
            TapParams::new(element("w1/e1"))
                .options(GestureOptions::default().snapshot(Snapshot::Delta)),
        )
        .expect("the tap went out");
    assert_eq!(outcome.effect.kind, EffectKind::Ran);
    let Some(SnapshotReading::Delta(delta)) = &outcome.snapshot else {
        panic!("a delta was asked for: {outcome:?}");
    };
    assert_eq!((delta.from.get(), delta.to.get()), (7, 8));
    let appeared: Vec<_> = delta
        .appeared
        .iter()
        .map(|node| node.name.as_deref())
        .collect();
    assert_eq!(appeared, [Some("File")]);
    assert!(delta.gone.is_empty() && delta.changed.is_empty());
    let asked = session.asked();
    let sent = asked
        .iter()
        .position(|name| name == "wait.until")
        .expect("the act waits for its input");
    assert_eq!(
        asked[sent - 3..],
        [
            "window.snapshot",
            "input.journal",
            "element.actionability",
            "wait.until",
            "input.journal",
            "wait.until",
            "window.snapshot",
        ],
        "the element is looked at last before the input, and the tree read after a frame"
    );
    let frame = &session.app.lock().asked.iter().rev().nth(1).cloned();
    assert_eq!(
        frame.as_ref().map(|(_, params)| &params["condition"]),
        Some(&json!({ "frames": 1 }))
    );

    let mut session = Session::new(App {
        silent_after: true,
        ..App::tapped()
    });
    let outcome = session
        .driver
        .window(window())
        .act::<method::ElementTap>(
            TapParams::new(element("w1/e1"))
                .options(GestureOptions::default().snapshot(Snapshot::Delta)),
        )
        .expect("the tap went out");
    assert_eq!(outcome.effect.kind, EffectKind::Ran);
    assert!(outcome.snapshot.is_none() && outcome.readback_failed);
}

/// Between the checks that aimed an act and its first event the app goes on: an element the
/// pointer would no longer reach where they found it is not pressed there, nor dropped on, unless
/// the caller took the checks off. What only rounds differently has not moved.
#[test]
fn an_element_that_moved_since_it_was_aimed_at_is_not_pressed_where_it_was() {
    const STAYS: &[f64] = &[0.0];
    const MOVES: &[f64] = &[0.0, 200.0];
    const ROUNDS: &[f64] = &[0.0, 0.000_1];
    let app = |first: &[f64], second: &[f64]| App {
        elements_at: [first.to_vec(), second.iter().map(|x| x + 100.0).collect()],
        ..App::tapped()
    };
    fn options(force: bool) -> GestureOptions {
        let options = GestureOptions::default();
        if force { options.forced() } else { options }
    }
    type Call = fn(&mut Session, bool) -> Result<ActOutcome>;
    let tap: Call = |session, force| {
        let mut window = session.driver.window(window());
        let tap = TapParams::new(element("w1/e1")).options(options(force));
        window.act::<method::ElementTap>(tap)
    };
    let drag: Call = |session, force| {
        let mut window = session.driver.window(window());
        let drag = DragParams::new(element("w1/e1"), element("w1/e2")).options(options(force));
        window.act::<method::ElementDragTo>(drag)
    };
    let rows = [
        ("a tap on what stays", tap, STAYS, STAYS, None),
        ("a tap on what moved", tap, MOVES, STAYS, Some("w1/e1")),
        ("a tap on what rounds", tap, ROUNDS, STAYS, None),
        ("a drag of what moved", drag, MOVES, STAYS, Some("w1/e1")),
        ("a drag onto what moved", drag, STAYS, MOVES, Some("w1/e2")),
        ("a drag onto what stays", drag, STAYS, ROUNDS, None),
    ];
    for (what, call, first, second, moved) in rows {
        let mut session = Session::new(app(first, second));
        let answer = call(&mut session, false);
        if let Some(moved) = moved {
            let Err(Error::NotActionable {
                failed: Some(ActionabilityCheck::Stable),
                effect: None,
                message,
                ..
            }) = &answer
            else {
                panic!("{what}: {answer:?}");
            };
            assert!(message.starts_with(moved), "{what}: {message}");
            assert!(session.lane.sent().is_empty(), "{what}: nothing was sent");
        } else {
            answer.unwrap_or_else(|error| panic!("{what}: {error}"));
        }
        let mut session = Session::new(app(first, second));
        call(&mut session, true).unwrap_or_else(|error| panic!("{what}, forced: {error}"));
        assert!(!session.lane.sent().is_empty(), "{what}, forced");
    }
}

/// What a session does through its lane that needs the window on the screen, each by its name.
type OnScreen = (&'static str, fn(&mut Session) -> Result<()>);

const ON_SCREEN: [OnScreen; 3] = [
    ("a tap", |session| session.tap().map(drop)),
    ("a capture", |session| {
        let mut window = session.driver.window(window());
        window.capture(CaptureSource::Os).map(drop)
    }),
    ("the OS tree", |session| {
        session.driver.window(window()).os_tree().map(drop)
    }),
];

/// `App::tapped` driven through a lane whose screen shows the window once it was looked for
/// `misses` times.
fn window_shown_after(misses: usize) -> Session {
    Session::through(App::tapped(), |lane| {
        lane.finding_no_window_for(misses)
            .screen(|_| Image::filled(800, 600, [255; 4]))
            .reading_tree(
                AccessibilityApi::UiAutomation,
                Box::new(|app| Ok(app.clone())),
            )
    })
}

/// An app answers before its first frame puts the window on the screen: on a host that draws on
/// a thread of its own, seconds before.
#[test]
fn a_window_not_on_the_screen_yet_is_waited_for() {
    for (what, act) in ON_SCREEN {
        for misses in [0, 1, 4] {
            let mut session = window_shown_after(misses);
            act(&mut session)
                .unwrap_or_else(|error| panic!("{what} after {misses} misses: {error:?}"));
        }
    }
}

/// The wait is an action's: a window that never comes is not found once the timeout passed.
#[test]
fn a_window_that_never_comes_to_the_screen_is_not_found() {
    let timeout = Duration::from_millis(200);
    for (what, act) in ON_SCREEN {
        let mut session = window_shown_after(usize::MAX);
        session.driver.set_timeout(timeout);
        let asked = Instant::now();
        let refused = act(&mut session).expect_err("the screen shows no window");
        assert!(
            matches!(&refused, Error::NotFound { message, .. }
                if message == "the scripted screen shows no window"),
            "{what}: {refused:?}"
        );
        assert!(asked.elapsed() >= timeout, "{what} gave up early");
        assert!(session.lane.sent().is_empty(), "{what} sent input");
    }
}
