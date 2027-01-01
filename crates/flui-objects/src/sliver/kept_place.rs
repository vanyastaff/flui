//! Over which stretch of a scroll a header keeps its place in the window (ADR-0637 §4).

use flui_layer::StaysWithin;
use flui_rendering::constraints::SliverConstraints;

/// A header laid out under `constraints` that stays at the leading edge once it came there.
///
/// One that is yet to come is held at the edge of the window itself: how much of it the headers
/// before it will cover by then, its constraints do not say.
pub(super) fn pinned(constraints: &SliverConstraints) -> StaysWithin {
    let from = if constraints.overlap < 0.0
        || constraints.preceding_scroll_extent == 0.0 && constraints.scroll_offset > 0.0
    {
        // The first of its viewport does not go along with content pulled past its start.
        f64::NEG_INFINITY
    } else if constraints.scroll_offset > 0.0 || constraints.overlap > 0.0 {
        -(constraints.scroll_offset + constraints.overlap)
    } else if constraints.remaining_paint_extent > 0.0 {
        constraints.viewport_main_axis_extent - constraints.remaining_paint_extent
    } else {
        f64::INFINITY
    };
    StaysWithin::new(from, f64::INFINITY)
}

/// A header laid out under `constraints` that leaves with the content and comes back with it, now
/// hidden by `hidden` of its extent: whole again, it stays until the content is back at its place.
pub(super) fn floating(constraints: &SliverConstraints, hidden: f64) -> StaysWithin {
    StaysWithin::new(-constraints.scroll_offset, -hidden)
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

    #[test]
    fn a_floating_header_stays_between_its_place_and_the_whole_of_it() {
        let stays = floating(&constraints(500.0, 0.0, 400.0), 40.0);
        assert_eq!(stays, StaysWithin::new(-500.0, -40.0));
    }
}
