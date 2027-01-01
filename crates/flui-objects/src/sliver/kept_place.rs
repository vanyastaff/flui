//! Over which stretch of a scroll a header keeps its place in the window (ADR-0638 §4).

use flui_layer::StaysWithin;
use flui_rendering::constraints::{GrowthDirection, SliverConstraints};

/// How far the content of a sliver laid out under `constraints` scrolls until its start is where the
/// pinned slivers before it end; negative once it is past that.
pub(super) fn distance_to_hold(constraints: &SliverConstraints) -> f64 {
    if constraints.scroll_offset > 0.0 || constraints.overlap > 0.0 {
        -(constraints.scroll_offset + constraints.overlap.max(0.0))
    } else {
        constraints.edge_distance - constraints.preceding_obstruction
    }
}

/// A header laid out under `constraints` that stays at the leading edge once it came there.
pub(super) fn pinned(constraints: &SliverConstraints) -> StaysWithin {
    let is_first = constraints.preceding_scroll_extent == 0.0 && constraints.edge_distance <= 0.0;
    let from = if constraints.overlap < 0.0 || is_first {
        // The first of its viewport does not go along with content pulled past its start.
        f64::NEG_INFINITY
    } else {
        distance_to_hold(constraints)
    };
    along(constraints, StaysWithin::new(from, f64::INFINITY))
}

/// A header laid out under `constraints` that leaves with the content and comes back with it, now
/// hidden by `hidden` of its extent: whole again, it stays until the content is back at its place. One
/// that is not hidden stays below the pinned headers before it until the content would hide it.
pub(super) fn floating(constraints: &SliverConstraints, hidden: f64) -> StaysWithin {
    let to = if constraints.scroll_offset > 0.0 {
        -hidden
    } else {
        constraints.edge_distance
    };
    along(
        constraints,
        StaysWithin::new(distance_to_hold(constraints), to),
    )
}

/// `within`, a stretch of the scroll of a sliver laid out under `constraints`, as one of its
/// viewport's: a sliver before the center is scrolled forward as its viewport is scrolled back.
pub(super) fn along(constraints: &SliverConstraints, within: StaysWithin) -> StaysWithin {
    match constraints.growth_direction {
        GrowthDirection::Forward => within,
        GrowthDirection::Reverse => within.mirrored(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constraints(scroll_offset: f64, overlap: f64, remaining: f64) -> SliverConstraints {
        let mut constraints = SliverConstraints::default();
        constraints.scroll_offset = scroll_offset;
        constraints.overlap = overlap;
        constraints.preceding_scroll_extent = 300.0;
        constraints.remaining_paint_extent = remaining;
        constraints.viewport_main_axis_extent = 400.0;
        constraints.edge_distance = match (scroll_offset, remaining) {
            (0.0, 0.0) => f64::INFINITY,
            (0.0, _) => 400.0 - remaining,
            _ => -scroll_offset,
        };
        constraints
    }

    #[test]
    fn a_pinned_header_stays_from_where_it_comes_to_the_edge() {
        let stays = |constraints| pinned(&constraints);
        let on = f64::INFINITY;
        assert_eq!(
            stays(constraints(0.0, 0.0, 320.0)),
            StaysWithin::new(80.0, on)
        );
        assert_eq!(stays(constraints(0.0, 0.0, 0.0)), StaysWithin::new(on, on));
        assert_eq!(
            stays(constraints(90.0, 20.0, 400.0)),
            StaysWithin::new(-110.0, on)
        );
        assert_eq!(stays(constraints(0.0, -30.0, 400.0)), StaysWithin::ALWAYS);
    }

    /// Red-check: hold it at the edge itself.
    /// ```diff
    /// src/sliver/kept_place.rs
    /// -        constraints.edge_distance - constraints.preceding_obstruction
    /// +        constraints.edge_distance
    /// ```
    #[test]
    fn a_header_to_come_stays_below_the_pinned_ones_before_it() {
        let to_come = constraints(0.0, 0.0, 320.0).with_edge(80.0, 50.0);
        assert_eq!(pinned(&to_come), StaysWithin::new(30.0, f64::INFINITY));
        assert_eq!(floating(&to_come, 0.0), StaysWithin::new(30.0, 80.0));
        let held = constraints(0.0, 20.0, 370.0).with_edge(30.0, 50.0);
        assert_eq!(floating(&held, 0.0), StaysWithin::new(-20.0, 30.0));
    }

    #[test]
    fn a_floating_header_stays_between_its_place_and_the_whole_of_it() {
        let stays = floating(&constraints(500.0, 0.0, 400.0), 40.0);
        assert_eq!(stays, StaysWithin::new(-500.0, -40.0));
    }

    /// Red-check: take the stretch as it is.
    /// ```diff
    /// src/sliver/kept_place.rs
    /// -        GrowthDirection::Reverse => within.mirrored(),
    /// +        GrowthDirection::Reverse => within,
    /// ```
    #[test]
    fn a_header_before_the_center_stays_as_its_viewport_scrolls_back() {
        let mut constraints = constraints(90.0, 0.0, 400.0);
        constraints.growth_direction = GrowthDirection::Reverse;
        assert_eq!(
            pinned(&constraints),
            StaysWithin::new(-90.0, f64::INFINITY).mirrored()
        );
        constraints.preceding_scroll_extent = 0.0;
        assert_eq!(pinned(&constraints), StaysWithin::ALWAYS);
    }

    #[test]
    fn the_first_header_stays_while_content_is_pulled_past_its_start() {
        let mut constraints = constraints(0.0, 0.0, 400.0);
        constraints.preceding_scroll_extent = 0.0;
        assert_eq!(pinned(&constraints), StaysWithin::ALWAYS);
    }
}
