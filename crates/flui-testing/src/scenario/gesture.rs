//! [`Gesture`]: the builder for multi-pointer, keyed and timed input, which
//! [`Tester::perform`](super::Tester::perform) sends (ADR-0400 §2).
//!
//! A gesture is data: an [`ActionSequence`] of the protocol, one source a device, aligned by
//! tick, which [`flui_protocol::input::plan`] lays on one timeline for every path that plays it.
//! It names points, not elements: a verb aimed at an element (`tap`, `long_press`, `drag`) is
//! the agent's to aim, and a gesture is what those verbs cannot say, such as two contacts at
//! once, a press held for a stated time, a stroke of a stated length, a wheel that names its
//! precision and phase ([`Wheel`]), or a trackpad's pinch,
//! rotation and pan ([`Trackpad`]). The counterpart in
//! Flutter 3.50.1's `flutter_test` is `TestGesture` (`startGesture`, `moveBy`, `up`, `cancel`),
//! with the test's `pump(duration)` between its steps where a gesture names a
//! [`hold`](Pointer::hold).
//!
//! [`Gesture::try_build`] refuses a pointer press the gesture does not release, and a release
//! of a press it did not make: a gesture is one whole stroke, and a contact it left down would
//! stay with the window's driver lease into the next step. Keys may stay down, as a modifier held
//! across steps does. What happens to held input depends on the depth:
//!
//! - With an agent ([`ObservedWindow`](super::ObservedWindow)), the window's driver lease keeps it:
//!   a chord that names a key it holds sends no second press, and a
//!   [`HeldPointer`](super::HeldPointer) holds a contact across steps, as the protocol's
//!   `input.inject` does, until a later sequence lifts it or the end of the test releases it, which
//!   cancels it.
//! - With no agent ([`UnobservedWindow`](super::UnobservedWindow)), nothing keeps it between steps:
//!   a sequence that ends holding a key, a button, a contact or a scroll or trackpad gesture under
//!   way ([`Wheel::in_phase`] can leave one open) is refused when it is performed,
//!   with nothing of it played, and each sequence starts with nothing held, so a pointer that goes
//!   down before a move of its own is refused too. Every [`Pointer`] moves to its point first.
//!
//! ```
//! use std::time::Duration;
//! use flui_protocol::geometry::LogicalPoint;
//! use flui_testing::scenario::gesture::{Gesture, GestureError, Pointer};
//!
//! let press = Gesture::new()
//!     .pointer(
//!         Pointer::touch(LogicalPoint::new(20.0, 15.0))
//!             .down()
//!             .hold(Duration::from_millis(300))
//!             .up(),
//!     )
//!     .try_build()?;
//! assert_eq!(press.sources.len(), 1);
//!
//! let left_down = Gesture::new()
//!     .pointer(Pointer::touch(LogicalPoint::new(20.0, 15.0)).down())
//!     .try_build();
//! assert!(matches!(left_down, Err(GestureError::LeftDown { .. })));
//! # Ok::<(), GestureError>(())
//! ```

use std::fmt;
use std::time::Duration;

use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputSource, KeyAction, MAX_TICKS, PlanError, PointerAction, PointerButton,
    PointerDevice, ScrollPhase, ScrollPrecision, ScrollUnit, TrackpadAction, WheelAction, plan,
};

/// Input from several devices, aligned by tick: tick `n` of every source plays together, and
/// starts when the longest action of tick `n - 1` has ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gesture {
    pointers: Vec<Pointer>,
    trackpad: Option<Trackpad>,
    wheel: Option<Wheel>,
    keys: Option<Keys>,
    text: Option<String>,
}

impl Gesture {
    /// A gesture with no device yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With `pointer`, a contact or cursor of its own beside the pointers added before.
    #[must_use]
    pub fn pointer(mut self, pointer: Pointer) -> Self {
        self.pointers.push(pointer);
        self
    }

    /// With `trackpad`, the fingers of a trackpad, in place of a trackpad added before.
    #[must_use]
    pub fn trackpad(mut self, trackpad: Trackpad) -> Self {
        self.trackpad = Some(trackpad);
        self
    }

    /// With `wheel`, a wheel's scrolls, in place of a wheel added before.
    #[must_use]
    pub fn wheel(mut self, wheel: Wheel) -> Self {
        self.wheel = Some(wheel);
        self
    }

    /// With `keys`, the keyboard's actions, in place of keys added before.
    #[must_use]
    pub fn keys(mut self, keys: Keys) -> Self {
        self.keys = Some(keys);
        self
    }

