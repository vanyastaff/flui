//! What a call of each row of the protocol's table that names a hold leaves in the lease it was asked
//! through (ADR-0421 §3): what its `Method::change` says, and nothing of another kind.

use std::rc::Rc;
use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;

use flui_foundation::testing::CountingWaker;
use flui_interaction::focus::FocusNode;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputParams, InputSource, KeyAction, PointerAction, PointerButton,
    PointerDevice,
};
use flui_protocol::locator::Locator;
use flui_protocol::method::{self, Change, Hold, METHODS, Method, ServedBy};
use flui_protocol::overlay::{BuildState, BuildStatusParams, Diagnostic, Diagnostics};
use flui_protocol::record::RecordParams;
use flui_protocol::session::WindowHolds;
use flui_protocol::tree::WindowId;
use flui_runtime::agent::{Limits, Session};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::prelude::*;
use flui_widgets::{
    Column, EditableText, ListView, Semantics, SizedBox, Text, TextEditingController,
};
use serde_json::{Value, json};
use web_time::Instant;

use crate::agent_holds::{ask, result_of, windows};
use crate::agent_wire::{Counter, Served, greeted, service};

/// A button "Go", a field "Field" and a list "List" of 40 rows "Row n".
#[derive(Clone, StatelessView)]
struct Page {
    go: Counter,
    text: TextEditingController,
    focus: Rc<FocusNode>,
}

impl StatelessView for Page {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let field = EditableText::new(self.text.clone(), Rc::clone(&self.focus));
        let rows = ListView::builder(40, 20.0, |row| {
            Some(Text::new(format!("Row {row}")).into_view().boxed())
        });
        let list = Semantics::new()
            .container(true)
            .explicit_child_nodes(true)
            .label("List")
            .child(rows);
        Column::new((
            self.go.clone(),
            SizedBox::new(200.0, 30.0).child(field.semantic_label("Field")),
            SizedBox::new(200.0, 100.0).child(list),
        ))
    }
}

/// One conversation driving one window.
struct Driving {
    host: HeadlessHost,
    session: Session,
    waker: Waker,
    window: WindowId,
    asked: u64,
    _agent: HeadlessDevAgent,
}

impl Driving {
    fn new() -> Self {
        let service = service(Limits::default(), None);
        let mut agent = HeadlessDevAgent::attach(Served(service.clone()));
        let shown = HeadlessWindow::new(200, 200).with_text_input();
        let mut host = HeadlessHost::new(shown).with_dev_agent(&mut agent);
        host.attach(&Page {
            go: Counter {
                presses: Arc::default(),
            },
            text: TextEditingController::new(),
            focus: FocusNode::new(),
        })
        .expect("mount");
        let _ = host.pump(Duration::from_millis(16));
        let waker = CountingWaker::new().shared().waker();
        let mut session = greeted(&service, Instant::now(), &waker);
        let window = windows(&mut session, &mut host, &waker)[0];
        Self {
            host,
            session,
            waker,
            window,
            asked: 0,
            _agent: agent,
        }
    }

    fn ask(&mut self, method: &str, params: &Value) -> Value {
        self.asked += 1;
        ask(
            &mut self.session,
            &mut self.host,
            &self.waker,
            self.asked,
            method,
            params,
        )
    }

    /// What the conversation's lease on the window holds.
    fn holds(&mut self) -> WindowHolds {
        let held = result_of(self.ask("session.holds", &json!({})));
        held["windows"]
            .as_array()
            .and_then(|windows| windows.first())
            .map_or_else(
                || WindowHolds::new(self.window),
                |window| serde_json::from_value(window.clone()).expect("a window's holds"),
            )
    }

