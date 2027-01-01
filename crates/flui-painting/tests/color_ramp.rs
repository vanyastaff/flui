//! `ColorRamp`: where its stops stand, what colour it has between them in each of its spaces, and
//! what tells one from another.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use flui_painting::DrawOp;
use flui_painting::paint::{Paint, Shader, TileMode};
use flui_painting::styling::{
    Color, ColorRamp, ColorStop, EmptyColorRamp, GradientAlpha, GradientColorSpace, LinearGradient,
};
use flui_painting::testing::record;

const SPACES: [GradientColorSpace; 3] = [
    GradientColorSpace::Oklab,
    GradientColorSpace::LinearSrgb,
    GradientColorSpace::Srgb,
];
const ALPHAS: [GradientAlpha; 2] = [GradientAlpha::Premultiplied, GradientAlpha::Straight];

fn places(ramp: &ColorRamp) -> Vec<f64> {
    ramp.stops().iter().map(|stop| stop.at).collect()
}

/// `actual` is `expected`, each channel to a quarter of a step of 8-bit colour.
#[track_caller]
fn assert_color(actual: Color, expected: [f32; 4], what: &str) {
    let actual = actual.to_rgba_f32_array();
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() <= 0.001),
        "{what}: {actual:?}, not {expected:?}"
    );
}

/// The places written, and those the ramp has: CSS Images 4 §3.5.3, whose fix-up a ramp out of
/// order gets, with a place outside the gradient moved to its nearer end.
#[test]
pub(crate) fn a_ramp_puts_its_stops_in_order() {
    let nan = f64::NAN;
    for (written, stands) in [
        ([0.0, 0.5, 1.0], [0.0, 0.5, 1.0]),
        ([0.2, 0.3, 0.9], [0.2, 0.3, 0.9]),
        ([0.5, 0.5, 0.5], [0.5, 0.5, 0.5]),
        ([0.8, 0.2, 0.9], [0.8, 0.8, 0.9]),
        ([1.0, 0.5, 0.0], [1.0, 1.0, 1.0]),
        ([-2.0, -1.0, 2.0], [0.0, 0.0, 1.0]),
        ([nan, 0.5, nan], [0.0, 0.5, 0.5]),
        ([0.3, f64::INFINITY, 0.4], [0.3, 1.0, 1.0]),
        ([f64::NEG_INFINITY, 0.3, 0.4], [0.0, 0.3, 0.4]),
    ] {
        let ramp = ColorRamp::from(written.map(|at| (at, Color::RED)));
        assert_eq!(places(&ramp), stands, "written {written:?}");
        let counted = ColorRamp::try_new(written.map(|at| ColorStop {
            at,
            color: Color::RED,
        }));
        assert_eq!(counted.as_ref(), Ok(&ramp), "counted at run time");
    }
}

/// Colours with no places stand at even steps, one colour at the start, and none is refused.
#[test]
pub(crate) fn colors_with_no_places_stand_at_even_steps() {
    let (red, green, blue) = (Color::RED, Color::GREEN, Color::BLUE);
    assert_eq!(places(&ColorRamp::from([red])), [0.0]);
    assert_eq!(places(&ColorRamp::from([red, blue])), [0.0, 1.0]);
    assert_eq!(
        places(&ColorRamp::from([red; 5])),
        [0.0, 0.25, 0.5, 0.75, 1.0]
    );
    let counted = ColorRamp::try_even(vec![red, green, blue]);
    assert_eq!(counted, Ok(ColorRamp::from([red, green, blue])));
    assert_eq!(ColorRamp::try_even(Vec::new()), Err(EmptyColorRamp));
    assert_eq!(ColorRamp::try_new([]), Err(EmptyColorRamp));
}

/// Stops at 0.25, 0.75 and 1.0, exact in binary, so a share between two is too: beyond the ends
/// it has their colours, at a stop that stop's, between two a blend of both, and on a hard edge
/// the later one.
#[test]
pub(crate) fn a_ramp_has_a_color_everywhere() {
    let (red, blue, green) = (Color::RED, Color::BLUE, Color::GREEN);
    let ramp = ColorRamp::from([(0.25, red), (0.75, blue), (1.0, green)]);
    for (at, expected) in [
        (f64::NEG_INFINITY, red),
        (-1.0, red),
        (0.0, red),
        (0.25, red),
        (0.5, Color::lerp(red, blue, 0.5)),
        (0.75, blue),
        (0.875, Color::lerp(blue, green, 0.5)),
        (1.0, green),
        (1.5, green),
    ] {
        assert_eq!(ramp.color_at(at), expected, "at {at}");
    }
    let ends_early = ColorRamp::from([(0.0, red), (0.5, blue)]);
    assert_eq!(ends_early.color_at(0.9), blue);
    let edge = ColorRamp::from([(0.0, red), (0.5, blue), (0.5, green), (1.0, Color::WHITE)]);
    assert_eq!(edge.color_at(0.5), green);
    assert_eq!(edge.color_at(0.25), Color::lerp(red, blue, 0.5));
    let one = ColorRamp::from([(0.3, blue)]);
    assert_eq!([0.0, 0.3, 0.9].map(|at| one.color_at(at)), [blue; 3]);
}

