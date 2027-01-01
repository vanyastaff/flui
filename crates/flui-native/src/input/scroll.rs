//! The one wheel step: what a wheel event's amounts become in FLUI's
//! [`ScrollDelta`], the same way for every backend.
//!
//! FLUI's delta grows the consumer's scroll offset: positive scrolls down and
//! right. A platform reports its amounts in its own unit, which it picks
//! (Win32's and Wayland's steps of 1/120 detent, [`DetentSteps`]; X11's
//! valuator increments and wheel buttons; the DOM's `deltaMode`; Android's
//! axis factors; AppKit's precise deltas), and in its own direction
//! ([`WheelDirection`]); [`wheel_step`] turns each axis to FLUI's direction
//! and answers for an amount that is not finite: a step inside a gesture moves
//! nothing and keeps its phase, any other is no step.

use flui_platform::input::pointer::{ScrollDelta, ScrollPhase, ScrollUnit};

use crate::input::assembly::WHEEL_DETENT;

/// Which way a platform's wheel amount points on one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WheelDirection {
    /// A positive amount grows the scroll offset, scrolling down or right, as
    /// FLUI's delta does: the DOM's `WheelEvent` deltas and the Win32
    /// horizontal wheel, tilted right.
    Offset,
    /// A positive amount moves the content down or right, so the offset
    /// shrinks: AppKit's deltas, Android's scroll axes and the
    /// Win32 vertical wheel, turned away from the user.
    Content,
}

/// One axis of a wheel event: the amount a platform reports, already in the
/// step's unit, and which way it points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WheelAmount {
    amount: f64,
    direction: WheelDirection,
}

impl WheelAmount {
    /// An amount that grows the scroll offset when positive.
    pub(crate) const fn offset(amount: f64) -> Self {
        Self {
            amount,
            direction: WheelDirection::Offset,
        }
    }

    /// An amount that moves the content when positive.
    pub(crate) const fn content(amount: f64) -> Self {
        Self {
            amount,
            direction: WheelDirection::Content,
        }
    }

    /// The amount in FLUI's direction, with an axis that reports nothing
    /// `+0.0` whichever way the platform points and whichever zero it
    /// reports: a turned amount is subtracted from zero rather than negated,
    /// and a kept one has zero added (`-0.0 + 0.0` is `+0.0`).
    fn in_flui_direction(self) -> f64 {
        match self.direction {
            WheelDirection::Offset => self.amount + 0.0,
            WheelDirection::Content => 0.0 - self.amount,
        }
    }
}

/// A wheel distance counted in [`WHEEL_DETENT`] steps to a detent, as Win32's
/// wheel messages and Wayland's `value120` count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DetentSteps(i32);

impl DetentSteps {
    /// A distance of `steps`, [`WHEEL_DETENT`] of them to a detent.
    pub(crate) const fn new(steps: i32) -> Self {
        Self(steps)
    }

    /// The distance in detents, a fraction of one for a finer device.
    pub(crate) fn detents(self) -> f64 {
        f64::from(self.0) / f64::from(WHEEL_DETENT)
    }

    /// Whether the distance is a whole number of detents.
    pub(crate) fn is_whole(self) -> bool {
        self.0 % i32::from(WHEEL_DETENT) == 0
    }
}

/// The step a wheel event makes in `phase`: `x` and `y` in `unit`, each turned
/// to FLUI's direction.
///
/// An amount that is not finite moves nothing. Inside a gesture the step is
/// then zero, since recognizers still need its phase; a wheel's own step says
/// nothing else, and is `None`.
pub(crate) fn wheel_step(
    phase: Option<ScrollPhase>,
    unit: ScrollUnit,
    x: WheelAmount,
    y: WheelAmount,
) -> Option<ScrollDelta> {
    ScrollDelta::try_new(unit, x.in_flui_direction(), y.in_flui_direction())
        .ok()
        .or_else(|| phase.map(|_| ScrollDelta::zero(unit)))
}

