//! `Explore` over what a headless app does not show: a second window, input left held, a tree that
//! contradicts itself, an app that ends, hangs or is busy. The app is a stand-in that answers its agent's
//! calls from a small model.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use flui_driver::explore::{Exploration, Explore, Gesture, Growth, Mix, Step, Violation};
use flui_driver::protocol::act::{ActOutcome, ActionabilityCheck, Effect, EffectKind};
use flui_driver::protocol::app::{AppMemoryReading, HeapReading};
use flui_driver::protocol::audit::{AuditFinding, AuditReport, AuditRule};
use flui_driver::protocol::dialog::{
    Answerer, DialogId, DialogReading, OpenDialog, OpenQuestion, Question,
};
use flui_driver::protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_driver::protocol::error::{ErrorCode, ErrorObject, HandleKind};
use flui_driver::protocol::input_recording::Brightness;
use flui_driver::protocol::locator::{DerivedLocator, Locator};
use flui_driver::protocol::log::{LogEntry, LogEntryKind, LogJournal};
use flui_driver::protocol::method::{self, Method};
use flui_driver::protocol::session::{Holds, WindowHolds};
use flui_driver::protocol::tree::{
    ElementId, ElementRef, Node, Preorder, Rect, Tree, TreeRevision, WindowId,
};
use flui_driver::protocol::window::{Environment, Windows};
use flui_driver::protocol::wire::{ActionName, Role};
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, InputPath, TapParams, Window};
use serde_json::{Value, json};

/// What a press of a button does to the app.
type Press = fn(&mut App, &str) -> Option<Reply>;

/// The app: its windows, the one opened last on top, each with its buttons.
struct App {
    windows: Vec<(u32, Vec<&'static str>)>,
    logs: BTreeMap<u32, Vec<LogEntry>>,
    /// Whether a contact is still down.
    held: bool,
    /// Whether an element is published twice.
    twice: bool,
    /// How many reads of a tree are refused before one is answered.
    busy: u32,
    /// How many buttons were pressed.
    pressed: u32,
    /// Whether the press of a button that was not there made it ready to fail.
    is_ready: bool,
    /// Whether its window has a dialog open.
    asks: bool,
    /// Whether the window on top closes by the time it is waited for.
    closes: bool,
    /// How many more reads of a tree are answered before the app gives out, and how it does.
    gives_out: Option<(u32, GivesOut)>,
    /// Whether it ends when it is asked what its heap holds.
    ends_asked: bool,
    /// What its heap holds, as it answers.
    heap: HeapReading,
    press: Press,
    /// Whether its text can be set to another size, on which it opens a second window over that one.
    resizes: bool,
    /// The windows that were given one, with that.
    scales: BTreeMap<u32, TextScale>,
}

/// How an app goes that serves its window no more.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GivesOut {
    Ends,
    /// Its agent answers that the window did not take what was asked.
    Hangs,
    /// Its window on top closes by itself, and it goes on.
    Closes,
    /// It answers nothing any more, its agent included.
    IsStuck,
    /// It is busy for one call, and well again.
    IsBusy,
}

fn to<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("the answer is JSON")
}

fn refusal(code: ErrorCode, message: &str) -> ErrorObject {
    ErrorObject::new(code, message)
}

fn window_id(id: u32) -> WindowId {
    WindowId::nth(id).expect("windows are numbered from 1")
}

/// The button at `at` of the window `window`.
fn element(window: u32, at: usize) -> ElementId {
    let slot = window * 100 + u32::try_from(at).expect("few buttons");
    format!("e{slot}").parse().expect("an element's handle")
}

