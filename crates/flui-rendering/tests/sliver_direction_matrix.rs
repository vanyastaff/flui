//! Pure-math regression matrix for sliver direction composition.
//!
//! Covers 4 axis directions × 2 growth directions × 3 concerns: effective axis, which way up a
//! child paints, and scroll-direction composition.

use flui_rendering::constraints::AxisDirection::*;
use flui_rendering::{
    constraints::{GrowthDirection, apply_growth_direction_to_scroll_direction, right_way_up},
    view::ScrollDirection,
};

#[test]
pub(crate) fn sliver_direction_matrix_eight_by_three() {
    let cases = [
        (TopToBottom, GrowthDirection::Forward, TopToBottom, true),
        (TopToBottom, GrowthDirection::Reverse, BottomToTop, false),
        (BottomToTop, GrowthDirection::Forward, BottomToTop, false),
        (BottomToTop, GrowthDirection::Reverse, TopToBottom, true),
        (LeftToRight, GrowthDirection::Forward, LeftToRight, true),
        (LeftToRight, GrowthDirection::Reverse, RightToLeft, false),
        (RightToLeft, GrowthDirection::Forward, RightToLeft, false),
        (RightToLeft, GrowthDirection::Reverse, LeftToRight, true),
    ];

    for (axis, growth, expected_axis, expected_right_way_up) in cases {
        assert_eq!(
            growth.apply_to_axis_direction(axis),
            expected_axis,
            "effective axis: axis={axis:?}, growth={growth:?}",
        );
        assert_eq!(
            right_way_up(axis, growth),
            expected_right_way_up,
            "right_way_up: axis={axis:?}, growth={growth:?}",
        );
        assert_eq!(
            apply_growth_direction_to_scroll_direction(ScrollDirection::Forward, growth),
            if growth.is_reverse() {
                ScrollDirection::Reverse
            } else {
                ScrollDirection::Forward
            },
            "scroll direction from Forward user scroll: axis={axis:?}, growth={growth:?}",
        );
        assert_eq!(
            apply_growth_direction_to_scroll_direction(ScrollDirection::Reverse, growth),
            if growth.is_reverse() {
                ScrollDirection::Forward
            } else {
                ScrollDirection::Reverse
            },
            "scroll direction from Reverse user scroll: axis={axis:?}, growth={growth:?}",
        );
    }
}