    /// Makes a hold of every kind, two of a kind that has numbers, for a call of a row that names
    /// `kind`. A recording does not start in a window that is emulated (ADR-0605 §2), so the
    /// lease holds no emulation for a row of recordings.
    fn fill(&mut self, kind: Hold) {
        let window = self.window;
        let recorded = json!(RecordParams::input(Some(window)).beside_calls());
        let left_out = (kind == Hold::Recording).then_some(Hold::Emulation);
        for (method, params) in [
            ("input.inject", pressing(window)),
            ("clock.set", clock(window, &json!({ "rate": 0.5 }))),
            ("perf.start", json!({ "window": window, "timeline": true })),
            ("recording.start", recorded.clone()),
            ("recording.start", recorded),
            ("events.subscribe", frames(window)),
            ("events.subscribe", frames(window)),
            ("overlay.show_build_status", failed_build(window)),
            ("dialog.set_answerer", answerer(window, "client")),
            ("emulation.set_preferences", larger_text(window)),
        ] {
            let row = method::find(method).expect("a row of the table");
            if left_out.is_none() || row.leaves.hold() != left_out {
                let _ = result_of(self.ask(method, &params));
            }
        }
        let held = self.holds();
        for kind in KINDS.into_iter().filter(|kind| Some(*kind) != left_out) {
            assert_ne!(without(held.clone(), kind), held, "one {kind:?} is held");
        }
    }
}

fn frames(window: WindowId) -> Value {
    json!({ "events": [{ "event": "window.frame", "window": window }] })
}

fn clock(window: WindowId, request: &Value) -> Value {
    json!({ "window": window, "request": request })
}

/// Who answers what the application asks in `window`.
fn answerer(window: WindowId, answerer: &str) -> Value {
    json!({ "window": window, "answerer": answerer })
}

/// The window's text at twice its size, and nothing else of the user's preferences.
fn larger_text(window: WindowId) -> Value {
    json!({ "window": window, "preferences": { "text_scale": 2.0 } })
}

fn failed_build(window: WindowId) -> Value {
    let mut diagnostics = Diagnostics::new();
    diagnostics.push(Diagnostic::new("expected `;`".to_owned(), None));
    json!(BuildStatusParams::new(
        window,
        BuildState::Failed(diagnostics)
    ))
}

/// The key a lease holds down here: no modifier, which a scroll would read.
const HELD_KEY: &str = "k";

fn input(window: WindowId, sources: Vec<InputSource>) -> Value {
    json!(InputParams::new(window, ActionSequence::new(sources)))
}

fn keys(actions: Vec<KeyAction>) -> InputSource {
    InputSource::Keys {
        id: "keyboard".to_owned(),
        actions,
    }
}

fn down() -> KeyAction {
    KeyAction::Down {
        key: HELD_KEY.to_owned(),
    }
}

fn up() -> KeyAction {
    KeyAction::Up {
        key: HELD_KEY.to_owned(),
    }
}

/// Puts a finger down below everything on the page and holds [`HELD_KEY`].
fn pressing(window: WindowId) -> Value {
    let finger = InputSource::Pointer {
        id: "finger".to_owned(),
        device: PointerDevice::Touch,
        actions: vec![
            PointerAction::Move {
                to: LogicalPoint::new(150.0, 190.0),
                duration_ms: 0,
                pressure: None,
            },
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
        ],
    };
    input(window, vec![finger, keys(vec![down()])])
}

