//! `Rect::shown_through`: what of a clip a pixel that also touches the ink touches, whatever the
//! size of the pixel.

use flui_foundation::geometry::Rect;

fn ink_shows_what_it_shares_with_its_clip_or_the_nearest_strip() {
    let clip = Rect::from_ltrb(0.0, 0.0, 100.0, 60.0);
    let ltrb = Rect::from_ltrb;
    for (named, ink, shown) in [
        (
            "inside",
            ltrb(10.0, 10.0, 20.0, 20.0),
            ltrb(10.0, 10.0, 20.0, 20.0),
        ),
        (
            "around",
            ltrb(-10.0, -10.0, 200.0, 200.0),
            ltrb(0.0, 0.0, 100.0, 60.0),
        ),
        (
            "across a side",
            ltrb(90.0, 20.0, 150.0, 40.0),
            ltrb(90.0, 20.0, 100.0, 40.0),
        ),
        (
            "left of it",
            ltrb(-90.0, 20.0, -50.0, 40.0),
            ltrb(0.0, 20.0, 1.0, 40.0),
        ),
        (
            "above it",
            ltrb(20.0, -9.0, 40.0, -3.0),
            ltrb(20.0, 0.0, 40.0, 1.0),
        ),
        (
            "right of it",
            ltrb(130.0, 20.0, 150.0, 40.0),
            ltrb(99.0, 20.0, 100.0, 40.0),
        ),
        (
            "below it",
            ltrb(20.0, 600.0, 40.0, 700.0),
            ltrb(20.0, 59.0, 40.0, 60.0),
        ),
        (
            "past a corner",
            ltrb(130.0, 70.0, 150.0, 90.0),
            ltrb(99.0, 59.0, 100.0, 60.0),
        ),
        (
            "up to a side",
            ltrb(100.0, 20.0, 150.0, 40.0),
            ltrb(99.0, 20.0, 100.0, 40.0),
        ),
    ] {
        assert_eq!(ink.shown_through(&clip), shown, "{named}");
    }
    let hairline = ltrb(0.0, 0.0, 0.25, 60.0);
    assert_eq!(
        ltrb(5.0, 0.0, 9.0, 60.0).shown_through(&hairline),
        hairline,
        "a clip narrower than the strip"
    );
}

fn a_pixel_that_touches_the_ink_and_the_clip_touches_what_is_shown() {
    // xorshift64: the same boxes on every run.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut between = |low: f64, high: f64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        low + (high - low) * ((state >> 11) as f64 / (1_u64 << 53) as f64)
    };
    let mut apart = 0_u32;
    for _ in 0..50_000 {
        let mut boxed = |side: f64| {
            let (left, top) = (between(-10.0, 10.0), between(-10.0, 10.0));
            Rect::from_xywh(left, top, between(0.1, side), between(0.1, side))
        };
        // Pixels from a tenth of a unit to twenty units wide.
        let (ink, clip, pixel) = (boxed(6.0), boxed(6.0), boxed(20.0));
        if pixel.intersect(&ink).is_none() || pixel.intersect(&clip).is_none() {
            continue;
        }
        let shown = ink.shown_through(&clip);
        assert!(clip.contains_rect(&shown), "{ink:?} through {clip:?}");
        assert!(
            pixel.intersect(&shown).is_some(),
            "{pixel:?} shows {ink:?} through {clip:?}, not {shown:?}"
        );
        apart += u32::from(ink.intersect(&clip).is_none());
    }
    assert!(apart > 1_000, "{apart} pixels show ink off the clip");
}

#[test]
fn ink_shown_through_a_clip() {
    crate::run_table(&[
        (
            "ink_shows_what_it_shares_with_its_clip_or_the_nearest_strip",
            ink_shows_what_it_shares_with_its_clip_or_the_nearest_strip,
        ),
        (
            "a_pixel_that_touches_the_ink_and_the_clip_touches_what_is_shown",
            a_pixel_that_touches_the_ink_and_the_clip_touches_what_is_shown,
        ),
    ]);
}
