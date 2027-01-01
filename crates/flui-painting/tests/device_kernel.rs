//! What a filter's sigmas and radius come to on the device (ADR-0447 §5).

use flui_foundation::geometry::Matrix4;
use flui_painting::paint::{FilterLength, ImageFilter};
use proptest::prelude::*;

/// The map of the plane that takes a step `(1, 0)` to `x` and `(0, 1)` to `y`.
fn plane(x: [f64; 2], y: [f64; 2]) -> Matrix4 {
    Matrix4::new(
        x[0], x[1], 0.0, 0.0, //
        y[0], y[1], 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        7.0, -3.0, 0.0, 1.0,
    )
}

fn turned(degrees: f64, scale: [f64; 2]) -> Matrix4 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    plane(
        [cos * scale[0], sin * scale[0]],
        [-sin * scale[1], cos * scale[1]],
    )
}

#[track_caller]
fn assert_close(found: [f64; 2], expected: [f64; 2]) {
    for (found, expected) in found.into_iter().zip(expected) {
        assert!(
            (found - expected).abs() <= 1e-9 * expected.max(1.0),
            "{found} is not {expected}"
        );
    }
}

/// Each device axis has its own scale: a map that keeps the axes or turns them by quarters draws the
/// stated kernel, and so does any turn of an even one under an even scale. Of any other the kernel is
/// the one the box around it holds.
#[test]
pub(crate) fn a_kernel_is_mapped_axis_by_axis() {
    let root_half = 0.5_f64.sqrt();
    // The map, then for a sigma of 4 along both axes, for (4, 1) and for a radius of 4 the lengths
    // and whether they are the stated kernel's.
    type Expected = ([f64; 2], bool);
    let table: [(&str, Matrix4, Expected, Expected, Expected); 9] = [
        (
            "as it is",
            Matrix4::IDENTITY,
            ([4.0, 4.0], true),
            ([4.0, 1.0], true),
            ([4.0, 4.0], true),
        ),
        (
            "an even scale",
            turned(0.0, [2.0, 2.0]),
            ([8.0, 8.0], true),
            ([8.0, 2.0], true),
            ([8.0, 8.0], true),
        ),
        (
            "an uneven scale",
            turned(0.0, [3.0, 1.0]),
            ([12.0, 4.0], true),
            ([12.0, 1.0], true),
            ([12.0, 4.0], true),
        ),
        (
            "mirrored",
            turned(0.0, [-3.0, 1.0]),
            ([12.0, 4.0], true),
            ([12.0, 1.0], true),
            ([12.0, 4.0], true),
        ),
        (
            "a quarter turn of an uneven scale",
            turned(90.0, [3.0, 1.0]),
            ([4.0, 12.0], true),
            ([1.0, 12.0], true),
            ([4.0, 12.0], true),
        ),
        (
            "an eighth of a turn",
            turned(45.0, [2.0, 2.0]),
            ([8.0, 8.0], true),
            ([34.0_f64.sqrt(), 34.0_f64.sqrt()], false),
            ([16.0 * root_half, 16.0 * root_half], false),
        ),
        (
            "a shear",
            plane([1.0, 0.0], [0.75, 1.0]),
            ([5.0, 4.0], false),
            ([(16.0 + 0.5625_f64).sqrt(), 1.0], false),
            ([7.0, 4.0], false),
        ),
        (
            "an eighth of a turn of an uneven scale",
            turned(45.0, [3.0, 1.0]),
            ([80.0_f64.sqrt(), 80.0_f64.sqrt()], false),
            ([72.5_f64.sqrt(), 72.5_f64.sqrt()], false),
            ([16.0 * root_half, 16.0 * root_half], false),
        ),
        (
            "flat",
            plane([1.0, 0.0], [0.0, 0.0]),
            ([4.0, 0.0], true),
            ([4.0, 0.0], true),
            ([4.0, 0.0], true),
        ),
    ];
    let [four, one] = [4.0, 1.0].map(FilterLength::new);
    for (name, map, even, of_two, radius) in table {
        for (kernel, (lengths, is_exact)) in [
            (ImageFilter::device_sigma([four; 2], &map), even),
            (ImageFilter::device_sigma([four, one], &map), of_two),
            (ImageFilter::device_radius(four, &map), radius),
        ] {
            assert_close(kernel.lengths(), lengths);
            assert_eq!(kernel.is_exact(), is_exact, "{name}: {kernel:?}");
        }
    }
}