impl App {
    /// The buttons of the window `named` by a call, or the refusal of one that is gone.
    fn window(&self, named: &Value) -> Result<(u32, &[&'static str]), ErrorObject> {
        let shown = self
            .windows
            .iter()
            .find(|(id, _)| named == &to(&window_id(*id)));
        shown
            .map(|(id, buttons)| (*id, buttons.as_slice()))
            .ok_or_else(|| {
                let gone = ErrorObject::new(ErrorCode::Gone, "the window closed");
                gone.handle(HandleKind::Window, named.as_str().unwrap_or_default())
            })
    }

    fn tree(&self, window: u32, buttons: &[&'static str]) -> Tree {
        let at = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let mut root = Node::new(element(window, 99), Role::Window, "Window");
        root.rect = Some(at(0, 0, 400, 400));
        let mut y = 0;
        let below = buttons.iter().enumerate().map(|(place, name)| {
            let place = if self.twice { 0 } else { place };
            let mut node = Node::new(element(window, place), Role::Button, "Button");
            node.identifier = Some((*name).to_owned());
            node.actions = vec![ActionName::Invoke];
            node.rect = Some(at(0, y, 100, 20));
            y += 20;
            Preorder::leaf(node)
        });
        Tree::new(Preorder::under(root, below), false)
    }

    fn answer(&mut self, method: &str, params: &Value) -> Result<Reply, ErrorObject> {
        let named = params.get("window").unwrap_or(&Value::Null);
        if matches!(self.gives_out, Some((0, GivesOut::Closes))) {
            self.gives_out = None;
            self.windows.pop();
        }
        if let Some((0, how)) = self.gives_out
            && method != method::WindowList::NAME
        {
            return match how {
                GivesOut::Ends | GivesOut::Closes => Ok(Reply::Close),
                GivesOut::Hangs => Err(refusal(ErrorCode::Timeout, "the window took nothing")),
                GivesOut::IsStuck => {
                    std::thread::sleep(Duration::from_millis(400));
                    Err(refusal(ErrorCode::Busy, "nobody waits for this"))
                }
                GivesOut::IsBusy => {
                    self.gives_out = None;
                    Err(refusal(ErrorCode::Busy, "the tree is being written"))
                }
            };
        }
        Ok(match method {
            _ if method == method::WindowList::NAME => {
                let windows = self.windows.iter().map(|(id, _)| window_id(*id));
                Reply::Result(to(&Windows::new(windows.collect())))
            }
            _ if method == method::WindowSnapshot::NAME => {
                if self.busy > 0 {
                    self.busy -= 1;
                    return Err(refusal(ErrorCode::Busy, "the tree is being written"));
                }
                if let Some((reads, _)) = &mut self.gives_out {
                    *reads -= 1;
                }
                let (id, buttons) = self.window(named)?;
                Reply::Result(to(&self.tree(id, buttons)))
            }
            _ if method == method::WaitSettled::NAME => {
                if std::mem::take(&mut self.closes) {
                    self.windows.pop();
                }
                self.window(named)?;
                Reply::Result(
                    json!({ "end": "satisfied", "frames": 1, "observation": { "revision": 0, "matched": [], "count": 0 } }),
                )
            }
            _ if method == method::WindowDialog::NAME => {
                self.window(named)?;
                let open = self.asks.then(|| {
                    let dialog = "d1".parse::<DialogId>().expect("a dialog's name");
                    OpenDialog::new(dialog, Question::Open(OpenQuestion::new(1, 1)))
                });
                Reply::Result(to(&DialogReading::new(Answerer::System, open)))
            }
            _ if method == method::WindowLog::NAME => {
                let (id, _) = self.window(named)?;
                let since = params.get("since").and_then(Value::as_u64).unwrap_or(0);
                let entries = self.logs.get(&id).into_iter().flatten();
                let new = entries.filter(|entry| entry.seq > since).cloned();
                Reply::Result(to(&LogJournal::new(new.collect(), 0)))
            }
            _ if method == method::SessionHolds::NAME => {
                let mut holds = WindowHolds::new(window_id(1));
                holds
                    .pointers
                    .extend(self.held.then(|| "touch 1".to_owned()));
                Reply::Result(to(&Holds::new(vec![holds], Vec::new())))
            }
            _ if method == method::ElementLocator::NAME => {
                let element = params.get("element").and_then(Value::as_str);
                let (window, slot) = element
                    .and_then(|element| element.split_once('/'))
                    .expect("an element is asked after by its window and handle");
                let (id, buttons) = self.window(&json!(window))?;
                let name = buttons
                    .iter()
                    .enumerate()
                    .find(|(at, _)| slot == self::element(id, *at).to_string())
                    .map_or_else(|| panic!("no tree had `{slot}`"), |(_, name)| *name);
                let found = Locator::identifier(name);
                Reply::Result(to(&DerivedLocator::new(found, TreeRevision::ZERO)))
            }
            _ if method == method::ElementTap::NAME => {
                let name = params.pointer("/target/locator/identifier");
                let name = name.and_then(Value::as_str).unwrap_or_default();
                let window = params.pointer("/target/locator/window");
                let (_, buttons) = self.window(window.unwrap_or(&to(&window_id(1))))?;
                if !buttons.contains(&name) {
                    return Err(refusal(ErrorCode::NotFound, "no such button"));
                }
                self.pressed += 1;
                let press = self.press;
                press(self, name).unwrap_or_else(|| {
                    Reply::Result(to(&ActOutcome::new(
                        InputPath::Synthetic,
                        Effect::new(EffectKind::Ran),
                    )))
                })
            }
            _ if method == method::WindowEnvironment::NAME => {
                let (id, _) = self.window(named)?;
                Reply::Result(to(&self.environment(id)))
            }
            _ if method == method::EmulationSetPreferences::NAME => {
                let (id, _) = self.window(named)?;
                let asked: EmulationParams =
                    serde_json::from_value(params.clone()).expect("preferences");
                match asked.preferences.text_scale {
                    Some(scale) => self.scales.insert(id, scale),
                    None => self.scales.remove(&id),
                };
                if self.windows.len() == 1 {
                    self.windows.push((2, vec!["close"]));
                }
                Reply::Result(to(&self.environment(id)))
            }
            // Text of twice its size is cut in every window.
            _ if method == method::AuditScreen::NAME => {
                let (id, _) = self.window(named)?;
                let scale = self.scales.get(&id).copied();
                let button = ElementRef::new(window_id(id), element(id, 0));
                let cut = scale.map(|_| AuditFinding::new(AuditRule::TextCut, button, "it is cut"));
                let mut audit =
                    AuditReport::new(vec![AuditRule::TextCut], cut.into_iter().collect());
                audit.text_scale = Some(scale.unwrap_or(TextScale::ONE));
                Reply::Result(to(&audit))
            }
            _ if method == method::AppMemory::NAME && self.ends_asked => Reply::Close,
            _ if method == method::AppMemory::NAME => {
                Reply::Result(to(&AppMemoryReading::new(self.heap.clone())))
            }
            _ => panic!("the exploration asked `{method}`"),
        })
    }

    fn environment(&self, window: u32) -> Environment {
        let mut environment = Environment::new(window_id(window), Brightness::Light);
        let scale = self.scales.get(&window);
        environment.emulated = scale.map(|scale| EmulatedPreferences::new().text_scale(*scale));
        environment
    }

    /// The failure a press in the window `window` left in its log.
    fn failed(&mut self, window: u32) {
        let entries = self.logs.entry(window).or_default();
        let seq = u64::try_from(entries.len()).expect("few entries") + 1;
        let failed = LogEntry::new(seq, LogEntryKind::CallbackPanic, false);
        entries.push(failed.message(format!("it broke at press {}", self.pressed)));
    }
}

const TAPS: Mix = Mix {
    tap: 1,
    double_tap: 0,
    long_press: 0,
    swipe: 0,
    drag: 0,
    type_text: 0,
    press: 0,
    command: 0,
};

/// [`explore`] for `steps`, and then the ways that lead back repeated for at most a minute. The app does not
/// start again after `starts`.
fn explore_and_repeat(
    buttons: &'static [&'static str],
    press: Press,
    steps: u32,
    starts: usize,
) -> Exploration {
    let agents = RefCell::new(Vec::new());
    let explored = Explore::new(|| {
        if agents.borrow().len() == starts {
            return Err(flui_driver::Error::from_wire(refusal(
                ErrorCode::NotFound,
                "it does not start again",
            )));
        }
        let (agent, driver) = start(buttons, false, press)?;
        agents.borrow_mut().push(agent);
        Ok(driver)
    })
    .mix(TAPS)
    .patience(Duration::from_millis(20))
    .steps(steps)
    .repeating_for(Duration::from_mins(1))
    .run()
    .expect("the app is explored");
    println!("{explored}");
    explored
}

/// Explore, by taps alone, an app that opens with `buttons` and does `press` when one is pressed.
fn explore(buttons: &'static [&'static str], press: Press) -> Exploration {
    explore_and(buttons, press, |_| Ok(()))
}