    /// With `text` committed at the first tick, as an input method commits it.
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// The sequence the gesture is.
    ///
    /// # Panics
    ///
    /// As [`Self::try_build`] fails.
    #[track_caller]
    #[must_use]
    pub fn build(self) -> ActionSequence {
        match self.try_build() {
            Ok(sequence) => sequence,
            Err(error) => panic!("the gesture cannot be built (see `Gesture::try_build`): {error}"),
        }
    }

    /// The sequence the gesture is, checked as every path plays it.
    ///
    /// # Errors
    ///
    /// [`GestureError::LeftDown`] for a press the gesture does not release,
    /// [`GestureError::NotPressed`] for a release of a press it did not make, and
    /// [`GestureError::Plan`] for a sequence the protocol's plan refuses (too long, too many
    /// steps, a point or a pressure out of range).
    pub fn try_build(self) -> Result<ActionSequence, GestureError> {
        for (index, pointer) in self.pointers.iter().enumerate() {
            pointer.check(index)?;
        }
        let mut sources: Vec<InputSource> = self
            .pointers
            .into_iter()
            .enumerate()
            .map(|(index, pointer)| InputSource::Pointer {
                id: format!("gesture-pointer-{index}"),
                device: pointer.device,
                actions: pointer.actions,
            })
            .collect();
        if let Some(trackpad) = self.trackpad {
            sources.push(InputSource::Trackpad {
                id: "gesture-trackpad".to_owned(),
                actions: trackpad.into_actions(),
            });
        }
        if let Some(wheel) = self.wheel {
            sources.push(InputSource::Wheel {
                id: "gesture-wheel".to_owned(),
                actions: wheel.actions,
            });
        }
        if let Some(keys) = self.keys {
            sources.push(InputSource::Keys {
                id: "gesture-keys".to_owned(),
                actions: keys.actions,
            });
        }
        if let Some(text) = self.text {
            sources.push(InputSource::Text { text });
        }
        let sequence = ActionSequence::new(sources);
        plan(&sequence).map_err(GestureError::Plan)?;
        Ok(sequence)
    }
}

/// A tap at `at`: one touch contact that goes down and lifts there, Flutter 3.50.1's
/// `WidgetTester.tapAt`. It is for a point no element names, such as a barrier's free area or the
/// part of a control clear of another it holds; a tap at an element is
/// [`Tester::tap`](super::Tester::tap), which the agent aims.
///
/// # Panics
///
/// When the plan refuses `at`, a coordinate that is not finite or lies past
/// [`MAX_COORDINATE`](flui_protocol::input::MAX_COORDINATE) logical pixels from the origin, as
/// [`Gesture::build`] panics.
#[track_caller]
#[must_use]
pub fn tap_at(at: LogicalPoint) -> ActionSequence {
    Gesture::new()
        .pointer(Pointer::touch(at).down().up())
        .build()
}

/// One pointer of a [`Gesture`]: a touch contact, a mouse, a pen or a virtual pointer, which
/// starts where [`new`](Self::new) puts it and takes one action a tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Pointer {
    device: PointerDevice,
    /// Where the last action left it.
    at: LogicalPoint,
    actions: Vec<PointerAction>,
}

impl Pointer {
    /// A `device` pointer that moves to `at` at the gesture's first tick.
    #[must_use]
    pub fn new(device: PointerDevice, at: LogicalPoint) -> Self {
        Self {
            device,
            at,
            actions: vec![PointerAction::Move {
                to: at,
                duration_ms: 0,
                pressure: None,
            }],
        }
    }

    /// A touch contact at `at`, as `flutter_test`'s `startGesture` starts one.
    #[must_use]
    pub fn touch(at: LogicalPoint) -> Self {
        Self::new(PointerDevice::Touch, at)
    }

    /// A mouse at `at`.
    #[must_use]
    pub fn mouse(at: LogicalPoint) -> Self {
        Self::new(PointerDevice::Mouse, at)
    }

    /// A pen at `at`.
    #[must_use]
    pub fn pen(at: LogicalPoint) -> Self {
        Self::new(PointerDevice::Pen, at)
    }

    /// Press the primary button, or put the contact down, where the pointer is.
    #[must_use]
    pub fn down(self) -> Self {
        self.press(PointerButton::Primary)
    }

    /// Press `button` where the pointer is.
    #[must_use]
    pub fn press(mut self, button: PointerButton) -> Self {
        self.actions.push(PointerAction::Down {
            button,
            pressure: None,
        });
        self
    }

