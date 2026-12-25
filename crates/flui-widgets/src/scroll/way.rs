//! How the offset a list shows follows an animation to an offset.
//!
//! The values of an animation are fixed as it starts; layout moves the list under it: it brings the shown
//! offset to an end of content that shrank, or corrects it as rows above measure otherwise than they were
//! estimated. The offset then is beside its animation by a gap, which closes with what is left of the
//! animation: the offset is where it goes as the animation ends. What an ancestor took of a step it keeps,
//! and the offset comes to rest that much short of its target.

/// How far apart rescaling an offset for viewports of other lengths leaves two that are the same.
const ROUNDING: f64 = 1e-6;

/// Whether `extents` hold `offset`.
pub(super) fn holds((min, max): (f64, f64), offset: f64) -> bool {
    (min - ROUNDING..=max + ROUNDING).contains(&offset)
}

/// Whether two offsets are the same.
pub(super) fn is_in_step(offset: f64, other: f64) -> bool {
    (offset - other).abs() <= ROUNDING
}

/// The way of a shown offset to where an animation takes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Way {
    /// The offset asked for, moved with the content since; none for the start, which stays where it is.
    target: Option<f64>,
    /// What others took of the way.
    taken: f64,
    /// The ends of the content as last seen.
    extents: (f64, f64),
    /// What layout had corrected the offset by as last seen.
    corrected: f64,
    /// The offset as the animation, or the layout after it, last left it.
    shown: f64,
}

impl Way {
    /// From `shown` to `target`, in content that ends at `extents`, where layout has corrected the offset by
    /// `corrected` before.
    pub(super) fn new(target: f64, shown: f64, extents: (f64, f64), corrected: f64) -> Self {
        Self {
            target: (target > extents.0 + ROUNDING).then_some(target),
            taken: 0.0,
            extents,
            corrected,
            shown,
        }
    }

    /// Where the offset comes to rest: short of its target by what others took, or on the end the content has
    /// before that.
    pub(super) fn end(&self) -> f64 {
        let (min, max) = self.extents;
        let end = self.target.unwrap_or(min) - self.taken;
        if holds(self.extents, end) {
            end
        } else {
            end.clamp(min, max)
        }
    }

    /// The offset as the animation, which ends with the value `last`, goes from the value `from` to `value`.
    ///
    /// Beside its animation the offset keeps within the content: only one that is on it overshoots.
    pub(super) fn step(&self, from: f64, value: f64, last: f64) -> f64 {
        let end = self.end();
        if is_in_step(value, last) {
            return end;
        }
        // Not taken from the end: where that is the last value, the offset is the value to the bit, and an
        // animation that takes over goes on at its velocity.
        let beside = end - last;
        let gap = self.shown - (from + beside);
        if is_in_step(gap, 0.0) {
            return value + beside;
        }
        let left = ((value - last) / (from - last)).clamp(0.0, 1.0);
        if left == 0.0 {
            return value + beside;
        }
        let (min, max) = self.extents;
        (value + beside + gap * left).clamp(min, max)
    }

    /// The way in a viewport of another length, where `rescale` answers what an offset is.
    pub(super) fn rescaled(self, rescale: impl Fn(f64) -> f64) -> Self {
        Self {
            target: self.target.map(&rescale),
            taken: rescale(self.taken),
            extents: self.extents,
            corrected: self.corrected,
            shown: rescale(self.shown),
        }
    }

    /// The way from the offset `shown` by a step others took `taken` of.
    pub(super) fn stepped(self, shown: f64, taken: f64) -> Self {
        Self {
            shown,
            taken: self.taken + taken,
            ..self
        }
    }

