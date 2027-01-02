//! The way of an axis drag, which never goes back before the finger does.

/// The movement of a drag along its one axis, without the corrections of a
/// guess.
///
/// Between readings a frame guesses where the finger is (ADR-0648), and past a
/// finger that stops the next frame takes some of it back. What a drag moves
/// along an axis must not hear that as a turn: a list pulled off the end it
/// has just reached, a header that reads the direction of the scroll. So a
/// step against the finger waits here, and the movement that follows the
/// finger takes it in. What still waits when the drag ends is how far a guess
/// passed the finger, and never a way the finger was measured to go.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ForwardWay {
    /// The way the finger goes, `1.0` or `-1.0`; zero until it moves.
    forward: f64,
    /// Where it was measured last.
    measured: f64,
    /// How far it was measured that way.
    furthest: f64,
    /// Where the finger turned, until the frames, which are some milliseconds
    /// behind it, have turned too: up to there the old way was measured.
    turned_at: Option<f64>,
    /// Whether the last step ended at a guess and not where the finger was
    /// measured.
    guessed: bool,
    /// Movement against the finger that waits.
    waiting: f64,
}

impl ForwardWay {
    /// A finger has turned once it was measured this far back: less is the
    /// noise of a digitizer under a finger that rests.
    const TURN: f64 = 1.0;

    /// A way that begins at `position` on the axis, which the finger reached
    /// by moving `travel`.
    pub(crate) fn from(position: f64, travel: f64) -> Self {
        Self {
            forward: if travel == 0.0 { 0.0 } else { travel.signum() },
            measured: position,
            furthest: position,
            guessed: false,
            turned_at: None,
            waiting: 0.0,
        }
    }

    /// The finger was measured at `position` on the axis.
    pub(crate) fn measure(&mut self, position: f64) {
        self.measured = position;
        let way = position - self.furthest;
        if self.forward == 0.0 && way != 0.0 {
            self.forward = way.signum();
        }
        if way * self.forward >= 0.0 {
            self.furthest = position;
        } else if way.abs() >= Self::TURN {
            self.turned_at = Some(self.furthest);
            self.forward = -self.forward;
            self.furthest = position;
        }
    }

    /// How much of `step`, which ends at `position`, and of what waited the
    /// drag moves now. A drag that follows measurements alone moves as they do.
    pub(crate) fn step(&mut self, step: f64, position: f64) -> f64 {
        if step * self.forward > 0.0 {
            self.turned_at = None;
        }
        let guessed = position != self.measured;
        let corrects = std::mem::replace(&mut self.guessed, guessed);
        if !corrects && !guessed && self.waiting == 0.0 {
            return step;
        }
        let way = self.waiting + step;
        let moves = if way * self.forward >= 0.0 {
            way
        } else {
            let from = position - way;
            self.turned_at.map_or(0.0, |turn| {
                let measured = (turn - from) * way.signum();
                way.abs().min(measured.max(0.0)) * way.signum()
            })
        };
        self.waiting = way - moves;
        moves
    }
}

#[cfg(test)]
mod tests {
    use super::ForwardWay;

    #[test]
    fn a_step_back_waits_until_the_finger_moves_on_or_turns() {
        let mut way = ForwardWay::from(0.0, 0.0);
        way.measure(10.0);
        assert_eq!(way.step(14.0, 14.0), 14.0, "a guess past the finger");
        assert_eq!(way.step(-4.0, 10.0), 0.0, "taken back");
        way.measure(13.0);
        assert_eq!(way.step(3.0, 13.0), 0.0, "the finger is not there yet");
        way.measure(16.0);
        assert_eq!(way.step(3.0, 16.0), 2.0, "past it again");

        way.measure(15.5);
        assert_eq!(way.step(-0.75, 15.25), 0.0, "a finger that rests is noisy");
        way.measure(14.0);
        assert_eq!(way.step(-1.25, 14.0), -2.0, "a turn, with what waited");
    }

    #[test]
    fn a_frame_behind_a_turn_goes_on_to_where_the_finger_turned() {
        let mut way = ForwardWay::from(0.0, 0.0);
        way.measure(100.0);
        assert_eq!(way.step(95.0, 95.0), 95.0);
        way.measure(98.0);
        assert_eq!(way.step(4.0, 99.0), 4.0, "the finger was measured there");
        assert_eq!(way.step(3.0, 102.0), 1.0, "and no further than 100");
        assert_eq!(way.step(-4.0, 98.0), -2.0, "back with the finger");
        assert_eq!(way.step(1.0, 99.0), 0.0, "the turn is behind the frames");
    }

    #[test]
    fn a_way_knows_from_its_start_where_the_finger_goes() {
        let mut way = ForwardWay::from(-20.0, -20.0);
        assert_eq!(way.step(-8.0, -28.0), -8.0);
        assert_eq!(way.step(8.0, -20.0), 0.0);
    }
}