/// The app of [`explore`] started, and the driver that talks to it. It stays until that is gone.
fn start(
    buttons: &[&'static str],
    asks: bool,
    press: Press,
) -> flui_driver::Result<(ScriptedAgent, Driver)> {
    start_app(app_of(buttons, asks, press))
}

fn app_of(buttons: &[&'static str], asks: bool, press: Press) -> App {
    App {
        windows: vec![(1, buttons.to_vec())],
        logs: BTreeMap::new(),
        held: false,
        twice: false,
        busy: 0,
        pressed: 0,
        is_ready: false,
        asks,
        closes: false,
        gives_out: None,
        ends_asked: false,
        heap: if buttons.contains(&"unread") {
            HeapReading::NotMeasured {
                reason: "it allocates by itself".to_owned(),
            }
        } else {
            HeapReading::InUse { bytes: 1 << 20 }
        },
        press,
        resizes: false,
        scales: BTreeMap::new(),
    }
}

fn start_app(mut app: App) -> flui_driver::Result<(ScriptedAgent, Driver)> {
    let mut serves = vec![
        method::WindowList::NAME,
        method::WindowSnapshot::NAME,
        method::WaitSettled::NAME,
        method::WindowDialog::NAME,
        method::WindowLog::NAME,
        method::SessionHolds::NAME,
        method::ElementLocator::NAME,
        method::ElementTap::NAME,
        method::AppMemory::NAME,
    ];
    if app.resizes {
        serves.extend([
            method::WindowEnvironment::NAME,
            method::EmulationSetPreferences::NAME,
            method::AuditScreen::NAME,
        ]);
    }
    let agent = ScriptedAgent::start(
        &serves,
        Box::new(move |method, params| {
            let answer = app.answer(method, params);
            answer.unwrap_or_else(Reply::Error)
        }),
    )?;
    let mut driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))?;
    driver.set_reply_budget(Duration::from_millis(100));
    Ok((agent, driver))
}

/// As [`explore`], and `holds` is asked after every step.
fn explore_and(
    buttons: &'static [&'static str],
    press: Press,
    holds: impl Fn(&mut Window<'_>) -> Result<(), String>,
) -> Exploration {
    explore_app(buttons, false, press, holds)
}

/// As [`explore_and`], of an app that has a dialog open from the start if it `asks`.
fn explore_app(
    buttons: &'static [&'static str],
    asks: bool,
    press: Press,
    holds: impl Fn(&mut Window<'_>) -> Result<(), String>,
) -> Exploration {
    let agents = RefCell::new(Vec::new());
    let explored = Explore::new(|| {
        let (agent, driver) = start(buttons, asks, press)?;
        agents.borrow_mut().push(agent);
        Ok(driver)
    })
    .mix(TAPS)
    .patience(Duration::from_millis(20))
    .steps(40)
    .holds("what the test asks", holds)
    .run()
    .expect("the app is explored");
    println!("{explored}");
    explored
}