    /// The way from the offset `shown`, in content that ends at `extents`, as layout left them: `corrected`
    /// moved the content and the target with it, while an offset brought to an end keeps its target.
    pub(super) fn laid_out(self, shown: f64, extents: (f64, f64), corrected: f64) -> Self {
        let moved = corrected - self.corrected;
        Self {
            target: self.target.map(|target| target + moved),
            taken: self.taken,
            extents,
            corrected,
            shown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Way;

    const LIST: (f64, f64) = (0.0, 2000.0);

    /// The offsets of a way as its animation goes through `values`, the last of which is its end.
    fn steps(mut way: Way, values: &[f64]) -> Vec<f64> {
        let last = values[values.len() - 1];
        let mut offsets = Vec::new();
        for step in values.windows(2) {
            let offset = way.step(step[0], step[1], last);
            way = way.stepped(offset, 0.0);
            offsets.push(offset);
        }
        offsets
    }

    #[test]
    fn a_way_closes_its_gap_as_the_animation_ends() {
        for (name, target, shown, extents, corrected, offsets) in [
            ("left alone", 200.0, 600.0, LIST, 0.0, [400.0, 300.0, 200.0]),
            ("corrected", 200.0, 650.0, LIST, 50.0, [450.0, 350.0, 250.0]),
            ("to the start", 0.0, 300.0, LIST, -200.0, [150.0, 75.0, 0.0]),
            (
                "away from the start",
                0.0,
                540.0,
                LIST,
                40.0,
                [270.0, 135.0, 0.0],
            ),
            (
                "cut short on the way back",
                200.0,
                500.0,
                (0.0, 500.0),
                0.0,
                [350.0, 275.0, 200.0],
            ),
            (
                "cut short of the target",
                1800.0,
                900.0,
                (0.0, 900.0),
                0.0,
                [900.0; 3],
            ),
        ] {
            let middle = f64::midpoint(1000.0, target);
            let quarter = f64::midpoint(middle, target);
            let values = [middle, quarter, f64::midpoint(quarter, target), target];
            let way = Way::new(target, 1000.0, LIST, 0.0)
                .stepped(middle, 0.0)
                .laid_out(shown, extents, corrected);
            for (offset, expected) in steps(way, &values).into_iter().zip(offsets) {
                assert!((offset - expected).abs() < 1e-9, "{name}: {offset}");
            }
        }
    }

    /// A curve that goes past its end and comes back does so by as much as it does in a list left alone,
    /// or not at all while the offset is beside it.
    #[test]
    fn a_gap_is_no_part_of_an_overshoot() {
        let out = [10.0, -40.0, -100.0, -30.0, 0.0];
        let before = Way::new(0.0, 10.0, LIST, 0.0).laid_out(70.0, LIST, 60.0);
        assert_eq!(steps(before, &out), [-40.0, -100.0, -30.0, 0.0]);
        let past = [-10.0, -40.0, -100.0, -30.0, 0.0];
        let after = Way::new(0.0, -10.0, LIST, 0.0).laid_out(20.0, LIST, 30.0);
        for offset in steps(after, &past) {
            assert!((0.0..=20.0).contains(&offset), "{offset}");
        }
    }

    /// A curve that arrives early stands at its end, or a rounding from it, while layout goes on.
    #[test]
    fn a_way_goes_on_to_its_end_while_the_value_stands_there() {
        let way = Way::new(0.0, 0.0, LIST, 0.0).laid_out(200.0, LIST, 200.0);
        assert_eq!(way.step(1e-13, 1e-13, 0.0), 0.0);
    }

    #[test]
    fn a_target_the_content_ended_short_of_is_the_end_again_once_it_grows() {
        let cut = Way::new(1800.0, 1400.0, LIST, 0.0).laid_out(900.0, (0.0, 900.0), 0.0);
        assert_eq!(cut.end(), 900.0);
        assert_eq!(cut.laid_out(900.0, LIST, 0.0).end(), 1800.0);
    }

    #[test]
    fn the_target_goes_with_corrections_alone() {
        let start = Way::new(0.0, 1000.0, LIST, 0.0).stepped(900.0, -60.0);
        assert_eq!(
            start.laid_out(1100.0, LIST, 200.0).end(),
            60.0,
            "to the start"
        );
        let cut = Way::new(1800.0, 1000.0, (0.0, 1500.0), 0.0).stepped(1040.0, 60.0);
        assert_eq!(cut.end(), 1500.0, "the content ends before that");
        let back = Way::new(100.0, 800.0, LIST, 0.0)
            .laid_out(500.0, LIST, -300.0)
            .laid_out(800.0, LIST, 0.0);
        assert_eq!(back.end(), 100.0, "corrected to and fro");
        let pushed = Way::new(100.0, 1000.0, LIST, 0.0)
            .laid_out(500.0, (0.0, 500.0), 0.0)
            .laid_out(700.0, (0.0, 700.0), 200.0);
        assert_eq!(pushed.end(), 300.0, "pushed down with the end it is at");
        let regrown = Way::new(500.0, 1200.0, LIST, 0.0).laid_out(900.0, (0.0, 950.0), 0.0);
        assert_eq!(
            regrown.end(),
            500.0,
            "brought to an end that moved out since"
        );
    }

    #[test]
    fn an_offset_nothing_moved_is_the_value_of_its_animation_to_the_bit() {
        let values = [312.7, 0.1 + 0.2, 1.0 / 3.0, 100.0];
        let offsets = steps(Way::new(100.0, 312.7, LIST, 0.0), &values);
        for (offset, value) in offsets.iter().zip(&values[1..]) {
            assert_eq!(offset.to_bits(), value.to_bits());
        }
    }
}
