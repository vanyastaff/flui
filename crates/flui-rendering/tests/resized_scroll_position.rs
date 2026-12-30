//! How a position answers for an offset chosen before layout changed the viewport or the content, and the
//! page a viewport squeezed to no length opens on.

use flui_rendering::view::{
    DimensionChangePolicy, OffsetWriteCause, ScrollPosition, ViewportOffset,
};

/// A position of a viewport 400 long, on page 3 of pages half as long.
fn half_pages() -> ScrollPosition {
    let mut position = ScrollPosition::fixed(600.0);
    position.set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
        viewport_fraction: 0.5,
        initial_page: Some(3.0),
    });
    let _ = position.apply_viewport_dimension(400.0);
    position
}

#[test]
fn an_offset_of_another_viewport_is_on_the_same_page_where_pages_are_kept() {
    let mut position = half_pages();
    let _ = position.apply_viewport_dimension(800.0);
    assert_eq!(position.pixels(), 1200.0, "the shown offset keeps its page");
    for (offset, from, now) in [
        (600.0, 400.0, 1200.0),
        (700.0, 400.0, 1400.0),
        (-50.0, 400.0, -100.0),
        (700.0, 800.0, 700.0),
        (700.0, 0.0, 700.0),
    ] {
        assert_eq!(
            position.offset_from_viewport(offset, from),
            now,
            "{offset} of a viewport of {from}"
        );
    }
}

#[test]
fn an_offset_of_another_viewport_is_the_same_where_pixels_are_kept() {
    let mut position = ScrollPosition::fixed(600.0);
    let _ = position.apply_viewport_dimension(400.0);
    let _ = position.apply_viewport_dimension(800.0);
    assert_eq!(position.offset_from_viewport(700.0, 400.0), 700.0);
    assert!(!position.rest_at_while_collapsed(700.0, 400.0));
}

#[test]
fn a_run_ended_by_a_collapse_leaves_its_page_unless_one_was_asked_for() {
    for asked in [None, Some(1.0)] {
        let mut position = half_pages();
        assert!(
            !position.rest_at_while_collapsed(800.0, 400.0),
            "not collapsed"
        );
        let _ = position.apply_viewport_dimension(0.0);
        if let Some(page) = asked {
            assert!(position.set_cached_page_while_collapsed(page));
        }
        assert_eq!(
            position.rest_at_while_collapsed(800.0, 400.0),
            asked.is_none()
        );
        assert_eq!(position.cached_page(), asked.or(Some(4.0)));
        let _ = position.apply_viewport_dimension(0.0);
        let _ = position.apply_viewport_dimension(800.0);
        assert_eq!(position.pixels(), asked.unwrap_or(4.0) * 400.0);
    }
}

#[test]
fn a_correction_is_counted_and_a_clamp_is_not() {
    let mut position = ScrollPosition::fixed(900.0);
    let _ = position.apply_viewport_dimension(300.0);
    let _ = position.apply_content_dimensions(0.0, 1000.0);
    position.correct_by(40.0);
    let _ = position.apply_content_dimensions(0.0, 500.0);
    position.correct_by(-10.0);
    assert_eq!(position.pixels(), 490.0);
    assert_eq!(position.corrected_by_layout(), 30.0);
}

#[test]
fn a_page_policy_with_an_unusable_fraction_or_page_is_refused() {
    let unusable = [
        (0.0, Some(3.0)),
        (-0.5, Some(3.0)),
        (f64::NAN, Some(3.0)),
        (f64::INFINITY, Some(3.0)),
        (0.5, Some(f64::NAN)),
        (0.5, Some(f64::INFINITY)),
    ];
    for (viewport_fraction, initial_page) in unusable {
        let mut position = ScrollPosition::fixed(600.0);
        position.set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
            viewport_fraction,
            initial_page,
        });
        for dimension in [400.0, 800.0, 0.0, 400.0] {
            let _ = position.apply_viewport_dimension(dimension);
            assert_eq!(
                position.pixels(),
                600.0,
                "{viewport_fraction} from {initial_page:?}, at {dimension}: the pixels are kept"
            );
        }

        let mut position = half_pages();
        position.set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
            viewport_fraction,
            initial_page,
        });
        let _ = position.apply_viewport_dimension(800.0);
        assert_eq!(
            position.pixels(),
            1200.0,
            "{viewport_fraction} from {initial_page:?}: the page policy before it stays"
        );
    }
}

