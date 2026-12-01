//! A pointer held across the steps of a test, for an assertion between its press and its
//! release: a [`Gesture`](flui_testing::scenario::gesture::Gesture) is one whole stroke and
//! refuses a press it does not lift, so each step here is a sequence built by hand and
//! played through [`Tester::perform`], which the window's input lease holds between steps.

use std::time::Duration;

use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputSource, PointerAction, PointerButton, PointerDevice,
};
use flui_testing::scenario::Tester;

/// One step of the held pointer `device`.
fn step(t: &mut Tester, device: PointerDevice, actions: Vec<PointerAction>) {
    t.perform(&ActionSequence::new(vec![InputSource::Pointer {
        id: format!("held-{device:?}"),
        device,
        actions,
    }]));
}

/// The primary button of `device` goes down at `at` and stays down.
pub fn press(t: &mut Tester, device: PointerDevice, at: LogicalPoint) {
    step(
        t,
        device,
        vec![
            PointerAction::Move {
                to: at,
                duration_ms: 0,
                pressure: None,
            },
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
        ],
    );
}

/// The held pointer moves to `to` over `over`, in steps of a frame.
pub fn move_to(t: &mut Tester, device: PointerDevice, to: LogicalPoint, over: Duration) {
    step(
        t,
        device,
        vec![PointerAction::Move {
            to,
            duration_ms: u64::try_from(over.as_millis()).expect("a short move"),
            pressure: None,
        }],
    );
}

/// The held pointer lifts.
pub fn release(t: &mut Tester, device: PointerDevice) {
    step(
        t,
        device,
        vec![PointerAction::Up {
            button: PointerButton::Primary,
        }],
    );
}
