//! [`HeldPointer`]: one pointer the test holds between its steps, for an assertion between a
//! press and its release (ADR-0400 §2).
//!
//! A [`Gesture`](super::gesture::Gesture) is one whole stroke and refuses a press it does not
//! lift. A held pointer is the other shape: each of its verbs is one sequence played through
//! [`Tester::perform`], and the window's input lease keeps the press, the position and the
//! buttons between them, so the test holds nothing but the pointer's name. The counterpart in
//! Flutter 3.50.1's `flutter_test` is `TestGesture` (`startGesture`, `moveTo`, `up`, `cancel`),
//! in Compose `performTouchInput { down(); moveTo(); up() }`, in Playwright `page.mouse.down`,
//! `move` and `up`.
//!
//! Only a tester with its agent ([`Observed`]) has a lease, so only it holds a pointer; a cost
//! scenario ([`Unobserved`](super::Unobserved)) plays whole gestures.
//!
//! # A stroke a release reads the speed of
//!
//! The window reports a pointer at most once a frame ([`FRAME`](super::FRAME)), and a step of
//! the test lasts one frame or two, so moves played a step each are not evenly spaced in time: a
//! recognizer that fits a speed to them reads a stroke that slows down or turns back. A stroke
//! whose release speed the test reads is played in one step, [`sweep`](HeldPointer::sweep) or
//! [`flick`](HeldPointer::flick), which report its points a frame apart.
//!
//! ```
//! use flui_protocol::geometry::LogicalPoint;
//! use flui_testing::scenario::{HeldPointer, Tester};
//! use flui_widgets::SizedBox;
//!
//! let mut t = Tester::mount(SizedBox::new(200.0, 200.0));
//! let finger = HeldPointer::touch();
//! finger.press(&mut t, LogicalPoint::new(100.0, 150.0));
//! // The press is held here: read what it shows.
//! finger.sweep(
//!     &mut t,
//!     &[LogicalPoint::new(100.0, 120.0), LogicalPoint::new(100.0, 90.0)],
//! );
//! finger.release(&mut t);
//! t.finish();
//! ```

use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputSource, PointerAction, PointerButton, PointerDevice,
};

use super::gesture::Pointer;
use super::headless::{FRAME, Headless, Observed};
use super::tester::Tester;

/// One pointer of a device, which keeps its name across the steps of a test: two named alike
/// are one pointer, and two pointers down at once have two names.
///
/// Every verb is one step of the tester's journal, at the caller's line, and panics as
/// [`Tester::perform`] does. A pointer the test leaves down is let go by the end of the test,
/// which cancels it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPointer {
    id: String,
    device: PointerDevice,
}

impl HeldPointer {
    /// The pointer named `id` of `device`. A name is one pointer for the whole test: it keeps
    /// the kind of device it was first used as.
    #[must_use]
    pub fn named(id: impl Into<String>, device: PointerDevice) -> Self {
        Self {
            id: id.into(),
            device,
        }
    }

    /// The touch contact named `held-touch`: a source apart from the `gesture-pointer-N` ones of
    /// a [`Gesture`](super::gesture::Gesture).
    #[must_use]
    pub fn touch() -> Self {
        Self::named("held-touch", PointerDevice::Touch)
    }

    /// The mouse named `held-mouse`.
    #[must_use]
    pub fn mouse() -> Self {
        Self::named("held-mouse", PointerDevice::Mouse)
    }

    /// The pen named `held-pen`.
    #[must_use]
    pub fn pen() -> Self {
        Self::named("held-pen", PointerDevice::Pen)
    }

    /// The primary button goes down at `at`, or the contact touches there, and stays down.
    #[track_caller]
    pub fn press(&self, t: &mut Tester<Headless<Observed>>, at: LogicalPoint) {
        self.press_button(t, at, PointerButton::Primary);
    }