/// What the row named `name` says a call with `params` does to the lease that holds `held`.
fn change_of(name: &str, params: &Value, held: &WindowHolds) -> Change {
    macro_rules! find {
        ($($ty:ident = $wire:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            match name {
                $($wire => <method::$ty as Method>::change(
                    &serde_json::from_value::<$params>(params.clone()).expect("the row's parameters"),
                    Some(held),
                ),)+
                _ => panic!("`{name}` is no window method"),
            }
        };
    }
    flui_protocol::for_each_window_method!(find)
}

/// `holds` with what it says of `kind` taken out.
fn without(mut holds: WindowHolds, kind: Hold) -> WindowHolds {
    let none = WindowHolds::new(holds.window);
    match kind {
        Hold::Input => {
            holds.pointers = none.pointers;
            holds.keys = none.keys;
            holds.gesture = none.gesture;
            holds.input_queued = none.input_queued;
        }
        Hold::Clock => holds.clock_rate = none.clock_rate,
        Hold::Span => holds.span = none.span,
        Hold::Recording => holds.recordings = none.recordings,
        Hold::Subscription => holds.subscriptions = none.subscriptions,
        Hold::Overlay => holds.build_status = none.build_status,
        Hold::Dialog => holds.dialogs = none.dialogs,
        Hold::Emulation => holds.emulated = none.emulated,
        kind => panic!("a kind this test does not know: {kind:?}"),
    }
    holds
}

const KINDS: [Hold; 8] = [
    Hold::Input,
    Hold::Clock,
    Hold::Span,
    Hold::Recording,
    Hold::Subscription,
    Hold::Overlay,
    Hold::Dialog,
    Hold::Emulation,
];

/// What `holds` says of `kind` alone.
fn only(holds: WindowHolds, kind: Hold) -> WindowHolds {
    KINDS
        .into_iter()
        .filter(|other| *other != kind)
        .fold(holds, without)
}

/// A call of a row that names a hold.
struct Call {
    method: &'static str,
    /// Its parameters, for a lease that holds this.
    params: fn(&WindowHolds) -> Value,
    /// The code it is refused with for a lease that holds nothing, and for one that holds every kind.
    refused: [Option<&'static str>; 2],
}

const fn call(
    method: &'static str,
    refused: [Option<&'static str>; 2],
    params: fn(&WindowHolds) -> Value,
) -> Call {
    Call {
        method,
        params,
        refused,
    }
}

/// A gesture's parameters: `more` with a target.
fn at(name: &str, mut more: Value) -> Value {
    more["target"] = json!({ "locator": Locator::named(name) });
    more
}

/// The number a call names where its lease holds none.
const NONE_HELD: u32 = 4000;

/// Of a call no lease is refused.
const SUCCEEDS: [Option<&str>; 2] = [None, None];

const CALLS: &[Call] = &[
    call("clock.set", SUCCEEDS, |held| {
        clock(held.window, &json!({ "rate": 0.25 }))
    }),
    call("clock.set", SUCCEEDS, |held| {
        clock(held.window, &json!({ "rate": 1.0 }))
    }),
    call("clock.set", SUCCEEDS, |held| {
        clock(held.window, &json!({ "step_ms": 16 }))
    }),
    call("clock.set", [Some("invalid_argument"); 2], |held| {
        clock(held.window, &json!({ "rate": -1.0 }))
    }),
    call("dialog.set_answerer", SUCCEEDS, |held| {
        answerer(held.window, "client")
    }),
    call("dialog.set_answerer", SUCCEEDS, |held| {
        answerer(held.window, "system")
    }),
    call("element.double_tap", SUCCEEDS, |_| at("Go", json!({}))),
    call("element.drag_to", SUCCEEDS, |_| {
        at(
            "Go",
            json!({ "to": { "locator": Locator::named("Field") } }),
        )
    }),
    call("element.fling", SUCCEEDS, |_| {
        at("List", json!({ "direction": "up", "velocity": 1000.0 }))
    }),
    call("element.long_press", SUCCEEDS, |_| at("Go", json!({}))),
    call("element.pinch", SUCCEEDS, |_| {
        at("List", json!({ "scale": 2.0 }))
    }),
    call(
        "element.press_keys",
        SUCCEEDS,
        |held| json!({ "window": held.window, "keys": ["Enter"] }),
    ),
    call("element.scroll_until_visible", SUCCEEDS, |_| {
        at("List", json!({ "until": Locator::named("Row 20") }))
    }),
    call("element.swipe", SUCCEEDS, |_| {
        at("List", json!({ "direction": "up" }))
    }),
    call("element.tap", SUCCEEDS, |_| at("Go", json!({}))),
    call("element.tap", [Some("not_found"); 2], |_| {
        at("Nowhere", json!({ "timeout_ms": 50 }))
    }),
    call("element.type_text", SUCCEEDS, |_| {
        at("Field", json!({ "text": "Ada" }))
    }),
    call(
        "emulation.set_preferences",
        SUCCEEDS,
        |held| json!({ "window": held.window, "preferences": { "brightness": "dark" } }),
    ),
    call(
        "emulation.set_preferences",
        SUCCEEDS,
        |held| json!({ "window": held.window, "preferences": {} }),
    ),
    call("events.subscribe", SUCCEEDS, |held| frames(held.window)),
    call(
        "events.unsubscribe",
        [Some("unknown_handle"), None],
        |held| {
            let number = held
                .subscriptions
                .last()
                .map_or(NONE_HELD, |number| number.get());
            json!({ "window": held.window, "subscription": number })
        },
    ),
    call("input.inject", SUCCEEDS, |held| {
        input(held.window, vec![keys(vec![down(), up()])])
    }),
    call("input.inject", SUCCEEDS, |held| {
        input(held.window, vec![keys(vec![down()])])
    }),
    call(
        "input.release_actions",
        SUCCEEDS,
        |held| json!({ "window": held.window }),
    ),
    call("overlay.show_build_status", SUCCEEDS, |held| {
        failed_build(held.window)
    }),
    call("overlay.show_build_status", SUCCEEDS, |held| {
        json!(BuildStatusParams::new(held.window, BuildState::Succeeded))
    }),
    call(
        "perf.read",
        [Some("invalid_argument"), None],
        |held| json!({ "window": held.window, "journal": "frames" }),
    ),
    call(
        "perf.start",
        [None, Some("invalid_argument")],
        |held| json!({ "window": held.window }),
    ),
    call(
        "perf.stop",
        [Some("invalid_argument"), None],
        |held| json!({ "window": held.window }),
    ),
    call("recording.start", SUCCEEDS, |held| {
        json!(RecordParams::input(Some(held.window)))
    }),
    call("recording.stop", [Some("unknown_handle"), None], |held| {
        let number = held
            .recordings
            .last()
            .map_or(NONE_HELD, |number| number.get());
        json!({ "window": held.window, "recording": number })
    }),
];

/// The numbers of the recordings and the subscriptions `holds` names.
fn numbers(holds: &WindowHolds) -> Vec<u32> {
    let recordings = holds.recordings.iter().map(|number| number.get());
    let subscriptions = holds.subscriptions.iter().map(|number| number.get());
    recordings.chain(subscriptions).collect()
}

/// Each call leaves the hold its row names as its change says, one that is refused leaves it as it
/// was, and none touches a hold of another kind: asked of a lease that holds nothing, and of one
/// that holds every kind. A call that makes a numbered hold adds one and keeps the others, and one
/// that ends it takes the one it names.
#[test]
fn every_holding_row_leaves_what_its_change_says() {
    for call in CALLS {
        let name = call.method;
        let kind = method::find(name)
            .and_then(|row| row.leaves.hold())
            .expect("a row that names a hold");
        let mut set_before: Option<WindowHolds> = None;
        for (is_full, refused) in [false, true].into_iter().zip(call.refused) {
            let mut driving = Driving::new();
            if is_full {
                driving.fill(kind);
            }
            let before = driving.holds();
            let params = (call.params)(&before);
            let change = change_of(name, &params, &before);
            let case = format!("{name} {params} ({change:?}) of a lease that holds {before:?}");
            let answer = driving.ask(name, &params);
            assert_eq!(
                answer["error"]["code"].as_str(),
                refused,
                "{case}: {answer}"
            );
            let after = driving.holds();
            assert_eq!(
                without(after.clone(), kind),
                without(before.clone(), kind),
                "{case}"
            );
            match change {
                _ if refused.is_some() => assert_eq!(after, before, "{case}"),
                Change::Passes => assert_eq!(after, before, "{case}"),
                Change::Sets => {
                    let _ = result_of(driving.ask(name, &params));
                    assert_eq!(driving.holds(), after, "{case}, again");
                    // What it sets does not depend on what the lease held.
                    let set = only(after, kind);
                    let first = set_before.get_or_insert_with(|| set.clone());
                    first.window = set.window;
                    assert_eq!(set, *first, "{case}");
                }
                Change::Makes | Change::Releases => {
                    assert_ne!(after, before, "{case}");
                    let (mut before, mut after) = (numbers(&before), numbers(&after));
                    if let Some(ended) = params.get("recording").or(params.get("subscription")) {
                        before.retain(|number| json!(number) != *ended);
                    } else if matches!(kind, Hold::Recording | Hold::Subscription) {
                        after.retain(|number| json!(number) != made_by(&answer));
                    }
                    assert_eq!(after, before, "{case}");
                }
                change => panic!("a change this test does not know: {change:?}"),
            }
        }
    }
}

/// The number of the hold a successful `answer` made.
fn made_by(answer: &Value) -> Value {
    let result = &answer["result"];
    let made = result.get("recording").or(result.get("subscription"));
    made.cloned()
        .unwrap_or_else(|| panic!("a hold's number: {answer}"))
}

/// Every row of a window that names a hold is called by the test above.
#[test]
fn every_holding_row_of_a_window_is_called() {
    for row in METHODS {
        if row.served_by == ServedBy::Agent && row.leaves.hold().is_some() {
            assert!(
                CALLS.iter().any(|call| call.method == row.name),
                "{} is called",
                row.name
            );
        }
    }
}