/// The table of the one wheel rule, which every backend's wheel step is held
/// to: one turn of a wheel, as each backend reports it and read by that
/// backend's own step, steps the row's amounts in FLUI's direction, and an
/// axis that turned not at all steps `+0.0`.
#[cfg(test)]
mod mapping {
    use flui_platform::PlatformInput;
    use flui_platform::input::pointer::{
        PointerEvent, ScrollDelta, ScrollPhase, ScrollPrecision, ScrollUnit,
    };
    use flui_platform::{EventTime, input::keyboard::Modifiers};

    use crate::input::android::scroll::AxisPolicy;
    use crate::input::assembly::{
        ContactRegistry, NativeClock, WHEEL_DETENT, WheelAxis, WheelReading,
    };
    use crate::input::linux::wayland::wire as wayland;
    use crate::input::linux::x11::decode as x11;

    /// One turn: how far it scrolls in FLUI's direction (positive scrolls down
    /// and right), and the step every backend makes of it.
    struct Turn {
        case: &'static str,
        amounts: (f64, f64),
        step: (f64, f64),
    }

    const TURNS: [Turn; 7] = [
        Turn {
            case: "a notch down",
            amounts: (0.0, 1.0),
            step: (0.0, 1.0),
        },
        Turn {
            case: "a notch up",
            amounts: (0.0, -1.0),
            step: (0.0, -1.0),
        },
        Turn {
            case: "half a notch up",
            amounts: (0.0, -0.5),
            step: (0.0, -0.5),
        },
        Turn {
            case: "two notches right",
            amounts: (2.0, 0.0),
            step: (2.0, 0.0),
        },
        Turn {
            case: "a notch left",
            amounts: (-1.0, 0.0),
            step: (-1.0, 0.0),
        },
        Turn {
            case: "down and right at once",
            amounts: (1.5, 3.0),
            step: (1.5, 3.0),
        },
        Turn {
            case: "a still axis reported as negative zero",
            amounts: (-0.0, 1.0),
            step: (0.0, 1.0),
        },
    ];

    /// Win32's wheel message for the turn: one axis, in `WHEEL_DELTA` units,
    /// the vertical one turned away from the user when positive; `None` for
    /// a turn of both axes, which no single message reports.
    fn win32((x, y): (f64, f64)) -> Option<ScrollDelta> {
        let detent = f64::from(WHEEL_DETENT);
        let (axis, distance) = match (x == 0.0, y == 0.0) {
            (true, false) => (WheelAxis::Vertical, -y * detent),
            (false, true) => (WheelAxis::Horizontal, x * detent),
            _ => return None,
        };
        let reading = WheelReading {
            axis,
            distance: distance as i16,
            position: (10.0, 10.0),
            scale: flui_foundation::geometry::DevicePixelRatio::ONE,
            time: EventTime::from_nanos(1),
            modifiers: Modifiers::NONE,
        };
        let input = ContactRegistry::new(NativeClock::epoch_only()).wheel(&reading);
        let Some(PlatformInput::Pointer(PointerEvent::Scroll(scroll))) = input else {
            panic!("a Win32 wheel message scrolls: {input:?}")
        };
        Some(scroll.delta)
    }

    /// The DOM's `WheelEvent` for the turn, in lines: its deltas point FLUI's
    /// way, and a still axis may be `-0`.
    fn dom((x, y): (f64, f64)) -> Option<ScrollDelta> {
        crate::input::web::wheel::step(1, x, y)
    }

    /// An amount as a platform whose amounts move the content reports it: the
    /// other way round, and an axis that turned not at all as `+0.0`.
    fn moving_the_content(amount: f64) -> f64 {
        0.0 - amount
    }

    /// Android's scroll axes for the turn, before any factor is known:
    /// `AXIS_HSCROLL` is positive right (offset) while `AXIS_VSCROLL` is
    /// positive up (content).
    fn android((x, y): (f64, f64)) -> Option<ScrollDelta> {
        AxisPolicy::AuthoredLines.delta(x as f32, moving_the_content(y) as f32)
    }

