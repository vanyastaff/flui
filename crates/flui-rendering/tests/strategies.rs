//! What `flui_rendering::testing::strategy` draws.

use flui_foundation::geometry::Size;
use flui_foundation::testing::goals::{Goals, cases};
use flui_rendering::testing::strategy::bounded_constraints;
use proptest::prelude::*;

/// The constraints drawn within a size are normalized and allow nothing past it, and each kind of
/// them comes: tight, loose, a range apart from zero, a zero and a fraction of a pixel.
#[test]
fn bounded_constraints_stay_within_the_size_and_come_in_every_kind() {
    let goals = Goals::new();
    let tight = goals.must("both axes were tight");
    let loose = goals.must("an axis was loose");
    let ranged = goals.must("an axis had a least length below its greatest");
    let empty = goals.must("an axis had no room");
    let fraction = goals.must("a length had a fraction");
    let most = Size::new(400.0, 300.0);
    proptest!(ProptestConfig::with_cases(cases(1_024)), |(drawn in bounded_constraints(most))| {
        assert_eq!(drawn.normalize(), drawn);
        assert!(drawn.max_width <= most.width && drawn.max_height <= most.height);
        tight.reach_if(drawn.has_tight_width() && drawn.has_tight_height());
        loose.reach_if(drawn.min_width == 0.0 && drawn.max_width > 0.0);
        ranged.reach_if(drawn.min_width > 0.0 && drawn.min_width < drawn.max_width);
        empty.reach_if(drawn.max_height == 0.0);
        fraction.reach_if(drawn.max_width.fract() != 0.0);
    });
}
