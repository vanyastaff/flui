//! A pointer held across the steps of a test, for an assertion between its press and its
//! release: a [`Gesture`](flui_testing::scenario::gesture::Gesture) is one whole stroke and
//! refuses a press it does not lift, so each step here is a sequence built by hand and
//! played through [`Tester::perform`], which the window's input lease holds between steps.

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

    /// The pointer named `held-touch`, a touch contact of its own: a source apart from the
    /// `gesture-pointer-N` ones of a [`Gesture`](flui_testing::scenario::gesture::Gesture).
    pub fn touch() -> Self {
        Self::named("held-touch", PointerDevice::Touch)
    }

    /// The pointer named `held-mouse`, a mouse of its own: a source apart from the
    /// `gesture-pointer-N` ones of a [`Gesture`](flui_testing::scenario::gesture::Gesture).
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

    /// `button` goes down at `at` and stays down.
    pub fn press_button(&self, t: &mut Tester, at: LogicalPoint, button: PointerButton) {
        self.step(
            t,
            vec![
                PointerAction::Move {
                    to: at,
                    duration_ms: 0,
                    pressure: None,
                },
                PointerAction::Down {
                    button,
                    pressure: None,
                },
            ],
        );
    }

    /// `button` lifts.
    pub fn release_button(&self, t: &mut Tester, button: PointerButton) {
        self.step(t, vec![PointerAction::Up { button }]);
    }

    /// The pointer jumps to `to`, in one tick, still down.
    pub fn move_to(&self, t: &mut Tester, to: LogicalPoint) {
        self.step(
            t,
            vec![PointerAction::Move {
                to,
                duration_ms: 0,
                pressure: None,
            }],
        );
    }

    /// The pointer moves through `points` a frame apart, in one step of the test, still down:
    /// the samples of a stroke whose speed a release reads, which moves played a step each do
    /// not space evenly.
    pub fn sweep(&self, t: &mut Tester, points: &[LogicalPoint]) {
        self.step(t, Self::moves(points));
    }

    /// [`Self::sweep`] that lifts at the last point while it still moves: a release that
    /// flings.
    pub fn flick(&self, t: &mut Tester, points: &[LogicalPoint]) {
        let mut actions = Self::moves(points);
        actions.push(PointerAction::Up {
            button: PointerButton::Primary,
        });
        self.step(t, actions);
    }

    fn moves(points: &[LogicalPoint]) -> Vec<PointerAction> {
        points
            .iter()
            .map(|&to| PointerAction::Move {
                to,
                duration_ms: 16,
                pressure: None,
            })
            .collect()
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