/// The one failure of `explored`: what it is, and the steps to it.
fn only(explored: &Exploration) -> (&Violation, Vec<String>) {
    let [found] = explored.found.as_slice() else {
        panic!("one failure: {explored}");
    };
    let steps = found.steps.iter().map(ToString::to_string).collect();
    (&found.violation, steps)
}

/// Steps go to the window opened last and to the one below once it closed, and a failure in either
/// window's log is found. The test written of it takes them there too.
#[test]
fn steps_follow_the_window_on_top() {
    let press: Press = |app, name| {
        match name {
            "open" => app.windows.push((2, vec!["break", "close"])),
            "break" => app.failed(2),
            "close" => app.closes = true,
            _ => {}
        }
        None
    };
    let explored = explore(&["open", "idle"], press);
    let (violation, steps) = only(&explored);
    assert!(
        matches!(violation, Violation::Failed { .. }),
        "{violation:?}"
    );
    assert_eq!(steps, ["tap element #open", "tap element #break"]);
    let options = CodegenOptions::new("it_breaks", "launch()");
    let written = explored.found[0].to_test(&options).expect("a test");
    assert!(!written.contains("main_window"), "{written}");
    assert!(
        written.contains("top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier(\"break\")))?;")
            && written.contains("for window in driver.windows()? {"),
        "{written}"
    );
    // A window that comes and goes is no failure.
    let closes: Press = |app, name| {
        match name {
            "open" => app.windows.push((2, vec!["close"])),
            _ => app.windows.truncate(1),
        }
        None
    };
    let explored = self::explore(&["open"], closes);
    explored.assert_clean();
    assert_eq!((explored.launches, explored.screens), (1, 2), "{explored}");
}

/// What is wrong with an app beside a failure it logs: each kind is told as what it is, by the one step
/// it takes.
#[test]
fn what_an_app_may_not_do_is_told_as_it_is() {
    type Is = fn(&Violation) -> bool;
    let table: [(&str, Press, Is); 5] = [
        (
            "a contact left down",
            |app, name| {
                app.held = name == "wrong";
                None
            },
            |violation| matches!(violation, Violation::Held { pointers, .. } if pointers == &["touch 1"]),
        ),
        (
            "an element published twice",
            |app, name| {
                app.twice = name == "wrong";
                None
            },
            |violation| matches!(violation, Violation::BrokenTree { .. }),
        ),
        (
            "an app that is gone",
            |_, name| (name == "wrong").then_some(Reply::Close),
            |violation| matches!(violation, Violation::Ended { exit: None, .. }),
        ),
        (
            "an app that answers no more",
            |_, name| {
                if name == "wrong" {
                    std::thread::sleep(Duration::from_millis(400));
                }
                None
            },
            |violation| matches!(violation, Violation::Unresponsive { .. }),
        ),
        (
            "an app whose window takes nothing more, as its agent says",
            |app, name| {
                app.gives_out = (name == "wrong").then_some((0, GivesOut::Hangs));
                None
            },
            |violation| matches!(violation, Violation::Unresponsive { .. }),
        ),
    ];
    for (what, press, is) in table {
        let explored = explore(&["well", "wrong"], press);
        let (violation, steps) = only(&explored);
        assert!(is(violation), "{what}: {violation:?}");
        assert_eq!(steps, ["tap element #wrong"], "{what}");
    }
}

/// An app that says it could not do a step in time, or is busy when it is read, is not wrong.
#[test]
fn an_app_that_is_busy_is_waited_for() {
    let slow: Press = |app, name| {
        app.busy = 2;
        (name == "slow")
            .then(|| Reply::Error(refusal(ErrorCode::Timeout, "no frame came for the input")))
    };
    let explored = explore(&["slow", "quick"], slow);
    explored.assert_clean();
    assert_eq!((explored.steps, explored.launches), (40, 1), "{explored}");
}

/// A button refused because a dialog opened over the window since it was read is out of nobody's reach:
/// the steps end there, and the app is started again for others.
#[test]
fn a_dialog_over_the_window_ends_the_steps() {
    let opens: Press = |app, name| {
        if app.is_ready {
            let under = "the window has a dialog open";
            let refused = ErrorObject::not_actionable(under, ActionabilityCheck::Unblocked, None);
            return Some(Reply::Error(refused));
        }
        app.is_ready = name == "Open";
        None
    };
    let explored = explore(&["Open", "quick"], opens);
    explored.assert_clean();
    assert!(explored.launches > 1, "{explored}");
}

/// The button that opens a dialog is the one that leaves the app: it is not pressed there again, and
/// the others are, none of them under the dialog.
#[test]
fn a_dialog_is_charged_to_the_step_that_opened_it() {
    let opens: Press = |app, name| {
        if app.asks {
            app.failed(1);
        }
        app.asks = name == "Open";
        None
    };
    let explored = explore(&["Open", "quick", "other"], opens);
    explored.assert_clean();
    assert_eq!(explored.launches, 2, "{explored}");
}