    /// Release the primary button, or lift the contact.
    #[must_use]
    pub fn up(self) -> Self {
        self.release(PointerButton::Primary)
    }

    /// Release `button`.
    #[must_use]
    pub fn release(mut self, button: PointerButton) -> Self {
        self.actions.push(PointerAction::Up { button });
        self
    }

    /// Move to `to` over `over`, in steps of a frame.
    #[must_use]
    pub fn move_to(mut self, to: LogicalPoint, over: Duration) -> Self {
        self.at = to;
        self.actions.push(PointerAction::Move {
            to,
            duration_ms: millis(over),
            pressure: None,
        });
        self
    }

    /// Move to each of `points` in turn, a frame each: samples evenly spaced in time, which a
    /// release right after them reads a steady speed from.
    #[must_use]
    pub fn through(mut self, points: &[LogicalPoint]) -> Self {
        if let Some(&last) = points.last() {
            self.at = last;
        }
        self.actions.extend(frame_moves(points));
        self
    }

    /// Move by `dx`, `dy` logical pixels from where the pointer is, over `over`.
    #[must_use]
    pub fn move_by(self, dx: f64, dy: f64, over: Duration) -> Self {
        let to = LogicalPoint::new(self.at.x + dx, self.at.y + dy);
        self.move_to(to, over)
    }

    /// Hold still for `duration`: a press held this long, as a long press is.
    #[must_use]
    pub fn hold(mut self, duration: Duration) -> Self {
        self.actions.push(PointerAction::Pause {
            duration_ms: millis(duration),
        });
        self
    }

    /// The platform takes the contact away: every button the pointer holds is let go without a
    /// release.
    #[must_use]
    pub fn cancel(mut self) -> Self {
        self.actions.push(PointerAction::Cancel);
        self
    }

    /// The device and the actions of the path, for a pointer that plays them under its own name.
    pub(super) fn into_parts(self) -> (PointerDevice, Vec<PointerAction>) {
        (self.device, self.actions)
    }

    /// Every press released and no release unpressed, `index` naming the pointer.
    fn check(&self, index: usize) -> Result<(), GestureError> {
        let mut pressed: Vec<PointerButton> = Vec::new();
        for action in &self.actions {
            match action {
                PointerAction::Down { button, .. } => pressed.push(*button),
                PointerAction::Up { button } => {
                    let Some(at) = pressed.iter().position(|held| held == button) else {
                        return Err(GestureError::NotPressed {
                            pointer: index,
                            button: *button,
                        });
                    };
                    pressed.swap_remove(at);
                }
                PointerAction::Cancel => pressed.clear(),
                _ => {}
            }
        }
        match pressed.first() {
            Some(button) => Err(GestureError::LeftDown {
                pointer: index,
                button: *button,
            }),
            None => Ok(()),
        }
    }
}

/// The fingers of a trackpad in a [`Gesture`]: one gesture at a point, one step a tick, ended
/// where its steps end. A pinch and a rotation reach the window as a pan-zoom of the cumulative
/// transform, and a pan as a precise scroll with its phases, the two streams a platform reports
/// a trackpad as. The counterpart in Flutter 3.50.1's `flutter_test` is `TestGesture`'s
/// `panZoomStart`, `panZoomUpdate` and `panZoomEnd`.
///
/// A tester with its agent plays a tick a frame, so the steps arrive a frame apart; with no
/// agent they arrive at one instant unless a [`hold`](Self::hold) parts them.
///
/// The window keeps one scroll and one pan-zoom for the tester's device, so a gesture that
/// also plays a [`Wheel`] while the trackpad's is under way is refused when it is played.
///
/// ```
/// use flui_protocol::geometry::LogicalPoint;
/// use flui_testing::scenario::gesture::{Gesture, Trackpad};
///
/// let zoom = Gesture::new()
///     .trackpad(Trackpad::at(LogicalPoint::new(100.0, 80.0)).pinch_in(2.0, 4))
///     .build();
/// assert_eq!(zoom.sources.len(), 1);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Trackpad {
    actions: Vec<TrackpadAction>,
}

impl Trackpad {
    /// The fingers come to rest with the cursor at `at`: every step of the gesture is reported
    /// there.
    #[must_use]
    pub fn at(at: LogicalPoint) -> Self {
        Self {
            actions: vec![TrackpadAction::Begin { at }],
        }
    }

    /// Pinch by the factor `scale` since the step before: above 1 the fingers part and what is
    /// under them grows.
    #[must_use]
    pub fn pinch(mut self, scale: f64) -> Self {
        self.actions.push(TrackpadAction::Pinch { scale });
        self
    }

