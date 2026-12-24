//! The radii a rounded shape is drawn with (`RRect::normalized`, `RSuperellipse::normalized`): a
//! corner square on one axis is square on both and takes no room, and the others fit their edges;
//! and whether it is finite at all (`is_finite`).

use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};

/// The four radii each shape is drawn with, top left first and clockwise.
fn drawn(rect: Rect<f64>, corners: [Radius<f64>; 4]) -> [[Radius<f64>; 4]; 2] {
    let [top_left, top_right, bottom_right, bottom_left] = corners;
    let rounded =
        RRect::from_rect_and_corners(rect, top_left, top_right, bottom_right, bottom_left)
            .normalized();
    let superellipse =
        RSuperellipse::from_rect_and_corners(rect, top_left, top_right, bottom_right, bottom_left)
            .normalized();
    [
        [
            rounded.top_left,
            rounded.top_right,
            rounded.bottom_right,
            rounded.bottom_left,
        ],
        [
            superellipse.tl_radius(),
            superellipse.tr_radius(),
            superellipse.br_radius(),
            superellipse.bl_radius(),
        ],
    ]
}

fn a_corner_square_on_one_axis_takes_no_room() {
    let rect = Rect::from_xywh(10.0, 10.0, 200.0, 20.0);
    let pill = Radius::circular(10.0);
    // Each square corner names a radius along one side longer than the side.
    for square in [
        Radius::elliptical(500.0, 0.0),
        Radius::elliptical(0.0, 500.0),
        Radius::elliptical(500.0, -4.0),
        Radius::elliptical(-4.0, 500.0),
        Radius::elliptical(f64::INFINITY, 0.0),
        Radius::elliptical(f64::NAN, 0.0),
    ] {
        for at in 0..4 {
            let mut corners = [pill; 4];
            corners[at] = square;
            let mut expected = [pill; 4];
            expected[at] = Radius::ZERO;
            for shape in drawn(rect, corners) {
                assert_eq!(shape, expected, "{square:?} at corner {at}");
            }
        }
    }
}

fn corners_that_do_not_fit_shrink_by_one_factor_beside_a_square_one() {
    // The bottom right corner is square, so the right side holds the top right one alone. Along the
    // top 60 and 40 share 50, which halves all three.
    let corners = [
        Radius::elliptical(60.0, 8.0),
        Radius::elliptical(40.0, 30.0),
        Radius::elliptical(90.0, 0.0),
        Radius::elliptical(20.0, 6.0),
    ];
    for shape in drawn(Rect::from_xywh(0.0, 0.0, 50.0, 40.0), corners) {
        assert_eq!(
            shape,
            [
                Radius::elliptical(30.0, 4.0),
                Radius::elliptical(20.0, 15.0),
                Radius::ZERO,
                Radius::elliptical(10.0, 3.0),
            ]
        );
    }
}

fn a_radius_that_is_not_a_number_squares_every_corner() {
    let rect = Rect::from_xywh(0.0, 0.0, 50.0, 40.0);
    let corners = [
        Radius::elliptical(f64::NAN, 4.0),
        Radius::circular(4.0),
        Radius::circular(4.0),
        Radius::circular(4.0),
    ];
    for shape in drawn(rect, corners) {
        assert_eq!(shape, [Radius::ZERO; 4]);
    }
}

fn an_infinite_radius_is_no_curve_in_an_infinite_box() {
    let infinite = Radius::circular(f64::INFINITY);
    for (rect, corner, inside) in [
        (
            Rect::from_ltrb(0.0, 0.0, f64::INFINITY, f64::INFINITY),
            infinite,
            Point::new(10.0, 10.0),
        ),
        (
            Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 40.0),
            Radius::elliptical(f64::INFINITY, 5.0),
            Point::new(10.0, 2.0),
        ),
    ] {
        for shape in drawn(rect, [corner; 4]) {
            assert_eq!(shape, [Radius::ZERO; 4], "{corner:?} in {rect:?}");
        }
        let superellipse =
            RSuperellipse::from_rect_and_corners(rect, corner, corner, corner, corner);
        assert!(superellipse.contains(inside), "{corner:?} in {rect:?}");
    }
}

fn a_rounded_shape_is_finite_when_its_box_and_every_radius_are() {
    // The box's four edges, then the eight radii.
    let finite = [
        10.0, 20.0, 110.0, 60.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0,
    ];
    let shapes = |values: [f64; 12]| {
        let [left, top, right, bottom, radii @ ..] = values;
        let rect = Rect::from_ltrb(left, top, right, bottom);
        let [a, b, c, d] = [0, 2, 4, 6].map(|at| Radius::new(radii[at], radii[at + 1]));
        (
            RRect::from_rect_and_corners(rect, a, b, c, d),
            RSuperellipse::from_rect_and_corners(rect, a, b, c, d),
        )
    };
    let (rounded, superellipse) = shapes(finite);
    assert!(rounded.is_finite() && superellipse.is_finite());
    for at in 0..finite.len() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut values = finite;
            values[at] = value;
            let (rounded, superellipse) = shapes(values);
            assert!(!rounded.is_finite(), "a rounded rect with {value} at {at}");
            assert!(
                !superellipse.is_finite(),
                "a rounded superellipse with {value} at {at}"
            );
        }
    }
}

#[test]
fn drawn_corners() {
    crate::run_table(&[
        (
            "a_corner_square_on_one_axis_takes_no_room",
            a_corner_square_on_one_axis_takes_no_room,
        ),
        (
            "corners_that_do_not_fit_shrink_by_one_factor_beside_a_square_one",
            corners_that_do_not_fit_shrink_by_one_factor_beside_a_square_one,
        ),
        (
            "a_radius_that_is_not_a_number_squares_every_corner",
            a_radius_that_is_not_a_number_squares_every_corner,
        ),
        (
            "an_infinite_radius_is_no_curve_in_an_infinite_box",
            an_infinite_radius_is_no_curve_in_an_infinite_box,
        ),
        (
            "a_rounded_shape_is_finite_when_its_box_and_every_radius_are",
            a_rounded_shape_is_finite_when_its_box_and_every_radius_are,
        ),
    ]);
}