/// A turn or a shear that is there however small beside the scale is not rounding, and rounding is not
/// a turn, whichever of the two sigmas is the wide one.
#[test]
pub(crate) fn a_kernel_is_exact_up_to_rounding() {
    let [wide, narrow] = [100.0, 0.01].map(FilterLength::new);
    for quarter in 0..8 {
        let map = turned(90.0 * f64::from(quarter), [1.5, 1.5]);
        for sigma in [[wide, narrow], [narrow, wide], [wide; 2], [narrow; 2]] {
            let kernel = ImageFilter::device_sigma(sigma, &map);
            assert!(kernel.is_exact(), "{quarter} quarters: {kernel:?}");
        }
        assert!(
            ImageFilter::device_radius(wide, &map).is_exact(),
            "{quarter}"
        );
    }
    let leaning = turned(0.01, [1.5, 1.5]);
    assert!(!ImageFilter::device_sigma([wide, narrow], &leaning).is_exact());
    assert!(!ImageFilter::device_radius(wide, &leaning).is_exact());
    // The shear of the narrow axis stands beside a scale of the other a thousand times as large.
    let sheared = plane([1000.0, 0.0], [1e-6, 1.0]);
    assert!(!ImageFilter::device_radius(wide, &sheared).is_exact());
    assert!(!ImageFilter::device_sigma([wide; 2], &sheared).is_exact());
    // Both steps along one device axis leave a segment, which is its own box.
    let flat = plane([2.0, 0.0], [1.5, 0.0]);
    let kernel = ImageFilter::device_radius(wide, &flat);
    assert_eq!((kernel.lengths(), kernel.is_exact()), ([350.0, 0.0], true));

    let nothing = [FilterLength::ZERO; 2];
    let none = ImageFilter::device_sigma(nothing, &leaning);
    assert_eq!((none.lengths(), none.is_exact()), ([0.0; 2], true));
    let none = ImageFilter::device_radius(FilterLength::ZERO, &leaning);
    assert_eq!((none.lengths(), none.is_exact()), ([0.0; 2], true));

    // A length no `f64` holds is infinite, and never NaN.
    let largest = FilterLength::new(f64::MAX);
    let magnified = turned(45.0, [4.0, 4.0]);
    for kernel in [
        ImageFilter::device_sigma([largest; 2], &magnified),
        ImageFilter::device_radius(largest, &magnified),
    ] {
        assert_eq!(kernel.lengths(), [f64::INFINITY; 2]);
    }
    // And no length is none under a map past an `f64` too.
    let boundless = plane([f64::INFINITY, 0.0], [0.0, f64::INFINITY]);
    for kernel in [
        ImageFilter::device_sigma(nothing, &boundless),
        ImageFilter::device_radius(FilterLength::ZERO, &boundless),
    ] {
        assert_eq!((kernel.lengths(), kernel.is_exact()), ([0.0; 2], true));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// The contour of the stated blur and the box of the stated morphology touch the box of the drawn
    /// kernel along each device axis and lie inside it, and a blur's box lies inside the one around
    /// its mapped sigmas, which is the morphology's of those.
    fn the_box_holds(
        x in [-4.0..4.0_f64, -4.0..4.0_f64],
        y in [-4.0..4.0_f64, -4.0..4.0_f64],
        sigma in [0.0..64.0_f64, 0.0..64.0_f64],
    ) {
        let map = plane(x, y);
        let drawn = ImageFilter::device_sigma(sigma.map(FilterLength::new), &map).lengths();
        let square = ImageFilter::device_radius(FilterLength::new(sigma[0]), &map).lengths();
        for axis in [0, 1] {
            const STEPS: u32 = 720;
            let farthest = (0..STEPS)
                .map(|step| {
                    let (sin, cos) = (f64::from(step) / f64::from(STEPS) * std::f64::consts::TAU).sin_cos();
                    x[axis] * sigma[0] * cos + y[axis] * sigma[1] * sin
                })
                .fold(0.0, f64::max);
            let rounding = 1e-9 * (1.0 + drawn[axis]);
            prop_assert!(farthest <= drawn[axis] + rounding, "{farthest} past {drawn:?}");
            prop_assert!(farthest >= drawn[axis] * 0.9999 - rounding, "{farthest} short of {drawn:?}");
            let side = x[axis].abs() * sigma[0] + y[axis].abs() * sigma[1];
            prop_assert!(drawn[axis] <= side + rounding, "{drawn:?} past the sigmas' box");

            let corners = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];
            let farthest = corners
                .map(|(across, down)| sigma[0] * (x[axis] * across + y[axis] * down))
                .into_iter()
                .fold(0.0, f64::max);
            prop_assert!((farthest - square[axis]).abs() <= rounding + 1e-9 * farthest);
        }
    }
}

#[test]
pub(crate) fn the_drawn_kernel_bounds_the_stated_one() {
    the_box_holds();
}
