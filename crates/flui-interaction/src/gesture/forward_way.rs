//! The way of an axis drag, which never goes back before the finger does.

/// The movement of a drag along its one axis, without the corrections of a
/// guess.
///
/// Between readings a frame guesses where the finger is (ADR-0648), and past a
/// finger that stops the next frame takes some of it back. What a drag moves
/// along an axis must not hear that as a turn: a list pulled off the end it
/// has just reached, a header that reads the direction of the scroll. So a
/// step against the finger waits here, and the movement that follows the
/// finger takes it in. No part of the way is lost.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ForwardWay {
    /// The way the finger goes, `1.0` or `-1.0`; zero until it moves.
    forward: f64,
    /// How far it was measured that way.
    furthest: f64,
    /// Whether the last step ended at a guess and not where the finger was
    /// measured.
    guessed: bool,
    /// Movement against it that waits.
    waiting: f64,
}

impl ForwardWay {
    /// A finger has turned once it was measured this far back: less is the
    /// noise of a digitizer under a finger that rests.
    const TURN: f64 = 1.0;

    /// A way that begins at `position` on the axis.
    pub(crate) fn from(position: f64) -> Self {
        Self {
            forward: 0.0,
            furthest: position,
            guessed: false,
            waiting: 0.0,
        }
    }

    /// The finger was measured at `position` on the axis.
    pub(crate) fn measure(&mut self, position: f64) {
        let way = position - self.furthest;
        if self.forward == 0.0 && way != 0.0 {
            self.forward = way.signum();
        }
        if way * self.forward >= 0.0 {
            self.furthest = position;
        } else if way.abs() >= Self::TURN {
            self.forward = -self.forward;
            self.furthest = position;
        }
    }

    /// How much of `step`, and of what waited, the drag moves now. `guessed`
    /// says that the step ends elsewhere than the finger was measured; a drag
    /// that follows measurements alone moves as they do.
    pub(crate) fn step(&mut self, step: f64, guessed: bool) -> f64 {
        let corrects = std::mem::replace(&mut self.guessed, guessed);
        if !corrects && !guessed && self.waiting == 0.0 {
            return step;
        }
        let way = self.waiting + step;
        if way * self.forward < 0.0 {
            self.waiting = way;
            return 0.0;
        }
        self.waiting = 0.0;
        way
    }
}

#[cfg(test)]
mod tests {
    use super::ForwardWay;

    #[test]
    fn a_step_back_waits_until_the_finger_moves_on_or_turns() {
        let mut way = ForwardWay::from(0.0);
        way.measure(10.0);
        assert_eq!(way.step(14.0, true), 14.0, "a guess past the finger");
        assert_eq!(way.step(-4.0, false), 0.0, "taken back");
        way.measure(13.0);
        assert_eq!(way.step(3.0, false), 0.0, "the finger is not there yet");
        way.measure(16.0);
        assert_eq!(way.step(3.0, false), 2.0, "past it again");

        way.measure(15.5);
        assert_eq!(
            way.step(-0.5, true),
            0.0,
            "the noise of a finger that rests"
        );
        way.measure(14.0);
        assert_eq!(way.step(-1.5, true), -2.0, "a turn, with what waited");
    }
}
