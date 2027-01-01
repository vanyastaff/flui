//! Over which stretch of a scroll a header keeps its place in the window (ADR-0639 §4).

use flui_layer::StaysWithin;
use flui_rendering::constraints::{GrowthDirection, MovesAlong, SliverConstraints, SliverGeometry};

use super::floating_header_state::FloatStep;

/// How far the content of a sliver laid out under `constraints` scrolls until its start is where the
/// pinned slivers before it end; negative once it is past that.
pub(super) fn distance_to_hold(constraints: &SliverConstraints) -> f64 {
    if constraints.scroll_offset > 0.0 || constraints.overlap > 0.0 {
        -(constraints.scroll_offset + constraints.overlap.max(0.0))
    } else {
        constraints.edge_distance - constraints.preceding_obstruction
    }
}

/// Whether a header laid out under `constraints` stands at the start of its viewport, with pinned ones
/// alone before it, where content
/// pulled past that start leaves it behind.
fn stays_when_pulled(constraints: &SliverConstraints) -> bool {
    constraints.starts_viewport || constraints.overlap < 0.0
}

/// How far the content of the viewport scrolls until it is at its start; negative once it is past that.
fn distance_to_start(constraints: &SliverConstraints) -> f64 {
    constraints.edge_distance - constraints.preceding_scroll_extent
}

/// How far a header laid out under `constraints` moves along that is another one in each frame in
/// which the content is pulled past its start.
pub(super) fn moves_from_the_start(constraints: &SliverConstraints) -> MovesAlong {
    if stays_when_pulled(constraints) {
        moves_outside(
            constraints,
            f64::NEG_INFINITY,
            distance_to_start(constraints),
        )
    } else {
        MovesAlong::FREELY
    }
}

/// How far a header laid out under `constraints` moves along that holds where the content is pulled
/// past its start, and holds at the edge. Where it goes with the content in between, past an inset or
/// under a header that shrinks, one stretch does not tell both.
pub(super) fn moves_unless_pulled(constraints: &SliverConstraints) -> MovesAlong {
    if distance_to_hold(constraints) > distance_to_start(constraints) {
        moves_from_the_start(constraints)
    } else {
        MovesAlong::FREELY
    }
}

/// A header laid out under `constraints` that stays at the leading edge once it came there.
pub(super) fn pinned(constraints: &SliverConstraints) -> StaysWithin {
    let from = if stays_when_pulled(constraints) {
        f64::NEG_INFINITY
    } else {
        distance_to_hold(constraints)
    };
    along(constraints, StaysWithin::new(from, f64::INFINITY))
}

/// A header laid out under `constraints` that goes with the content, and stays where the content is
/// pulled past the start from under it; `None` for one that is not at that start.
pub(super) fn scrolling(constraints: &SliverConstraints) -> Option<StaysWithin> {
    let within = StaysWithin::new(f64::NEG_INFINITY, distance_to_start(constraints));
    stays_when_pulled(constraints).then(|| {
        let within = if constraints.overlap < 0.0 {
            within
        } else {
            within.from_its_own_place()
        };
        along(constraints, within)
    })
}

/// A header laid out under `constraints` that leaves with the content and comes back as `float` says.
///
/// Whole again, it stays until the content is back at its place. One that does not come back stays as
/// much hidden as it is until its place in the content comes by. One that has not reached the edge yet
/// stays below the pinned headers before it until the content would hide it.
pub(super) fn floating(constraints: &SliverConstraints, float: &FloatStep) -> StaysWithin {
    let scrolled = constraints.scroll_offset;
    let within = if scrolled <= 0.0 {
        StaysWithin::new(distance_to_hold(constraints), constraints.edge_distance)
    } else if float.is_shown_from_its_place() {
        StaysWithin::new(distance_to_hold(constraints), -float.effective)
    } else {
        StaysWithin::new(float.effective - scrolled, 0.0)
    };
    along(constraints, within)
}

/// As [`floating`], for a header that stays behind where the content is pulled past its start.
pub(super) fn floating_from_the_start(
    constraints: &SliverConstraints,
    float: &FloatStep,
) -> StaysWithin {
    let scrolled = constraints.scroll_offset;
    let to = if scrolled <= 0.0 {
        constraints.edge_distance
    } else if float.is_shown_from_its_place() {
        -float.effective
    } else {
        return floating(constraints, float);
    };
    if !stays_when_pulled(constraints) {
        return floating(constraints, float);
    }
    let within = StaysWithin::new(f64::NEG_INFINITY, to);
    let is_at_its_place = constraints.overlap >= 0.0 && float.effective == scrolled;
    along(
        constraints,
        if is_at_its_place {
            within.from_its_own_place()
        } else {
            within
        },
    )
}