    /// Pinch by `scale` in all, in `steps` steps of one factor each (one step for zero). Steps
    /// past the ticks a sequence plays ([`MAX_TICKS`]) are not built: with its begin and its
    /// end the gesture is already longer than that, and [`Gesture::try_build`] refuses it.
    #[must_use]
    pub fn pinch_in(self, scale: f64, steps: u32) -> Self {
        let steps = steps.max(1);
        let each = scale.powf(1.0 / f64::from(steps));
        (0..steps)
            .take(MAX_TICKS)
            .fold(self, |pad, _| pad.pinch(each))
    }

    /// Turn the fingers by `degrees` since the step before, clockwise.
    #[must_use]
    pub fn rotate(mut self, degrees: f64) -> Self {
        self.actions.push(TrackpadAction::Rotate { degrees });
        self
    }

    /// Scroll what is under the fingers by `dx` rightwards and `dy` downwards, in logical pixels,
    /// as a wheel's delta scrolls it: a scrollable's offset grows by a positive delta.
    #[must_use]
    pub fn pan(mut self, dx: f64, dy: f64) -> Self {
        self.actions.push(TrackpadAction::Pan { dx, dy });
        self
    }

    /// Scroll by `dx`, `dy` in all, in `steps` equal steps (one step for zero), bounded as
    /// [`pinch_in`](Self::pinch_in)'s are.
    #[must_use]
    pub fn pan_in(self, dx: f64, dy: f64, steps: u32) -> Self {
        let steps = steps.max(1);
        let (each_x, each_y) = (dx / f64::from(steps), dy / f64::from(steps));
        (0..steps)
            .take(MAX_TICKS)
            .fold(self, |pad, _| pad.pan(each_x, each_y))
    }

    /// Rest the fingers for `duration` before the next step.
    #[must_use]
    pub fn hold(mut self, duration: Duration) -> Self {
        self.actions.push(TrackpadAction::Pause {
            duration_ms: millis(duration),
        });
        self
    }

    /// The gesture's actions with the lift that ends it.
    fn into_actions(mut self) -> Vec<TrackpadAction> {
        self.actions.push(TrackpadAction::End);
        self.actions
    }
}

/// A wheel in a [`Gesture`]: scrolls with the cursor at one point, one a tick. A scroll says
/// what its device would: pixels or lines, whether it turns in notches or scrolls continuously
/// ([`notched`](Self::notched), [`precise`](Self::precise)), and where it sits in a scroll
/// gesture ([`in_phase`](Self::in_phase)), which is how a platform reports two fingers on a
/// trackpad or a wheel with momentum. A scrollable reads each: it eases between notches and
/// applies a precise scroll as it comes. The counterparts are Playwright's `mouse.wheel` and
/// Flutter 3.50.1's `TestPointer.scroll`, which carry a delta alone.
///
/// A phase is passed on as written. One that opens a scroll gesture (`began`, `changed` and
/// the momentum phases before `momentum_ended`) leaves it the driver lease's until a phase
/// closes it, so one tester step may open a gesture and a later one close it, and the end of
/// the test takes back one left open, with a `cancelled` scroll the window is told once the root
/// is unmounted, so no widget of the test hears it. A tester with no agent has no
/// lease, so a gesture there closes in the sequence that opens it, or the sequence is refused
/// as one that leaves a contact down is. The window keeps one scroll for the tester's device:
/// while a wheel's gesture is open, another source's scroll and a [`Trackpad`] gesture are
/// refused, and a pointer's cancel takes the open gesture back with it.
///
/// ```
/// use flui_protocol::geometry::LogicalPoint;
/// use flui_protocol::input::ScrollPhase;
/// use flui_testing::scenario::gesture::{Gesture, Wheel};
///
/// let two_fingers = Gesture::new()
///     .wheel(
///         Wheel::at(LogicalPoint::new(100.0, 80.0))
///             .precise()
///             .in_phase(ScrollPhase::Began, 0.0, 0.0)
///             .in_phase(ScrollPhase::Changed, 0.0, 24.0)
///             .in_phase(ScrollPhase::Ended, 0.0, 0.0),
///     )
///     .build();
/// assert_eq!(two_fingers.sources.len(), 1);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Wheel {
    at: LogicalPoint,
    precision: ScrollPrecision,
    actions: Vec<WheelAction>,
}

impl Wheel {
    /// A wheel with the cursor at `at`, of a device that does not say how precisely it scrolls.
    #[must_use]
    pub fn at(at: LogicalPoint) -> Self {
        Self {
            at,
            precision: ScrollPrecision::Unknown,
            actions: Vec::new(),
        }
    }