/// A step is charged with its dialog though it is not waited for, or its answer never came: the step
/// after it is not taken under the dialog.
#[test]
fn a_dialog_is_charged_to_the_step_that_opened_it_unanswered_or_in_haste() {
    let opens: Press = |app, name| {
        app.asks = name == "Open";
        None
    };
    let late: Press = |app, name| {
        app.asks = name == "Open";
        let late = refusal(ErrorCode::Timeout, "no frame came for the input");
        app.asks.then_some(Reply::Error(late))
    };
    let tap = |name: &str| Step::on(Locator::identifier(name), Gesture::Tap);
    for (press, open) in [(opens, tap("Open").hurried()), (late, tap("Open"))] {
        let agents = RefCell::new(Vec::new());
        let mut app = Explore::new(|| {
            let (agent, driver) = start(&["Open", "other"], false, press)?;
            agents.borrow_mut().push(agent);
            Ok(driver)
        });
        let steps = [open, tap("other")];
        let replayed = app.replay(&steps).expect("the app runs");
        assert_eq!(replayed.taken, steps[..1]);
        assert_eq!(replayed.violation, None);
    }
}

/// What a step broke is told though it opened a dialog too.
#[test]
fn a_step_that_opens_a_dialog_is_judged_as_any_other() {
    let opens: Press = |app, name| {
        app.asks = name == "Open";
        app.twice = app.asks;
        None
    };
    let explored = explore(&["quick", "Open"], opens);
    let (violation, steps) = only(&explored);
    assert!(
        matches!(violation, Violation::BrokenTree { .. }),
        "{violation:?}"
    );
    assert_eq!(steps, ["tap element #Open"]);
}

/// An app that asks something as it opens is there all the same: each run of it ends at its first step.
#[test]
fn an_app_that_opens_with_a_dialog_is_explored_no_further() {
    let under: Press = |_, _| {
        let open = "the window has a dialog open";
        let refused = ErrorObject::not_actionable(open, ActionabilityCheck::Unblocked, None);
        Some(Reply::Error(refused))
    };
    let explored = explore_app(&["one", "two"], true, under, |_| Ok(()));
    explored.assert_clean();
}

/// An app that ends or hangs while the test's own condition is asked is told as that: the condition was
/// not broken, nobody could say.
#[test]
fn an_app_that_gives_out_under_a_condition_did_not_break_it() {
    let asks = |window: &mut Window<'_>| {
        let tree = window.read();
        tree.map(drop).map_err(|error| error.to_string())
    };
    let ends: Press = |app, name| {
        app.gives_out = (name == "wrong").then_some((1, GivesOut::Ends));
        None
    };
    let explored = explore_and(&["well", "wrong"], ends, asks);
    let (violation, steps) = only(&explored);
    assert!(
        matches!(violation, Violation::Ended { exit: None, .. }),
        "{violation:?}"
    );
    assert_eq!(steps, ["tap element #wrong"]);
    let hangs: [Press; 2] = [
        |app, name| {
            app.gives_out = (name == "wrong").then_some((1, GivesOut::Hangs));
            None
        },
        |app, name| {
            app.gives_out = (name == "wrong").then_some((1, GivesOut::IsStuck));
            None
        },
    ];
    for hangs in hangs {
        let explored = explore_and(&["well", "wrong"], hangs, asks);
        let (violation, _) = only(&explored);
        assert!(
            matches!(violation, Violation::Unresponsive { .. }),
            "{violation:?}"
        );
    }
}

/// A window that closes by itself while the test's own condition reads it broke nothing: what the condition
/// said of it counts for nothing, and it is asked of the window below.
#[test]
fn a_window_that_closes_under_a_condition_did_not_break_it() {
    let press: Press = |app, name| {
        if name == "open" {
            app.windows.push((2, vec!["close"]));
            app.gives_out = Some((1, GivesOut::Closes));
        }
        None
    };
    let (asked, refused) = (Cell::new(0), Cell::new(0));
    let explored = explore_and(&["open"], press, |window| {
        asked.set(asked.get() + 1);
        window.read().map(drop).map_err(|error| {
            refused.set(refused.get() + 1);
            error.to_string()
        })
    });
    explored.assert_clean();
    assert!(refused.get() > 0, "a window closed under it: {explored}");
    assert!(asked.get() > explored.steps, "{explored}");
}

/// A failure is told as the steps answered come to it, not as the many it was come upon by.
#[test]
fn what_is_told_is_what_the_fewest_steps_came_to() {
    let breaks: Press = |app, name| {
        if name == "break" {
            app.failed(1);
        }
        None
    };
    let explored = explore(&["one", "two", "three", "four", "break"], breaks);
    let (violation, steps) = only(&explored);
    assert_eq!(steps, ["tap element #break"]);
    assert!(explored.found[0].first > 1, "{explored}");
    let Violation::Failed { entry, .. } = violation else {
        panic!("{violation:?}");
    };
    assert_eq!(entry.message.as_deref(), Some("it broke at press 1"));
}

