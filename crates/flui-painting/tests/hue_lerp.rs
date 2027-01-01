//! `HslColor` and `HsvColor` interpolate their hue along the shorter arc.

use flui_foundation::geometry::Lerp;
use flui_painting::styling::{HslColor, HsvColor};

fn assert_near(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-4,
        "{what}: {actual} is not {expected}"
    );
}

/// The midpoint of 350° and 10° is 0°, not 180°, in either direction, and
/// from 0° to 270° the hue turns back through 315°.
#[test]
pub(crate) fn the_hue_takes_the_shorter_arc() {
    let hsl = |hue| HslColor::new(hue, 1.0, 0.5, 1.0);
    assert_near(hsl(350.0).lerp_to(&hsl(10.0), 0.5).hue, 0.0, "350 to 10");
    assert_near(hsl(10.0).lerp_to(&hsl(350.0), 0.5).hue, 0.0, "10 to 350");
    assert_near(hsl(0.0).lerp_to(&hsl(270.0), 0.5).hue, 315.0, "0 to 270");
    assert_near(hsl(30.0).lerp_to(&hsl(90.0), 0.25).hue, 45.0, "30 to 90");
    // Away from the midpoint the two directions round the wheel differ.
    assert_near(
        hsl(10.0).lerp_to(&hsl(350.0), 0.25).hue,
        5.0,
        "10 to 350, a quarter",
    );
    assert_near(
        hsl(350.0).lerp_to(&hsl(10.0), 0.25).hue,
        355.0,
        "350 to 10, a quarter",
    );

    let hsv = |hue| HsvColor::new(hue, 1.0, 1.0, 1.0);
    assert_near(
        hsv(350.0).lerp_to(&hsv(10.0), 0.5).hue,
        0.0,
        "hsv 350 to 10",
    );
    assert_near(
        hsv(0.0).lerp_to(&hsv(270.0), 0.5).hue,
        315.0,
        "hsv 0 to 270",
    );
}

/// A grey, black or white end has no hue, so the other end's hue holds for
/// the whole way and only the other channels move; between two such ends the
/// stored hues interpolate as usual.
#[test]
pub(crate) fn a_colourless_end_takes_the_other_ends_hue() {
    let blue = HslColor::new(240.0, 1.0, 0.5, 1.0);
    for (name, colourless) in [
        ("grey", HslColor::new(0.0, 0.0, 0.5, 1.0)),
        ("black", HslColor::new(0.0, 1.0, 0.0, 1.0)),
        ("white", HslColor::new(0.0, 1.0, 1.0, 1.0)),
    ] {
        let mid = colourless.lerp_to(&blue, 0.5);
        assert_near(mid.hue, 240.0, name);
        let back = blue.lerp_to(&colourless, 0.5);
        assert_near(back.hue, 240.0, name);
    }
    let grey_to_blue = HslColor::new(0.0, 0.0, 0.5, 1.0).lerp_to(&blue, 0.5);
    assert_near(grey_to_blue.saturation, 0.5, "grey saturation");

    let blue = HsvColor::new(240.0, 1.0, 1.0, 1.0);
    for (name, colourless) in [
        ("hsv grey", HsvColor::new(0.0, 0.0, 0.5, 1.0)),
        ("hsv black", HsvColor::new(0.0, 1.0, 0.0, 1.0)),
    ] {
        assert_near(colourless.lerp_to(&blue, 0.5).hue, 240.0, name);
        assert_near(blue.lerp_to(&colourless, 0.5).hue, 240.0, name);
    }

    let greys =
        HslColor::new(20.0, 0.0, 0.5, 1.0).lerp_to(&HslColor::new(60.0, 0.0, 0.5, 1.0), 0.5);
    assert_near(greys.hue, 40.0, "two greys");
}

/// Past either end the hue keeps turning and wraps; saturation, lightness,
/// value and alpha stop at 0 and 1.
#[test]
pub(crate) fn overshoot_wraps_the_hue_and_saturates_the_channels() {
    let from = HslColor::new(350.0, 0.2, 0.4, 0.5);
    let to = HslColor::new(10.0, 0.8, 0.6, 1.0);
    let over = from.lerp_to(&to, 1.5);
    assert_near(over.hue, 20.0, "hue past the end");
    assert_near(over.saturation, 1.0, "saturation past the end");
    assert_near(over.lightness, 0.7, "lightness past the end");
    assert_near(over.alpha, 1.0, "alpha past the end");
    let under = from.lerp_to(&to, -1.0);
    assert_near(under.hue, 330.0, "hue before the start");
    assert_near(under.saturation, 0.0, "saturation before the start");
    assert_near(under.lightness, 0.2, "lightness before the start");
    assert_near(under.alpha, 0.0, "alpha before the start");

    let from = HsvColor::new(350.0, 0.2, 0.4, 0.5);
    let to = HsvColor::new(10.0, 0.8, 0.6, 1.0);
    let over = from.lerp_to(&to, 1.5);
    assert_near(over.hue, 20.0, "hsv hue past the end");
    assert_near(over.saturation, 1.0, "hsv saturation past the end");
    assert_near(over.value, 0.7, "hsv value past the end");
    assert_near(
        from.lerp_to(&to, -1.0).alpha,
        0.0,
        "hsv alpha before the start",
    );

    // A hue a hair below 0° rounds to 360.0 in f32 and is published as 0°.
    let red = HslColor::new(0.0, 1.0, 0.5, 1.0);
    let orange = HslColor::new(1.0, 1.0, 0.5, 1.0);
    let hue = red.lerp_to(&orange, -1e-10).hue;
    assert_eq!(hue, 0.0, "hue {hue} just below 0° is published as 0°");
    let hue = HsvColor::new(0.0, 1.0, 1.0, 1.0)
        .lerp_to(&HsvColor::new(1.0, 1.0, 1.0, 1.0), -1e-10)
        .hue;
    assert_eq!(hue, 0.0, "hsv hue {hue} just below 0° is published as 0°");
}