    /// The scrolls that follow come from a wheel that turns in notches.
    #[must_use]
    pub fn notched(mut self) -> Self {
        self.precision = ScrollPrecision::Notched;
        self
    }

    /// The scrolls that follow come from a device that scrolls continuously, such as a
    /// trackpad or a free-spinning wheel.
    #[must_use]
    pub fn precise(mut self) -> Self {
        self.precision = ScrollPrecision::Precise;
        self
    }

    /// Scroll by `dx` rightwards and `dy` downwards, in logical pixels: a scrollable's offset
    /// grows by a positive delta.
    #[must_use]
    pub fn scroll(self, dx: f64, dy: f64) -> Self {
        self.push(dx, dy, ScrollUnit::Pixel, None)
    }

    /// Scroll by `dx` and `dy` lines, which the scrollable under the cursor sizes.
    #[must_use]
    pub fn lines(self, dx: f64, dy: f64) -> Self {
        self.push(dx, dy, ScrollUnit::Line, None)
    }

    /// Scroll by `dx`, `dy` logical pixels as the step `phase` of a scroll gesture.
    #[must_use]
    pub fn in_phase(self, phase: ScrollPhase, dx: f64, dy: f64) -> Self {
        self.push(dx, dy, ScrollUnit::Pixel, Some(phase))
    }

    /// Leave the wheel still for `duration` before the next scroll.
    #[must_use]
    pub fn hold(mut self, duration: Duration) -> Self {
        self.actions.push(WheelAction::Pause {
            duration_ms: millis(duration),
        });
        self
    }

    fn push(mut self, dx: f64, dy: f64, unit: ScrollUnit, phase: Option<ScrollPhase>) -> Self {
        self.actions.push(WheelAction::Scroll {
            at: self.at,
            delta_x: dx,
            delta_y: dy,
            unit,
            precision: self.precision,
            phase,
        });
        self
    }
}

/// The keyboard of a [`Gesture`], one action a tick, each key by its W3C name (`"Shift"`,
/// `"Enter"`) or its text (`"a"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    actions: Vec<KeyAction>,
}

impl Keys {
    /// A keyboard with no action yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Press `key`; it stays down past the gesture until a later step releases it.
    #[must_use]
    pub fn down(mut self, key: impl Into<String>) -> Self {
        self.actions.push(KeyAction::Down { key: key.into() });
        self
    }

    /// Release `key`.
    #[must_use]
    pub fn up(mut self, key: impl Into<String>) -> Self {
        self.actions.push(KeyAction::Up { key: key.into() });
        self
    }

    /// Hold still for `duration`.
    #[must_use]
    pub fn hold(mut self, duration: Duration) -> Self {
        self.actions.push(KeyAction::Pause {
            duration_ms: millis(duration),
        });
        self
    }
}

/// Why a [`Gesture`] cannot be built.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum GestureError {
    /// The pointer pressed `button` and the gesture ends with it down.
    #[non_exhaustive]
    LeftDown {
        /// The pointer's place among the gesture's pointers, from 0.
        pointer: usize,
        /// The button.
        button: PointerButton,
    },
    /// The pointer releases `button`, which it did not press.
    #[non_exhaustive]
    NotPressed {
        /// The pointer's place among the gesture's pointers, from 0.
        pointer: usize,
        /// The button.
        button: PointerButton,
    },
    /// The protocol's plan refuses the sequence.
    Plan(PlanError),
}

impl fmt::Display for GestureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LeftDown { pointer, button } => write!(
                f,
                "pointer {pointer} presses {button:?} and the gesture ends with it down"
            ),
            Self::NotPressed { pointer, button } => {
                write!(
                    f,
                    "pointer {pointer} releases {button:?}, which it did not press"
                )
            }
            Self::Plan(error) => write!(f, "the protocol's plan refuses it: {error}"),
        }
    }
}

impl std::error::Error for GestureError {}

/// A move to each of `points`, a [`FRAME`](super::FRAME) each: the one frame-spaced path, of
/// [`Pointer::through`] and of a held pointer's sweep.
pub(super) fn frame_moves(points: &[LogicalPoint]) -> impl Iterator<Item = PointerAction> + '_ {
    let frame = millis(super::FRAME);
    points.iter().map(move |&to| PointerAction::Move {
        to,
        duration_ms: frame,
        pressure: None,
    })
}

/// `duration` in whole milliseconds, the protocol's unit, saturating.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