/// A step that found nothing to be done on may be one the failure needs, for what the app did meanwhile. It
/// is told as such, and the test written of the steps passes over what it comes to.
#[test]
fn a_step_that_could_not_be_taken_is_kept_where_it_counts() {
    let press: Press = |app, name| {
        if name == "gone" {
            app.is_ready = true;
            return Some(Reply::Error(refusal(ErrorCode::NotFound, "it is gone")));
        }
        if app.is_ready {
            app.failed(1);
        }
        None
    };
    let explored = explore(&["gone", "break"], press);
    let (_, steps) = only(&explored);
    assert_eq!(steps, ["tap element #gone", "tap element #break"]);
    assert_eq!(explored.found[0].idle, [0], "{explored}");
    let options = CodegenOptions::new("it_breaks", "launch()");
    let written = explored.found[0].to_test(&options).expect("a test");
    for line in [
        "    let _ = driver.top_window()?.act::<method::ElementTap>\
         (TapParams::new(Locator::identifier(\"gone\"))\
         .options(GestureOptions::default().timeout_ms(20)));\n",
        "    driver.top_window()?.act::<method::ElementTap>\
         (TapParams::new(Locator::identifier(\"break\")))?;\n",
    ] {
        assert!(written.contains(line), "{line}: {written}");
    }
}

/// An app that fails of itself while a step waits in vain did not fail by that step: it is told as one that
/// found nothing to be done on, last though it is, and the test written of it goes past it, as it has to once
/// the app is mended and the element is still not there.
#[test]
fn a_failure_met_while_a_step_waits_in_vain_is_not_its_doing() {
    let press: Press = |app, name| {
        (name == "gone").then(|| {
            app.failed(1);
            Reply::Error(refusal(ErrorCode::NotFound, "it is gone"))
        })
    };
    let explored = explore(&["gone", "well"], press);
    let (_, steps) = only(&explored);
    assert_eq!(steps, ["tap element #gone"]);
    assert_eq!(explored.found[0].idle, [0], "{explored}");
    let options = CodegenOptions::new("it_breaks", "launch()");
    let written = explored.found[0].to_test(&options).expect("a test");
    assert!(
        written.contains(
            "    let _ = driver.top_window()?.act::<method::ElementTap>\
             (TapParams::new(Locator::identifier(\"gone\"))"
        ),
        "{written}"
    );
}

/// A step that closes its window has the one below to settle, in the exploration and in the test written of
/// the steps, which would fail there where nothing is wrong otherwise.
#[test]
fn a_window_that_closes_as_it_settles_leaves_the_one_below() {
    let press: Press = |app, name| {
        match name {
            "open" => app.windows.push((2, vec!["close"])),
            _ => app.closes = true,
        }
        None
    };
    let (_agent, mut driver) = start(&["open"], false, press).expect("the app is there");
    let within = Duration::from_millis(20);
    let tap = |driver: &mut Driver, name: &str| {
        let button = flui_driver::Locator::identifier(name);
        let tapped = driver
            .top_window()?
            .act::<method::ElementTap>(TapParams::new(button));
        tapped.map(drop)
    };
    driver.settle(within).expect("one window settles");
    tap(&mut driver, "open").expect("the other opens");
    tap(&mut driver, "close").expect("and closes");
    driver.settle(within).expect("the first is left to settle");
    let left = driver.windows().expect("the app answers");
    assert_eq!(left, [window_id(1)]);
}

/// Whether the window has the button `name`.
fn shows(window: &mut Window<'_>, name: &str) -> Result<bool, String> {
    let tree = window.read().map_err(|error| error.to_string())?;
    let mut nodes = tree.nodes.iter();
    Ok(nodes.any(|place| place.node().identifier.as_deref() == Some(name)))
}

/// A condition that remembers what it saw is asked once of a step, though the app is busy when it is asked
/// whether it still runs: asked again it would find nothing wrong.
#[test]
fn a_condition_is_asked_once_of_a_step() {
    let press: Press = |app, name| {
        if name == "wrong" {
            app.windows[0].1 = vec!["broken"];
            app.gives_out = Some((2, GivesOut::IsBusy));
        }
        None
    };
    let is_told = Cell::new(false);
    let explored = explore_and(&["well", "wrong"], press, |window| {
        let is_broken = shows(window, "broken")?;
        if is_broken && !is_told.replace(true) {
            return Err("it is broken".to_owned());
        }
        Ok(())
    });
    let (violation, _) = only(&explored);
    assert!(
        matches!(violation, Violation::Broken { .. }),
        "{violation:?}"
    );
}

/// Where the steps shortened to do not fail again when they are run to see how often they do, or fail before
/// they are through, what is told of them is still what they last came to: the failure, and which of them found
/// nothing to be done on.
#[test]
fn what_the_steps_came_to_is_kept_when_they_fail_no_more() {
    let press: Press = |app, name| {
        if name == "gone" {
            app.is_ready = true;
            return Some(Reply::Error(refusal(ErrorCode::NotFound, "it is gone")));
        }
        if app.is_ready {
            app.windows[0].1 = vec!["broken"];
        }
        None
    };
    // Asked more than `sound` times, the condition is broken from the start of the app on, or never again.
    let run = |sound: u32, at_once: bool| {
        let (asked, failed) = (Cell::new(0), Cell::new(0));
        let explored = explore_and(&["gone", "break"], press, |window| {
            asked.set(asked.get() + 1);
            if asked.get() > sound {
                return if at_once {
                    Err("broken from the start".to_owned())
                } else {
                    Ok(())
                };
            }
            if shows(window, "broken")? {
                failed.set(failed.get() + 1);
                return Err(format!("broken for the time {}", failed.get()));
            }
            Ok(())
        });
        (explored, asked.get(), failed.get())
    };
    let (always, asked, failed) = run(u32::MAX, false);
    assert_eq!(always.found[0].again.failed, 3, "{always}");
    // Each of the last three runs asks as the app starts and after both steps.
    let sound = asked - 3 * 3;
    for (at_once, again) in [(false, 0), (true, 3)] {
        let (flaky, ..) = run(sound, at_once);
        let (violation, steps) = only(&flaky);
        assert_eq!(flaky.found[0].again.failed, again, "{flaky}");
        assert_eq!(steps, ["tap element #gone", "tap element #break"]);
        assert_eq!(flaky.found[0].idle, [0], "{flaky}");
        let Violation::Broken { message, .. } = violation else {
            panic!("{violation:?}");
        };
        assert_eq!(*message, format!("broken for the time {}", failed - 3));
    }
}