    /// `button` goes down at `at` and stays down.
    #[track_caller]
    pub fn press_button(
        &self,
        t: &mut Tester<Headless<Observed>>,
        at: LogicalPoint,
        button: PointerButton,
    ) {
        self.step(
            t,
            vec![
                jump(at),
                PointerAction::Down {
                    button,
                    pressure: None,
                },
            ],
        );
    }

    /// The pointer jumps to `to` in one report, whatever it holds.
    #[track_caller]
    pub fn move_to(&self, t: &mut Tester<Headless<Observed>>, to: LogicalPoint) {
        self.step(t, vec![jump(to)]);
    }

    /// The pointer moves through `points`, one report a frame, in one step of the test: the
    /// evenly spaced samples of a stroke whose speed a later release reads.
    #[track_caller]
    pub fn sweep(&self, t: &mut Tester<Headless<Observed>>, points: &[LogicalPoint]) {
        self.step(t, through(points));
    }

    /// [`sweep`](Self::sweep) that lifts the primary button at the last point a frame after it
    /// arrives, while the stroke still moves: a release that flings.
    #[track_caller]
    pub fn flick(&self, t: &mut Tester<Headless<Observed>>, points: &[LogicalPoint]) {
        let mut actions = through(points);
        actions.push(PointerAction::Up {
            button: PointerButton::Primary,
        });
        self.step(t, actions);
    }

    /// The primary button lifts, or the contact does, where the pointer is.
    #[track_caller]
    pub fn release(&self, t: &mut Tester<Headless<Observed>>) {
        self.release_button(t, PointerButton::Primary);
    }

    /// `button` lifts where the pointer is.
    #[track_caller]
    pub fn release_button(&self, t: &mut Tester<Headless<Observed>>, button: PointerButton) {
        self.step(t, vec![PointerAction::Up { button }]);
    }

    /// The platform takes the pointer away: every button it holds is let go without a release.
    #[track_caller]
    pub fn cancel(&self, t: &mut Tester<Headless<Observed>>) {
        self.step(t, vec![PointerAction::Cancel]);
    }

    /// A path of this pointer's device that starts at `at`, for [`play`](Self::play).
    #[must_use]
    pub fn path(&self, at: LogicalPoint) -> Pointer {
        Pointer::new(self.device, at)
    }

    /// Plays `path` as one step, and keeps whatever it leaves pressed: a press and the moves
    /// after it in one step, a hold of a stated time, a second button. The verbs above are the
    /// one-action paths.
    ///
    /// # Panics
    ///
    /// When `path` is of another device than this pointer: a name keeps its kind of device.
    #[track_caller]
    pub fn play(&self, t: &mut Tester<Headless<Observed>>, path: Pointer) {
        let (device, actions) = path.into_parts();
        assert_eq!(
            device, self.device,
            "the pointer `{}` is a {:?} and cannot play a {device:?} path",
            self.id, self.device
        );
        self.step(t, actions);
    }

    /// The sequence of `actions` for this pointer alone, as each verb sends it: what a test
    /// plays through [`Tester::try_perform`] to read the refusal of a step.
    #[must_use]
    pub fn sequence(&self, actions: Vec<PointerAction>) -> ActionSequence {
        ActionSequence::new(vec![InputSource::Pointer {
            id: self.id.clone(),
            device: self.device,
            actions,
        }])
    }

    #[track_caller]
    fn step(&self, t: &mut Tester<Headless<Observed>>, actions: Vec<PointerAction>) {
        t.perform(&self.sequence(actions));
    }
}

/// A move to `to` in one report.
fn jump(to: LogicalPoint) -> PointerAction {
    PointerAction::Move {
        to,
        duration_ms: 0,
        pressure: None,
    }
}

/// A move to each of `points`, a [`FRAME`] each.
fn through(points: &[LogicalPoint]) -> Vec<PointerAction> {
    let frame = u64::try_from(FRAME.as_millis()).expect("BUG: a frame lasts a few milliseconds");
    points
        .iter()
        .map(|&to| PointerAction::Move {
            to,
            duration_ms: frame,
            pressure: None,
        })
        .collect()
}
