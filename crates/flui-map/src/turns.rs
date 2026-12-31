//! The turns of work on the thread that draws, where there is no other: a browser.

use std::cell::Cell;
use std::time::Duration;

use flui_sdk::scheduler::Instant;

/// How long the work goes on for at a time.
const TURN: Duration = Duration::from_millis(4);
/// How long the thread has for the rest before the next turn.
const REST: Duration = Duration::from_millis(1);

/// One turn after another for all tiles of a map. With turns of their own, six tiles whose rests are over
/// at once would take six turns with no rest between.
#[derive(Debug, Default)]
pub(crate) struct Turns {
    now: Cell<Option<Turn>>,
}

#[derive(Debug, Clone, Copy)]
enum Turn {
    Since(Instant),
    OverSince(Instant),
}

impl Turns {
    /// How long to wait at `now` before the work goes on, or `None` where it may at once.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        let turn = match self.now.get() {
            Some(Turn::Since(began)) if now.saturating_duration_since(began) < TURN => return None,
            Some(Turn::Since(_)) => Turn::OverSince(now),
            Some(Turn::OverSince(over)) => {
                let rested = now.saturating_duration_since(over);
                if rested < REST {
                    return Some(REST.saturating_sub(rested));
                }
                Turn::Since(now)
            }
            None => Turn::Since(now),
        };
        self.now.set(Some(turn));
        matches!(turn, Turn::OverSince(_)).then_some(REST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red-check: a turn that is over is another's at once.
    /// ```diff
    /// src/turns.rs
    /// -                if rested < REST {
    /// +                if false {
    /// ```
    #[test]
    fn two_tiles_share_a_turn_and_rest_at_once() {
        let turns = Turns::default();
        let start = Instant::now();
        let at = |micros| turns.wait(start + Duration::from_micros(micros));
        assert_eq!(at(0), None, "the first tile begins");
        assert_eq!(at(3000), None, "the second has the rest of the turn");
        assert_eq!(at(4200), Some(REST));
        let left = Duration::from_micros(700);
        assert_eq!(at(4500), Some(left), "the other does not begin one");
        assert_eq!(at(5200), None);
        assert_eq!(at(9100), None, "within a turn from there");
        assert_eq!(at(9300), Some(REST));
    }
}
