//! What `input.perform_actions` leaves held in the window it is asked of (ADR-0421 §3): what its
//! row's change says, and nothing of another kind. The driver composes the row; the rows the agent
//! serves are held to theirs in `flui-runtime`.

use flui_driver::Driver;
use flui_driver::protocol::geometry::LogicalPoint;
use flui_driver::protocol::input::{
    ActionSequence, InputParams, InputSource, KeyAction, PointerAction, PointerButton,
    PointerDevice,
};
use flui_driver::protocol::method::{Change, InputPerformActions, Method};
use flui_driver::protocol::session::WindowHolds;
use flui_driver::protocol::tree::WindowId;
use serde_json::json;

use crate::trace::stepper;

fn finger(actions: Vec<PointerAction>) -> InputSource {
    InputSource::Pointer {
        id: "finger".to_owned(),
        device: PointerDevice::Touch,
        actions,
    }
}

/// Below everything on the page.
fn move_to(x: f64) -> PointerAction {
    PointerAction::Move {
        to: LogicalPoint::new(x, 590.0),
        duration_ms: 0,
        pressure: None,
    }
}

const PRESS: PointerAction = PointerAction::Down {
    button: PointerButton::Primary,
    pressure: None,
};

const LIFT: PointerAction = PointerAction::Up {
    button: PointerButton::Primary,
};

fn keyboard(actions: Vec<KeyAction>) -> InputSource {
    InputSource::Keys {
        id: "keyboard".to_owned(),
        actions,
    }
}

fn down() -> KeyAction {
    KeyAction::Down {
        key: "k".to_owned(),
    }
}

fn up() -> KeyAction {
    KeyAction::Up {
        key: "k".to_owned(),
    }
}

fn holds(driver: &mut Driver, window: WindowId) -> WindowHolds {
    let held = driver
        .call_value("session.holds", json!({}))
        .expect("the app lists its holds");
    held["windows"]
        .as_array()
        .and_then(|windows| windows.first())
        .map_or_else(
            || WindowHolds::new(window),
            |held| serde_json::from_value(held.clone()).expect("a window's holds"),
        )
}

/// Holds a finger, a key and one of each other kind but the span.
fn fill(driver: &mut Driver, window: WindowId) {
    let pressing = InputParams::new(
        window,
        ActionSequence::new(vec![
            finger(vec![move_to(150.0), PRESS]),
            keyboard(vec![down()]),
        ]),
    );
    for (method, params) in [
        ("input.inject", json!(pressing)),
        (
            "clock.set",
            json!({ "window": window, "request": { "rate": 0.5 } }),
        ),
        (
            "recording.start",
            json!({ "window": window, "layers": ["input"] }),
        ),
        (
            "events.subscribe",
            json!({ "events": [{ "event": "window.frame" }] }),
        ),
    ] {
        driver
            .call_value(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error}"));
    }
}

/// Sequences over a lease that holds nothing, and over one that holds a finger down, a key down and
/// holds of other kinds: the second column says whether each leaves the held input as it was, where
/// it is asked. Not asked are a press of a finger that is down, which makes a hold that is there already,
/// and a lift of one that is not.
#[test]
fn a_sequence_leaves_held_what_its_change_says() {
    let sequences = [
        (
            vec![keyboard(vec![down(), up()])],
            [Some(true), Some(false)],
        ),
        (vec![keyboard(vec![down()])], [Some(false), Some(true)]),
        (vec![finger(vec![move_to(160.0)])], [Some(true), Some(true)]),
        (
            vec![finger(vec![move_to(160.0), PRESS, LIFT])],
            [Some(true), Some(false)],
        ),
        (
            vec![finger(vec![move_to(160.0), PRESS])],
            [Some(false), None],
        ),
        (vec![finger(vec![LIFT])], [None, Some(false)]),
    ];
    for (sources, passes) in sequences {
        for (is_full, passes) in [false, true].into_iter().zip(passes) {
            let Some(passes) = passes else { continue };
            let mut driver = stepper(1);
            let window = driver.main_window().expect("its window").id();
            if is_full {
                fill(&mut driver, window);
            }
            let before = holds(&mut driver, window);
            let params = InputParams::new(window, ActionSequence::new(sources.clone()));
            let change = InputPerformActions::change(&params, Some(&before));
            let case = format!("{sources:?} of {before:?}");
            assert_eq!(change == Change::Passes, passes, "{case}: {change:?}");

            let answer = driver
                .call_value(InputPerformActions::NAME, json!(params))
                .unwrap_or_else(|error| panic!("{case}: {error}"));
            assert_eq!(answer["effect"]["kind"], "ran", "{case}");
            let mut after = holds(&mut driver, window);
            assert_eq!(after == before, passes, "{case}: {after:?}");
            after.pointers.clone_from(&before.pointers);
            after.keys.clone_from(&before.keys);
            assert_eq!(after, before, "{case}: a hold of another kind");
        }
    }
}
