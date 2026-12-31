//! What each row of the method table leaves and needs, and when a call of it may be sent again
//! (ADR-0421 §3, §4).

use std::collections::BTreeMap;

use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputParams, InputSource, KeyAction, PointerAction, PointerButton,
    PointerDevice, ScrollPhase, ScrollPrecision, ScrollUnit, TrackpadAction, WheelAction,
};
use flui_protocol::method::{
    self, Authority, Change, Hold, Leaves, METHODS, Method, MethodRow, ServedBy,
};
use flui_protocol::session::WindowHolds;
use flui_protocol::tree::WindowId;
use serde_json::json;

/// Each row's words match ADR-0421 §3's table, the constants of its type match its row, and a
/// row a lane serves needs `os`.
#[test]
fn every_row_states_what_it_leaves() {
    let input = Leaves::Plays(Hold::Input);
    let references = (Leaves::Nothing, Some(Authority::References));
    let stated: BTreeMap<&str, (Leaves, Option<Authority>)> = [
        ("app.launch", (Leaves::Nothing, Some(Authority::Launch))),
        ("clock.set", (Leaves::Touches(Hold::Clock), None)),
        (
            "dialog.answer_path",
            (Leaves::Nothing, Some(Authority::Files)),
        ),
        ("audit.text_scale", (Leaves::Plays(Hold::Emulation), None)),
        ("dialog.set_answerer", (Leaves::Touches(Hold::Dialog), None)),
        ("element.double_tap", (input, None)),
        ("element.drag_to", (input, None)),
        ("element.fling", (input, None)),
        ("element.long_press", (input, None)),
        ("element.pinch", (input, None)),
        ("element.press_keys", (input, None)),
        ("element.scroll_until_visible", (input, None)),
        ("element.swipe", (input, None)),
        ("element.tap", (input, None)),
        ("element.type_text", (input, None)),
        (
            "emulation.set_preferences",
            (Leaves::Touches(Hold::Emulation), None),
        ),
        (
            "events.subscribe",
            (Leaves::Makes(Hold::Subscription), None),
        ),
        (
            "events.unsubscribe",
            (Leaves::Touches(Hold::Subscription), None),
        ),
        ("input.inject", (Leaves::Makes(Hold::Input), None)),
        ("input.perform_actions", (Leaves::Makes(Hold::Input), None)),
        (
            "input.release_actions",
            (Leaves::Touches(Hold::Input), None),
        ),
        (
            "overlay.show_build_status",
            (Leaves::Touches(Hold::Overlay), None),
        ),
        ("perf.explain", (Leaves::Touches(Hold::Span), None)),
        ("perf.read", (Leaves::Touches(Hold::Span), None)),
        ("perf.start", (Leaves::Makes(Hold::Span), None)),
        ("perf.stop", (Leaves::Touches(Hold::Span), None)),
        ("recording.start", (Leaves::Makes(Hold::Recording), None)),
        ("recording.stop", (Leaves::Touches(Hold::Recording), None)),
        ("references.accept", references),
        ("references.refuse", references),
        ("session.attach", (Leaves::Nothing, Some(Authority::Attach))),
    ]
    .into_iter()
    .collect();
    for name in stated.keys() {
        assert!(
            method::find(name).is_some(),
            "`{name}` is a row of the table"
        );
    }
    for row in METHODS {
        let expected = stated
            .get(row.name)
            .copied()
            .unwrap_or((Leaves::Nothing, None));
        assert_eq!((row.leaves, row.needs), expected, "{}", row.name);
        if row.served_by == ServedBy::Lane {
            assert_eq!(row.needs, Some(Authority::Os), "{}", row.name);
        }
    }

    macro_rules! constants {
        ($(
            $(#[$meta:meta])*
            $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
                $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;
        )+) => {
            [$(MethodRow::of::<method::$ty>()),+]
        };
    }
    let rows: &[MethodRow] = &flui_protocol::for_each_method!(constants);
    assert_eq!(rows, METHODS, "each type's constants are its row");
}

/// `$ty`'s parameters, read from `$json` as the wire spells them.
macro_rules! params {
    ($ty:ident, $json:expr $(,)?) => {
        serde_json::from_value::<<method::$ty as Method>::Params>($json)
            .unwrap_or_else(|error| panic!("`{}` parameters: {error}", method::$ty::NAME))
    };
}

fn window() -> WindowId {
    WindowId::nth(3).expect("a window handle is numbered from 1")
}

/// A call's change from a lease that holds nothing, and whether it repeats.
type Outcome = (Change, bool);

/// `M`'s change for `params` from a lease that holds nothing, and whether the call repeats.
fn outcome<M: Method>(params: &M::Params) -> Outcome {
    (M::change(params, None), M::repeats(params))
}

fn pointer(id: &str, actions: Vec<PointerAction>) -> InputSource {
    InputSource::Pointer {
        id: id.to_owned(),
        device: PointerDevice::default(),
        actions,
    }
}

fn down() -> PointerAction {
    PointerAction::Down {
        button: PointerButton::default(),
        pressure: None,
    }
}

fn up() -> PointerAction {
    PointerAction::Up {
        button: PointerButton::default(),
    }
}

fn keys(actions: Vec<KeyAction>) -> InputSource {
    InputSource::Keys {
        id: "keyboard".to_owned(),
        actions,
    }
}

fn key_down(key: &str) -> KeyAction {
    KeyAction::Down {
        key: key.to_owned(),
    }
}

fn key_up(key: &str) -> KeyAction {
    KeyAction::Up {
        key: key.to_owned(),
    }
}

fn inject(sources: Vec<InputSource>) -> InputParams {
    InputParams::new(window(), ActionSequence::new(sources))
}

/// A call repeats exactly when its row changes nothing of the app and the call passes or sets:
/// a read and a build status go again, a start, a stop, and anything that acts do not
/// (ADR-0421 §4). Input passes or makes by what `held` lists.
#[test]
fn a_call_repeats_only_when_it_changes_nothing_and_passes_or_sets() {
    let window = serde_json::to_value(window()).expect("a window id serializes");
    let read = params!(WindowSnapshot, json!({ "window": window }));
    let status = params!(
        OverlayShowBuildStatus,
        json!({ "window": window, "state": "building" }),
    );
    let span = params!(PerfStart, json!({ "window": window }));
    let span_stop = params!(PerfStop, json!({ "window": window }));
    let recording = params!(
        RecordingStart,
        json!({ "window": window, "layers": ["input"] })
    );
    let recording_stop = params!(RecordingStop, json!({ "window": window, "recording": 1 }));
    let subscribe = params!(
        EventsSubscribe,
        json!({ "events": [{ "event": "window.frame", "window": window }] }),
    );
    let unsubscribe = params!(
        EventsUnsubscribe,
        json!({ "window": window, "subscription": 1 })
    );
    let rate = params!(
        ClockSet,
        json!({ "window": window, "request": { "rate": 0.0 } })
    );
    let step = params!(
        ClockSet,
        json!({ "window": window, "request": { "step_ms": 16 } })
    );
    let clock_read = params!(ClockSet, json!({ "window": window }));
    let answerer = params!(
        DialogSetAnswerer,
        json!({ "window": window, "answerer": "client" })
    );
    let emulated = params!(
        EmulationSetPreferences,
        json!({ "window": window, "preferences": {} })
    );
    let release = params!(InputReleaseActions, json!({ "window": window }));
    let tap = inject(vec![pointer("finger", vec![down(), up()])]);
    let press = inject(vec![pointer("finger", vec![down()])]);

    let cases: [(&str, Outcome, Outcome); 17] = [
        (
            "a read",
            outcome::<method::WindowSnapshot>(&read),
            (Change::Passes, true),
        ),
        (
            "a build status",
            outcome::<method::OverlayShowBuildStatus>(&status),
            (Change::Sets, true),
        ),
        (
            "perf.start",
            outcome::<method::PerfStart>(&span),
            (Change::Makes, false),
        ),
        (
            "perf.stop",
            outcome::<method::PerfStop>(&span_stop),
            (Change::Releases, false),
        ),
        (
            "recording.start",
            outcome::<method::RecordingStart>(&recording),
            (Change::Makes, false),
        ),
        (
            "recording.stop",
            outcome::<method::RecordingStop>(&recording_stop),
            (Change::Releases, false),
        ),
        (
            "events.subscribe",
            outcome::<method::EventsSubscribe>(&subscribe),
            (Change::Makes, false),
        ),
        (
            "events.unsubscribe",
            outcome::<method::EventsUnsubscribe>(&unsubscribe),
            (Change::Releases, false),
        ),
        (
            "a clock rate",
            outcome::<method::ClockSet>(&rate),
            (Change::Sets, false),
        ),
        (
            "a clock step",
            outcome::<method::ClockSet>(&step),
            (Change::Passes, false),
        ),
        (
            "a clock read",
            outcome::<method::ClockSet>(&clock_read),
            (Change::Passes, false),
        ),
        (
            "a release",
            outcome::<method::InputReleaseActions>(&release),
            (Change::Sets, false),
        ),
        (
            "an answerer",
            outcome::<method::DialogSetAnswerer>(&answerer),
            (Change::Sets, false),
        ),
        (
            "an emulated preference",
            outcome::<method::EmulationSetPreferences>(&emulated),
            (Change::Sets, false),
        ),
        (
            "a tap injected",
            outcome::<method::InputInject>(&tap),
            (Change::Passes, false),
        ),
        (
            "a press injected",
            outcome::<method::InputInject>(&press),
            (Change::Makes, false),
        ),
        (
            "a press performed",
            outcome::<method::InputPerformActions>(&press),
            (Change::Makes, false),
        ),
    ];
    for (case, outcome, expected) in cases {
        assert_eq!(outcome, expected, "{case}");
    }

    // Input against what the lease holds: a key held and a pointer down.
    let mut held = WindowHolds::new(self::window());
    held.pointers = vec!["finger".to_owned()];
    held.keys = vec!["Shift".to_owned()];
    let input: [(&str, InputParams, Change); 7] = [
        (
            "a held pointer moved",
            inject(vec![pointer(
                "finger",
                vec![PointerAction::Move {
                    to: flui_protocol::geometry::LogicalPoint::new(4.0, 4.0),
                    duration_ms: 0,
                    pressure: None,
                }],
            )]),
            Change::Passes,
        ),
        (
            "a held pointer lifted",
            inject(vec![pointer("finger", vec![up()])]),
            Change::Makes,
        ),
        (
            "another pointer tapped",
            inject(vec![pointer("mouse", vec![down(), up()])]),
            Change::Passes,
        ),
        (
            "a key typed under the held one",
            inject(vec![keys(vec![key_down("a"), key_up("a")])]),
            Change::Passes,
        ),
        (
            "the held key released",
            inject(vec![keys(vec![key_up("Shift")])]),
            Change::Makes,
        ),
        (
            "a key left down",
            inject(vec![keys(vec![key_down("Control")])]),
            Change::Makes,
        ),
        (
            "a trackpad gesture begun",
            inject(vec![InputSource::Trackpad {
                id: "pad".to_owned(),
                actions: vec![TrackpadAction::Begin {
                    at: flui_protocol::geometry::LogicalPoint::new(4.0, 4.0),
                }],
            }]),
            Change::Makes,
        ),
    ];
    for (case, params, expected) in input {
        assert_eq!(
            <method::InputInject as Method>::change(&params, Some(&held)),
            expected,
            "{case}"
        );
        assert_eq!(
            <method::InputPerformActions as Method>::change(&params, Some(&held)),
            expected,
            "{case}"
        );
    }
    let lifted = inject(vec![pointer("finger", vec![up()])]);
    assert_eq!(
        <method::InputInject as Method>::change(&lifted, None),
        Change::Passes,
        "from no lease, a lift of nothing pressed leaves nothing"
    );

    // Input read tick by tick across sources, against a lease that holds a gesture, a pointer,
    // or nothing.
    let nothing = WindowHolds::new(self::window());
    let mut gesture = WindowHolds::new(self::window());
    gesture.gesture = true;
    let mut finger = WindowHolds::new(self::window());
    finger.pointers = vec!["finger".to_owned()];
    let pause = || KeyAction::Pause { duration_ms: 0 };
    let pad_pause = || TrackpadAction::Pause { duration_ms: 0 };
    let begin = || TrackpadAction::Begin {
        at: LogicalPoint::new(4.0, 4.0),
    };
    let ticks: [(&str, &WindowHolds, InputParams, Change); 19] = [
        (
            "a held gesture taken back by another pointer's cancel",
            &gesture,
            inject(vec![pointer("mouse", vec![PointerAction::Cancel])]),
            Change::Makes,
        ),
        (
            "a held gesture taken back by a contact that cancels its press",
            &gesture,
            inject(vec![pointer("mouse", vec![down(), PointerAction::Cancel])]),
            Change::Makes,
        ),
        (
            "another pointer's press cancelled, no gesture held",
            &nothing,
            inject(vec![pointer("mouse", vec![down(), PointerAction::Cancel])]),
            Change::Passes,
        ),
        (
            "another pointer pressed twice and lifted once",
            &nothing,
            inject(vec![pointer("mouse", vec![down(), down(), up()])]),
            Change::Passes,
        ),
        (
            "a held contact pressed",
            &finger,
            inject(vec![pointer("finger", vec![down()])]),
            Change::Makes,
        ),
        (
            "a held contact cancelled",
            &finger,
            inject(vec![pointer("finger", vec![PointerAction::Cancel])]),
            Change::Makes,
        ),
        (
            "a key one source lifts at tick 0 and another presses at tick 1",
            &nothing,
            inject(vec![
                keys_of("left", vec![pause(), key_down("a")]),
                keys_of("right", vec![key_up("a"), pause()]),
            ]),
            Change::Makes,
        ),
        (
            "a key one source presses at tick 0 and another lifts at tick 1",
            &nothing,
            inject(vec![
                keys_of("left", vec![key_down("a"), pause()]),
                keys_of("right", vec![pause(), key_up("a")]),
            ]),
            Change::Passes,
        ),
        (
            "a wheel's phase opened while a trackpad's gesture is under way",
            &nothing,
            inject(vec![
                wheel(vec![
                    WheelAction::Pause { duration_ms: 0 },
                    scroll(Some(ScrollPhase::Began)),
                ]),
                trackpad(vec![begin(), TrackpadAction::End]),
            ]),
            Change::Makes,
        ),
        (
            "a wheel's gesture after a trackpad's ended",
            &nothing,
            inject(vec![
                trackpad(vec![begin(), TrackpadAction::End]),
                wheel(vec![
                    WheelAction::Pause { duration_ms: 0 },
                    WheelAction::Pause { duration_ms: 0 },
                    scroll(Some(ScrollPhase::Began)),
                    scroll(Some(ScrollPhase::Ended)),
                ]),
            ]),
            Change::Passes,
        ),
        (
            "a wheel's gesture opened and closed by its momentum",
            &nothing,
            inject(vec![wheel(vec![
                scroll(Some(ScrollPhase::Began)),
                scroll(Some(ScrollPhase::MomentumEnded)),
            ])]),
            Change::Passes,
        ),
        (
            "a wheel's gesture cancelled",
            &nothing,
            inject(vec![wheel(vec![
                scroll(Some(ScrollPhase::Began)),
                scroll(Some(ScrollPhase::Cancelled)),
            ])]),
            Change::Passes,
        ),
        (
            "a wheel's gesture left open",
            &nothing,
            inject(vec![wheel(vec![scroll(Some(ScrollPhase::Began))])]),
            Change::Makes,
        ),
        (
            "a wheel's ticks outside a gesture",
            &nothing,
            inject(vec![wheel(vec![scroll(None), scroll(None)])]),
            Change::Passes,
        ),
        (
            "the held gesture closed by a wheel",
            &gesture,
            inject(vec![wheel(vec![scroll(Some(ScrollPhase::Ended))])]),
            Change::Makes,
        ),
        (
            "a trackpad's gesture begun and ended",
            &nothing,
            inject(vec![trackpad(vec![
                begin(),
                pad_pause(),
                TrackpadAction::End,
            ])]),
            Change::Passes,
        ),
        (
            "the held gesture ended by a trackpad",
            &gesture,
            inject(vec![trackpad(vec![TrackpadAction::End])]),
            Change::Makes,
        ),
        (
            "the held gesture left under way",
            &gesture,
            inject(vec![keys(vec![key_down("a"), key_up("a")])]),
            Change::Passes,
        ),
        (
            "committed text",
            &nothing,
            inject(vec![InputSource::Text {
                text: "a".to_owned(),
            }]),
            Change::Passes,
        ),
    ];
    for (case, held, params, expected) in ticks {
        assert_eq!(
            <method::InputInject as Method>::change(&params, Some(held)),
            expected,
            "{case}"
        );
        assert_eq!(
            <method::InputPerformActions as Method>::change(&params, Some(held)),
            expected,
            "{case}"
        );
    }
}

fn keys_of(id: &str, actions: Vec<KeyAction>) -> InputSource {
    InputSource::Keys {
        id: id.to_owned(),
        actions,
    }
}

fn wheel(actions: Vec<WheelAction>) -> InputSource {
    InputSource::Wheel {
        id: "wheel".to_owned(),
        actions,
    }
}

fn scroll(phase: Option<ScrollPhase>) -> WheelAction {
    WheelAction::Scroll {
        at: LogicalPoint::new(4.0, 4.0),
        delta_x: 0.0,
        delta_y: 10.0,
        unit: ScrollUnit::default(),
        precision: ScrollPrecision::default(),
        phase,
    }
}

fn trackpad(actions: Vec<TrackpadAction>) -> InputSource {
    InputSource::Trackpad {
        id: "pad".to_owned(),
        actions,
    }
}