    /// AppKit's `scrollingDeltaX`/`Y` for the turn, from a notched wheel.
    fn appkit((x, y): (f64, f64)) -> Option<ScrollDelta> {
        let (x, y) = (moving_the_content(x), moving_the_content(y));
        Some(crate::input::apple::wheel::step(None, false, x, y)?.0)
    }

    /// The moves of an X11 device's two scroll valuators for the turn, read
    /// by the host's own valuator path, then stepped; `None` where the host
    /// steps nothing.
    fn x11((x, y): (f64, f64)) -> Option<ScrollDelta> {
        /// A valuator increment that is not one, so the turn is divided.
        const INCREMENT: f64 = 15.0;
        let valuator = |horizontal: bool, amount: f64| x11::ValuatorMove {
            horizontal,
            change: amount * INCREMENT,
            increment: INCREMENT,
        };
        let detents = x11::valuator_detents([valuator(true, x), valuator(false, y)])?;
        x11::detent_step(detents)
    }

    /// A Wayland wheel frame's `value120` for the turn: 120 to a notch,
    /// pointing FLUI's way.
    fn wayland((x, y): (f64, f64)) -> Option<ScrollDelta> {
        let steps = |amount: f64| (amount * f64::from(WHEEL_DETENT)) as i32;
        Some(wayland::value120_step([steps(x), steps(y)])?.0)
    }

    /// Every backend whose wheel step runs on this host takes each turn alike.
    #[test]
    fn every_backend_steps_a_turn_alike() {
        for Turn {
            case,
            amounts,
            step,
        } in TURNS
        {
            let steps = [
                ("Win32", win32(amounts)),
                ("DOM", dom(amounts)),
                ("Android", android(amounts)),
                ("AppKit", appkit(amounts)),
                ("X11", x11(amounts)),
                ("Wayland", wayland(amounts)),
            ];
            for (backend, delta) in steps {
                let Some(delta) = delta else {
                    assert_eq!(backend, "Win32", "{backend}: {case} refused");
                    continue;
                };
                // Bit for bit: an axis that turned not at all is `+0.0`.
                assert_eq!(
                    (delta.x().to_bits(), delta.y().to_bits()),
                    (step.0.to_bits(), step.1.to_bits()),
                    "{backend}: {case} stepped {delta:?}"
                );
            }
        }
    }

    /// An amount that is not finite is no turn of a wheel on any backend, and a
    /// step of zero inside a gesture, whose phase still arrives. Wayland's
    /// `value120` is a whole number and cannot be anything but finite.
    #[test]
    fn an_amount_that_is_not_finite_moves_nothing_and_keeps_a_phase() {
        for amount in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(dom((amount, 0.0)), None, "DOM: {amount}");
            assert_eq!(android((0.0, amount)), None, "Android: {amount}");
            assert_eq!(x11((0.0, amount)), None, "X11: {amount}");
            assert_eq!(appkit((amount, 0.0)), None, "AppKit: {amount}");
            // UIKit's recognizer reports a sum, and the change of one that is not
            // finite is none.
            let mut pan = crate::input::apple::indirect::IndirectGestures::default();
            let (dx, dy) =
                pan.translate(crate::input::assembly::GesturePhase::Changed, (0.0, amount));
            let notches = crate::input::apple::wheel::notched_points(dx, dy);
            assert_eq!(notches, None, "UIKit: {amount}");
            let ended = Some(ScrollPhase::Ended);
            assert_eq!(
                crate::input::apple::wheel::step(ended, true, amount, 1.0),
                Some((
                    ScrollDelta::zero(ScrollUnit::Pixels),
                    ScrollPrecision::Precise
                )),
                "AppKit's fingers: {amount}"
            );
        }
    }
}