#[test]
fn a_collapsed_viewport_keeps_its_page_over_one_that_is_not_finite() {
    for page in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut position = half_pages();
        let _ = position.apply_viewport_dimension(0.0);
        assert!(!position.set_cached_page_while_collapsed(page), "{page}");
        assert_eq!(position.cached_page(), Some(3.0), "{page}");
        let _ = position.apply_viewport_dimension(400.0);
        assert_eq!(position.pixels(), 600.0, "{page}: back on page 3");
    }
}

/// A lazy sliver corrects by estimates, and may correct past an end the extents did not move. The
/// layout is asked for again at the end. Where a bounce or a drag already stood past it, a correction
/// goes no further, and one that comes back is kept whole.
#[test]
fn a_correction_past_an_end_that_did_not_move_stops_there() {
    // Where the position stands, what a layout corrects it by, where it rests.
    let cases = [
        (450.0, 40.0, 490.0),
        (450.0, 80.0, 500.0),
        (30.0, -80.0, 0.0),
        (540.0, 20.0, 540.0),
        (540.0, -20.0, 520.0),
        (-40.0, -20.0, -40.0),
    ];
    for (stands, by, rests) in cases {
        let (mut position, writer) = ScrollPosition::with_writer(stands);
        let _ = position.apply_viewport_dimension(300.0);
        // The first extents clamp; the position is put past the end after them.
        let _ = position.apply_content_dimensions(0.0, 500.0);
        writer.set_pixels(stands, OffsetWriteCause::Programmatic);
        assert!(position.apply_content_dimensions(0.0, 500.0));
        assert_eq!(position.pixels(), stands, "the user stands where they are");

        position.correct_by(by);
        assert_eq!(
            position.apply_content_dimensions(0.0, 500.0),
            rests == stands + by,
            "{stands} corrected by {by} asks for a layout when it was cut"
        );
        assert_eq!(position.pixels(), rests, "{stands} corrected by {by}");
        assert!(position.apply_content_dimensions(0.0, 500.0));
    }
}

/// A field applies its extents and then corrects its offset to show the caret, so the correction is
/// still pending when the user drags past the end. The next layout leaves the offset where the finger
/// holds it: what the user wrote is no correction's.
#[test]
fn an_offset_written_after_a_correction_is_the_users() {
    let (mut position, writer) = ScrollPosition::with_writer(300.0);
    let _ = position.apply_viewport_dimension(300.0);
    let _ = position.apply_content_dimensions(0.0, 500.0);
    position.correct_by(100.0);
    writer.set_pixels(540.0, OffsetWriteCause::UserInput);
    assert!(position.apply_content_dimensions(0.0, 500.0));
    assert_eq!(position.pixels(), 540.0);
}

/// A viewport opened on a page the content does not reach is at the end of the content, also where the
/// content ends as it did.
///
/// Red-check: take the page's offset for where the user stood.
/// ```diff
/// src/view/scroll_position.rs
/// -                    && self.viewport_dimension == 0.0)
/// +                    && self.viewport_dimension < 0.0)
/// ```
#[test]
fn a_viewport_opened_on_a_page_past_the_content_is_at_its_end() {
    let mut position = half_pages();
    let _ = position.apply_content_dimensions(0.0, 0.0);
    let _ = position.apply_viewport_dimension(0.0);
    let _ = position.apply_content_dimensions(0.0, 0.0);
    assert!(position.set_cached_page_while_collapsed(1.0));
    let _ = position.apply_viewport_dimension(400.0);
    let _ = position.apply_content_dimensions(0.0, 0.0);
    assert_eq!(position.pixels(), 0.0);
}