fn words(steps: &[Step]) -> Vec<String> {
    steps.iter().map(ToString::to_string).collect()
}

/// A page keeps 10,000 bytes each time it is opened and a dialog none: the page is told with what it keeps,
/// the way there and back, and the dialog as what comes to rest. Both are gone in one run of the app.
#[test]
fn a_page_that_keeps_something_each_time_is_told_from_one_that_does_not() {
    let press: Press = |app, name| {
        match name {
            "page" => {
                app.windows.push((2, vec!["back"]));
                if let HeapReading::InUse { bytes } = &mut app.heap {
                    *bytes += 10_000;
                }
            }
            "dialog" => app.windows.push((2, vec!["cancel"])),
            _ => drop(app.windows.pop()),
        }
        None
    };
    let explored = explore_and_repeat(&["page", "dialog"], press, 20, usize::MAX);
    assert!(explored.is_clean(), "{explored}");
    let mut told: Vec<_> = (explored.repeated.iter())
        .map(|repeated| (words(&repeated.round), repeated.growth, repeated.heap.len()))
        .collect();
    told.sort_by(|one, other| one.0.cmp(&other.0));
    let page = Growth::Steady {
        bytes_per_round: 10_000,
    };
    let round = |on: [&str; 2]| on.map(|on| format!("tap element #{on}")).to_vec();
    assert_eq!(
        told,
        [
            (round(["dialog", "cancel"]), Growth::Settled, 9),
            (round(["page", "back"]), page, 17),
        ],
        "{explored}"
    );
    assert!(
        explored
            .to_string()
            .contains("about 9.8 KiB stay each time: tap element #page, then tap element #back"),
        "{explored}"
    );
}

/// A page and a dialog that break as either is opened by the seventeenth press of a run or later.
const BREAKS_LATE: Press = |app, name| {
    match name {
        "page" | "dialog" if app.pressed >= 17 => app.failed(1),
        "page" => app.windows.push((2, vec!["back"])),
        "dialog" => app.windows.push((2, vec!["cancel"])),
        _ => drop(app.windows.pop()),
    }
    None
};

/// A failure met at the first step takes longer to shorten than the search has, and leaves it its time: the
/// app is started again for a second one.
#[test]
fn a_failure_leaves_the_search_its_time() {
    const LASTING: Duration = Duration::from_millis(400);
    let agents = RefCell::new(Vec::new());
    let explored = Explore::new(|| {
        // The runs that shorten it, and see three times how it fails.
        if !agents.borrow().is_empty() {
            std::thread::sleep(LASTING / 2);
        }
        let (agent, driver) = start(&["fail"], false, |app, _| {
            app.failed(1);
            None
        })?;
        agents.borrow_mut().push(agent);
        Ok(driver)
    })
    .mix(TAPS)
    .patience(Duration::from_millis(20))
    .failures(2)
    .lasting(LASTING)
    .run()
    .expect("the app is explored");
    let (_, steps) = only(&explored);
    assert_eq!(steps.len(), 1, "{explored}");
    assert!(explored.launches > 1, "{explored}");
}

/// A failure that only the ninth opening brings is found by the rounds, and shortened as any other.
#[test]
fn a_failure_the_rounds_come_upon_is_found() {
    let explored = explore_and_repeat(&["page"], BREAKS_LATE, 6, usize::MAX);
    assert!(explored.steps <= 6, "the search stays short of it");
    let (violation, steps) = only(&explored);
    assert!(
        matches!(violation, Violation::Failed { .. }),
        "{violation:?}"
    );
    assert_eq!(steps.len(), 17, "{explored}");
    assert!(explored.repeated.is_empty(), "{explored}");
    assert_eq!(explored.ways_back, 1, "{explored}");
}

/// It is found, with all the steps that led to it, though the app does not start again: neither to shorten
/// it nor for the way that is left.
#[test]
fn a_failure_of_the_rounds_outlives_the_app() {
    let buttons = &["page", "dialog"];
    let explored = explore_and_repeat(buttons, BREAKS_LATE, 6, 2);
    assert_eq!(
        explored.launches, 1,
        "the second start is that of the rounds"
    );
    let (violation, _) = only(&explored);
    assert!(
        matches!(violation, Violation::Failed { .. }),
        "{violation:?}"
    );
    assert_eq!(explored.found[0].runs, 0, "it was not shortened");
    let why = explored.cut_short.as_deref();
    assert!(
        why.is_some_and(|why| why.contains("does not start again")),
        "{why:?}"
    );
}