/// `t == 0` and `t == 1` return the ends unchanged, and a NaN `t` the start.
#[test]
pub(crate) fn the_ends_are_exact_and_nan_keeps_the_start() {
    let from = HslColor::new(123.4, 0.3, 0.6, 0.7);
    let to = HslColor::new(301.2, 0.9, 0.1, 0.2);
    assert_eq!(from.lerp_to(&to, 0.0), from);
    assert_eq!(from.lerp_to(&to, 1.0), to);
    assert_eq!(from.lerp_to(&to, f64::NAN), from);

    let from = HsvColor::new(123.4, 0.3, 0.6, 0.7);
    let to = HsvColor::new(301.2, 0.9, 0.1, 0.2);
    assert_eq!(from.lerp_to(&to, 0.0), from);
    assert_eq!(from.lerp_to(&to, 1.0), to);
    assert_eq!(from.lerp_to(&to, f64::NAN), from);
}

/// At the ends a colourless colour keeps its own stored hue: the other end's
/// hue stands in only between them.
#[test]
pub(crate) fn a_colourless_end_is_returned_as_stored() {
    let blue = HslColor::new(240.0, 1.0, 0.5, 1.0);
    for colourless in [
        HslColor::new(17.0, 0.0, 0.5, 1.0),
        HslColor::new(17.0, 1.0, 0.0, 1.0),
        HslColor::new(17.0, 1.0, 1.0, 1.0),
    ] {
        assert_eq!(blue.lerp_to(&colourless, 1.0), colourless);
        assert_eq!(colourless.lerp_to(&blue, 0.0), colourless);
    }

    let blue = HsvColor::new(240.0, 1.0, 1.0, 1.0);
    for colourless in [
        HsvColor::new(17.0, 0.0, 0.5, 1.0),
        HsvColor::new(17.0, 1.0, 0.0, 1.0),
    ] {
        assert_eq!(blue.lerp_to(&colourless, 1.0), colourless);
        assert_eq!(colourless.lerp_to(&blue, 0.0), colourless);
    }
}

/// A hue stored several turns outside `0..360` (the fields are public) still
/// takes the shorter arc, and a half turn goes up the wheel from either end.
#[test]
pub(crate) fn turns_and_half_turns_keep_the_shorter_arc() {
    let far = HslColor {
        hue: -720.0,
        saturation: 1.0,
        lightness: 0.5,
        alpha: 1.0,
    };
    let near = HslColor::new(10.0, 1.0, 0.5, 1.0);
    assert_near(far.lerp_to(&near, 0.5).hue, 5.0, "-720 to 10");
    assert_near(near.lerp_to(&far, 0.5).hue, 5.0, "10 to -720");

    let hsl = |hue| HslColor::new(hue, 1.0, 0.5, 1.0);
    assert_near(hsl(0.0).lerp_to(&hsl(180.0), 0.5).hue, 90.0, "0 to 180");
    assert_near(hsl(180.0).lerp_to(&hsl(0.0), 0.5).hue, 270.0, "180 to 0");
    let hsv = |hue| HsvColor::new(hue, 1.0, 1.0, 1.0);
    assert_near(hsv(0.0).lerp_to(&hsv(180.0), 0.5).hue, 90.0, "hsv 0 to 180");
}

/// Past the ends a colourless end still holds the other end's hue, and every
/// unit channel of both types stops at 0 and at 1.
#[test]
pub(crate) fn overshoot_holds_a_borrowed_hue_and_clamps_every_channel() {
    let grey = HslColor::new(0.0, 0.0, 0.5, 1.0);
    let blue = HslColor::new(240.0, 1.0, 0.5, 1.0);
    assert_near(grey.lerp_to(&blue, 1.5).hue, 240.0, "grey past the end");
    assert_near(
        grey.lerp_to(&blue, -0.5).hue,
        240.0,
        "grey before the start",
    );

    let from = HslColor::new(100.0, 0.5, 0.2, 0.5);
    let to = HslColor::new(120.0, 0.5, 0.8, 0.5);
    assert_near(from.lerp_to(&to, 2.0).lightness, 1.0, "lightness above 1");
    assert_near(from.lerp_to(&to, -1.0).lightness, 0.0, "lightness below 0");

    let from = HsvColor::new(100.0, 0.2, 0.2, 0.2);
    let to = HsvColor::new(120.0, 0.8, 0.8, 0.8);
    let over = from.lerp_to(&to, 2.0);
    let under = from.lerp_to(&to, -1.0);
    for (name, value, expected) in [
        ("hsv saturation above 1", over.saturation, 1.0),
        ("hsv value above 1", over.value, 1.0),
        ("hsv alpha above 1", over.alpha, 1.0),
        ("hsv saturation below 0", under.saturation, 0.0),
        ("hsv value below 0", under.value, 0.0),
        ("hsv alpha below 0", under.alpha, 0.0),
    ] {
        assert_near(value, expected, name);
    }
}