/// Half way from black to white is the middle of the ramp's own space, encoded in sRGB: 0.5
/// itself, 0.5 of the light, and Oklab's lightness of 0.5, whose light is 0.5 cubed.
#[test]
pub(crate) fn a_ramp_blends_in_its_space() {
    for (space, grey) in [
        (GradientColorSpace::Srgb, 0.5),
        (GradientColorSpace::LinearSrgb, 0.7354),
        (GradientColorSpace::Oklab, 0.3886),
    ] {
        for alpha in ALPHAS {
            let ramp = ColorRamp::from([Color::BLACK, Color::WHITE])
                .in_color_space(space)
                .in_alpha(alpha);
            assert_eq!((ramp.color_space(), ramp.alpha()), (space, alpha));
            let what = format!("{space:?}, {alpha:?}");
            assert_color(ramp.color_at(0.5), [grey, grey, grey, 1.0], &what);
        }
    }
    let ramp = ColorRamp::from([Color::BLACK, Color::WHITE]);
    let default = (GradientColorSpace::Oklab, GradientAlpha::Premultiplied);
    assert_eq!((ramp.color_space(), ramp.alpha()), default);
}

/// A ramp to a colour with no opacity: weighed by its alpha it is not seen, and the ramp fades in
/// its first colour; straight, its colour shows on the way.
#[test]
pub(crate) fn a_transparent_stop_shows_its_color_only_in_straight_alpha() {
    let clear_blue = Color::BLUE.with_alpha(0);
    for space in SPACES {
        let ramp = ColorRamp::from([Color::RED, clear_blue]).in_color_space(space);
        let what = format!("{space:?}");
        assert_color(ramp.color_at(0.5), [1.0, 0.0, 0.0, 0.5], &what);
        assert_eq!(ramp.color_at(1.0), clear_blue, "{what}: at its stop");
        let straight = ramp.in_alpha(GradientAlpha::Straight);
        let opaque = ColorRamp::from([Color::RED, Color::BLUE])
            .in_color_space(space)
            .color_at(0.5);
        let [red, green, blue, _] = opaque.to_rgba_f32_array();
        assert!(blue > 0.3, "{what}: {opaque:?}");
        assert_color(straight.color_at(0.5), [red, green, blue, 0.5], &what);
    }
}

/// What a renderer interpolates blends to what the ramp answers: the middle of two encoded stops
/// is the encoding of the colour half way.
#[test]
pub(crate) fn encoded_stops_blend_to_the_ramps_color() {
    let ends = [Color::rgba(230, 40, 10, 200), Color::rgba(20, 90, 250, 60)];
    for space in SPACES {
        for alpha in ALPHAS {
            let ramp = ColorRamp::from(ends).in_color_space(space).in_alpha(alpha);
            let [from, to] = ends.map(|color| ramp.encoded(color));
            let half = ramp.encoded(ramp.color_at(0.5));
            for channel in 0..4 {
                let middle = f32::midpoint(from[channel], to[channel]);
                assert!(
                    (half[channel] - middle).abs() < 1e-3,
                    "{space:?}, {alpha:?}: {half:?} between {from:?} and {to:?}"
                );
            }
        }
    }
}

/// A blend leaves sRGB no further than its ends do, however it blends: that of two colours in sRGB
/// stays in it, where Oklab's middle of green and blue has less than no red, and that of a colour
/// outside it keeps what lies between. Between opaque colours the alpha weighs nothing.
#[test]
pub(crate) fn a_blend_leaves_srgb_no_further_than_its_ends() {
    let wide = Color::display_p3(0.0, 1.0, 0.0, 1.0);
    let ends = wide.to_rgba_f32_array();
    assert!(ends[0] < -0.4 && ends[1] > 1.0, "outside sRGB: {ends:?}");
    for (from, to) in [(Color::GREEN, Color::BLUE), (wide, Color::BLUE)] {
        let range = [from, to].map(|end| end.to_rgba_f32_array());
        for space in SPACES {
            let ramp = ColorRamp::from([from, to]).in_color_space(space);
            let straight = ramp.clone().in_alpha(GradientAlpha::Straight);
            for step in 0..=16 {
                let at = f64::from(step) / 16.0;
                let what = format!("{space:?} from {from:?} at {at}");
                let color = ramp.color_at(at).to_rgba_f32_array();
                for channel in 0..3 {
                    let low = range[0][channel].min(range[1][channel]).min(0.0);
                    let high = range[0][channel].max(range[1][channel]).max(1.0);
                    assert!((low..=high).contains(&color[channel]), "{what}: {color:?}");
                }
                assert_color(straight.color_at(at), color, &what);
            }
        }
        let middle = ColorRamp::from([from, to]).color_at(0.5);
        assert_eq!(middle.is_extended(), from.is_extended(), "{middle:?}");
    }
}

