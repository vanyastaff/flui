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

/// One pointer of a device, which keeps its name across the steps; two named alike are one.
pub struct Contact {
    id: String,
    device: PointerDevice,
}

impl Contact {
    /// The pointer named `id` of `device`.
    pub fn named(id: &str, device: PointerDevice) -> Self {
        Self {
            id: id.to_owned(),
            device,
        }
    }

    /// The window's one touch contact.
    pub fn touch() -> Self {
        Self::named("held-touch", PointerDevice::Touch)
    }

    /// The window's one mouse.
    pub fn mouse() -> Self {
        Self::named("held-mouse", PointerDevice::Mouse)
    }

    fn step(&self, t: &mut Tester, actions: Vec<PointerAction>) {
        t.perform(&ActionSequence::new(vec![InputSource::Pointer {
            id: self.id.clone(),
            device: self.device,
            actions,
        }]));
    }

    /// The primary button goes down at `at` and stays down.
    pub fn press(&self, t: &mut Tester, at: LogicalPoint) {
        self.step(
            t,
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

    /// The pointer moves to `to` over `over`, in steps of a frame.
    pub fn move_to(&self, t: &mut Tester, to: LogicalPoint, over: Duration) {
        self.step(
            t,
            vec![PointerAction::Move {
                to,
                duration_ms: u64::try_from(over.as_millis()).expect("a short move"),
                pressure: None,
            }],
        );
    }

    /// The pointer lifts.
    pub fn release(&self, t: &mut Tester) {
        self.step(
            t,
            vec![PointerAction::Up {
                button: PointerButton::Primary,
            }],
        );
    }

    /// The platform takes the contact away: it lets go without a release.
    pub fn cancel(&self, t: &mut Tester) {
        self.step(t, vec![PointerAction::Cancel]);
    }
}