/// The way to where a round begins is gone first, and what a deeper page keeps is told with that way.
#[test]
fn a_round_that_begins_on_another_page_is_told_with_the_way_there() {
    let press: Press = |app, name| {
        match name {
            "page" => app.windows.push((2, vec!["more", "back"])),
            "more" => {
                app.windows.push((3, vec!["close"]));
                if let HeapReading::InUse { bytes } = &mut app.heap {
                    *bytes += 10_000;
                }
            }
            _ => drop(app.windows.pop()),
        }
        None
    };
    let explored = explore_and_repeat(&["page"], press, 20, usize::MAX);
    assert_eq!(explored.repeated.len(), 2, "{explored}");
    let deeper = (explored.repeated.iter())
        .find(|repeated| !repeated.way.is_empty())
        .expect("one begins on the page");
    assert_eq!(words(&deeper.way), ["tap element #page"]);
    assert_eq!(
        words(&deeper.round),
        ["tap element #more", "tap element #close"]
    );
    assert_eq!(deeper.keeps(), Some(10_000), "{explored}");
}

/// Two windows that open one another lead to what shows the same, and not back: the
/// windows it leaves open are no leak.
#[test]
fn a_window_like_the_one_below_is_no_way_back() {
    let press: Press = |app, name| {
        let next = u32::try_from(app.windows.len()).expect("few windows") + 1;
        let other = if name == "one" { "other" } else { "one" };
        app.windows.push((next, vec![other]));
        if let HeapReading::InUse { bytes } = &mut app.heap {
            *bytes += 10_000;
        }
        None
    };
    let explored = explore_and_repeat(&["one"], press, 6, usize::MAX);
    assert!(explored.is_clean(), "{explored}");
    assert!(explored.ways_back > 0, "it looks like one: {explored}");
    assert!(explored.repeated.is_empty(), "{explored}");
}

/// An app that ends as it is asked for its heap went wrong, as one that ends under a step does.
#[test]
fn an_app_that_ends_between_two_rounds_is_a_failure() {
    let press: Press = |app, name| {
        match name {
            "page" => app.windows.push((2, vec!["back"])),
            _ => drop(app.windows.pop()),
        }
        app.ends_asked = app.pressed == 8;
        None
    };
    let explored = explore_and_repeat(&["page"], press, 6, usize::MAX);
    let [found] = explored.found.as_slice() else {
        panic!("one failure: {explored}");
    };
    assert!(
        matches!(found.violation, Violation::Ended { .. }),
        "{explored}"
    );
    assert_eq!(found.first, 8, "{explored}");
}

/// An app that does not say what its heap holds is not gone round in, and that is told with the reason.
#[test]
fn an_app_that_reads_no_heap_says_why() {
    let press: Press = |app, name| {
        match name {
            "unread" => app.windows.push((2, vec!["back"])),
            _ => drop(app.windows.pop()),
        }
        None
    };
    let explored = explore_and_repeat(&["unread"], press, 20, usize::MAX);
    assert_eq!(
        explored.unread_heap.as_deref(),
        Some("it allocates by itself")
    );
    assert!(explored.repeated.is_empty(), "{explored}");
}

/// An app that lets no size of text be set is explored all the same, and what was not looked at is told.
#[test]
fn an_app_of_one_text_size_is_explored_at_that() {
    let agents = RefCell::new(Vec::new());
    let explored = Explore::new(|| {
        let (agent, driver) = start(&["idle"], false, |_, _| None)?;
        agents.borrow_mut().push(agent);
        Ok(driver)
    })
    .mix(TAPS)
    .patience(Duration::from_millis(20))
    .steps(5)
    .audits([])
    .at_larger_text(TextScale::DOUBLE)
    .run()
    .expect("the app is explored");
    explored.assert_clean();
    assert_eq!((explored.launches, explored.steps), (1, 5), "{explored}");
    let larger = &explored.audits_at_larger_text;
    assert_eq!((larger.answered, larger.unanswered), (0, 1), "{explored}");
    let why = larger.why_unanswered.as_deref();
    assert_eq!(why, Some("the app lets no size of text be set"));
}

/// Where another window comes up over the one whose text was made larger, that one is left for good: its larger
/// text is not taken for the app as it is once the other window closed.
#[test]
fn larger_text_that_stays_is_not_taken_for_the_app() {
    let agents = RefCell::new(Vec::new());
    let explored = Explore::new(|| {
        let mut app = app_of(&["idle"], false, |app, name| {
            app.closes = name == "close";
            None
        });
        app.resizes = true;
        let (agent, driver) = start_app(app)?;
        agents.borrow_mut().push(agent);
        Ok(driver)
    })
    .mix(TAPS)
    .patience(Duration::from_millis(20))
    .steps(12)
    .audits([])
    .at_larger_text(TextScale::DOUBLE)
    .run()
    .expect("the app is explored");
    explored.assert_clean();
    assert_eq!((explored.launches, explored.steps), (2, 12), "{explored}");
    assert_eq!(explored.defects, [], "{explored}");
}