/// A gradient on its way to another blends as the first up to the middle and as the second from
/// there, and has at each stop of either the blend of both ramps' colours, however they blend.
#[test]
pub(crate) fn a_ramp_on_its_way_to_another_changes_its_space_half_way() {
    let light = ColorRamp::from([Color::BLACK, Color::WHITE])
        .in_color_space(GradientColorSpace::LinearSrgb)
        .in_alpha(GradientAlpha::Straight);
    let encoded = ColorRamp::from([
        (0.0, Color::BLACK),
        (0.5, Color::BLACK),
        (1.0, Color::WHITE),
    ])
    .in_color_space(GradientColorSpace::Srgb);
    let (from, to) = (
        LinearGradient::horizontal(light.clone()),
        LinearGradient::horizontal(encoded.clone()),
    );
    let at = |t: f64| LinearGradient::lerp(&from, &to, t).expect("both are finite");
    assert_eq!(at(0.0).ramp.color_at(0.75), light.color_at(0.75));
    assert_eq!(at(1.0).ramp.color_at(0.75), encoded.color_at(0.75));
    for (t, like) in [
        (0.0, &light),
        (0.49, &light),
        (0.5, &encoded),
        (1.0, &encoded),
    ] {
        let ramp = at(t).ramp;
        assert_eq!(places(&ramp), [0.0, 0.5, 1.0], "at {t}");
        assert_eq!(ramp.color_space(), like.color_space(), "at {t}");
        assert_eq!(ramp.alpha(), like.alpha(), "at {t}");
    }
    // From the grey of half the light to black, a quarter of the way in light and three quarters
    // in encoded channels.
    let grey = |t: f64| at(t).ramp.color_at(0.5);
    assert_color(
        grey(0.25),
        [0.6461, 0.6461, 0.6461, 1.0],
        "3/8 of the light",
    );
    assert_color(
        grey(0.75),
        [0.1838, 0.1838, 0.1838, 1.0],
        "a quarter of 0.7354",
    );
}

/// Two rects whose ramps differ only in how they blend are two paints, and their recordings two
/// drawings: neither is shown for the other from a cache.
#[test]
pub(crate) fn ramps_that_blend_otherwise_are_told_apart() {
    let rect = Rect::from_xywh(0.0, 0.0, 20.0, 10.0);
    let paint = |space, alpha| {
        let ramp = ColorRamp::from([Color::RED, Color::BLUE])
            .in_color_space(space)
            .in_alpha(alpha);
        let (from, to) = (Offset::ZERO, Offset::new(20.0, 0.0));
        let shader = Shader::linear_gradient(from, to, ramp, TileMode::Clamp);
        Paint::fill(Color::WHITE).with_shader(shader)
    };
    let every: Vec<Paint> = SPACES
        .into_iter()
        .flat_map(|space| ALPHAS.map(|alpha| paint(space, alpha)))
        .collect();
    let together = record(|canvas| {
        for paint in every.iter().chain(&every) {
            canvas.draw_rect(rect, paint);
        }
    });
    let paints: Vec<_> = together
        .iter()
        .map(|command| match command.op {
            DrawOp::Rect { paint, .. } => paint,
            other => panic!("a rect was drawn, not {other:?}"),
        })
        .collect();
    let alone: Vec<_> = every
        .iter()
        .map(|paint| record(|canvas| canvas.draw_rect(rect, paint)).fingerprint())
        .collect();
    for a in 0..every.len() {
        assert!(Arc::ptr_eq(paints[a], paints[a + every.len()]), "{a} twice");
        for b in 0..a {
            assert_ne!(every[a], every[b]);
            assert!(!Arc::ptr_eq(paints[a], paints[b]), "{a} and {b}");
            assert_ne!(alone[a], alone[b], "{a} and {b}");
        }
    }
}

/// A ramp is read back as it was written. One stored with no space or alpha blends as a ramp
/// does by itself, one out of order is put in order, and one of no colours is refused.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_stored_ramp_is_read_back() {
    let ramp = ColorRamp::from([(0.1, Color::RED), (0.6, Color::BLUE)])
        .in_color_space(GradientColorSpace::Srgb)
        .in_alpha(GradientAlpha::Straight);
    let stored = serde_json::to_value(&ramp).expect("it is written");
    let read = |stored| serde_json::from_value::<ColorRamp>(stored);
    assert_eq!(read(stored.clone()).expect("it is read"), ramp);

    let mut plain = stored.clone();
    let fields = plain.as_object_mut().expect("a ramp is stored as a map");
    fields.remove("color_space").expect("it was written");
    fields.remove("alpha").expect("it was written");
    let stops = fields["stops"].as_array_mut().expect("a list of stops");
    stops.swap(0, 1);
    let expected = ColorRamp::from([(0.6, Color::BLUE), (0.6, Color::RED)]);
    assert_eq!(read(plain).expect("it is read"), expected);

    let mut empty = stored;
    empty["stops"] = serde_json::json!([]);
    let refused = read(empty).expect_err("a ramp has a colour");
    assert!(
        refused.to_string().contains(&EmptyColorRamp.to_string()),
        "{refused}"
    );
}