/// How far a sliver laid out under `constraints` moves along that is another picture over the stretch
/// of the scroll from `from` to `to`. What is farther than a run goes in the time it states is no
/// limit: told, it would be another geometry in each frame.
pub(super) fn moves_outside(constraints: &SliverConstraints, from: f64, to: f64) -> MovesAlong {
    /// A run at 8000 px/s goes less in the quarter of a second its path is long.
    const RUN: f64 = 2000.0;
    let far = RUN.max(constraints.viewport_main_axis_extent);
    if from > far || to < -far {
        MovesAlong::FREELY
    } else {
        MovesAlong::outside(from, to)
    }
}

/// How far a header laid out under `constraints` moves along that changes while it is scrolled by up to
/// `changes` past the edge.
pub(super) fn moves_unless_changing(constraints: &SliverConstraints, changes: f64) -> MovesAlong {
    let begins = constraints.edge_distance;
    moves_outside(constraints, begins, begins + changes)
}

/// As [`moves_unless_changing`], for one that comes back as `float` says.
pub(super) fn float_moves(
    constraints: &SliverConstraints,
    float: &FloatStep,
    changes: f64,
) -> MovesAlong {
    if constraints.scroll_offset <= 0.0 {
        return moves_unless_changing(constraints, changes);
    }
    let hidden = float.effective;
    let as_hidden = moves_outside(constraints, -hidden, changes - hidden);
    if float.is_shown_from_its_place() {
        return as_hidden;
    }
    let moves = moves_unless_changing(constraints, changes).and(as_hidden);
    if constraints.overlap <= 0.0 && !constraints.starts_viewport {
        moves
    } else {
        // Back at its place it is held there, below what is pinned or where the content is pulled from
        // under it: a second stay, which one stretch does not tell.
        moves.and(moves_outside(
            constraints,
            f64::NEG_INFINITY,
            constraints.edge_distance,
        ))
    }
}

/// How far a group laid out under `constraints` moves along that ends `extent` after its start and
/// pins `pinned` of it until then: its end pushes that off.
pub(super) fn moves_until_pushed(
    constraints: &SliverConstraints,
    extent: f64,
    pinned: f64,
) -> MovesAlong {
    if pinned > 0.0 {
        let ends = constraints.edge_distance + extent;
        let pushes = ends - constraints.preceding_obstruction - pinned;
        moves_outside(constraints, pushes, ends)
    } else {
        MovesAlong::FREELY
    }
}

/// The floating headers of a walk over slivers. One takes what is pinned below it along as it leaves
/// and comes back, which the pinned one cannot tell.
#[derive(Default)]
pub(super) struct FloatsBefore {
    /// Whether one of them is shown in part.
    is_moving: bool,
}

impl FloatsBefore {
    /// How far the next sliver of the walk moves along for its place below the floating ones, laid out
    /// under `constraints` with `geometry`.
    pub(super) fn carry(
        &mut self,
        constraints: &SliverConstraints,
        geometry: &SliverGeometry,
    ) -> MovesAlong {
        if !geometry.visible {
            return MovesAlong::FREELY;
        }
        let is_carried = geometry.max_scroll_obstruction_extent > 0.0
            && constraints.overlap > constraints.preceding_obstruction + 0.5;
        let moves = if !is_carried {
            MovesAlong::FREELY
        } else if self.is_moving {
            MovesAlong::NOT
        } else {
            MovesAlong::outside(0.0, f64::INFINITY)
        };
        let in_its_place = (geometry.scroll_extent - constraints.scroll_offset).max(0.0);
        self.is_moving |= constraints.scroll_offset > 0.0
            && geometry.paint_extent > in_its_place
            && geometry.paint_extent < geometry.max_paint_extent
            && geometry.pinned_extent < geometry.paint_extent;
        moves
    }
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
        assert_eq!(
            floating(&to_come, &FloatStep::at(0.0, false)),
            StaysWithin::new(30.0, 80.0)
        );
        let held = constraints(0.0, 20.0, 370.0).with_edge(30.0, 50.0);
        assert_eq!(
            floating(&held, &FloatStep::at(0.0, false)),
            StaysWithin::new(-20.0, 30.0)
        );
    }

    #[test]
    fn a_floating_header_stays_between_its_place_and_the_whole_of_it() {
        let stays = |comes_back| {
            floating(
                &constraints(500.0, 0.0, 400.0),
                &FloatStep::at(40.0, comes_back),
            )
        };
        assert_eq!(stays(true), StaysWithin::new(-500.0, -40.0));
        assert_eq!(
            stays(false),
            StaysWithin::new(-460.0, 0.0),
            "as hidden as it is"
        );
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
    }

    #[test]
    fn the_first_header_stays_while_content_is_pulled_past_its_start() {
        let mut constraints = constraints(0.0, 0.0, 400.0);
        constraints.starts_viewport = true;
        assert_eq!(pinned(&constraints), StaysWithin::ALWAYS);
    }
}
