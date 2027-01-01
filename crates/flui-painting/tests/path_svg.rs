//! SVG path data read into a [`Path`] and written from one.

use std::f64::consts::PI;

use flui_foundation::geometry::{Matrix4, Point, RRect, Rect, Size};
use flui_painting::paint::{Path, PathCommand, SvgPathError};

use PathCommand::{Close, CubicTo, LineTo, MoveTo, QuadraticTo};

fn read(data: &str) -> Path {
    Path::try_from_svg(data).unwrap_or_else(|error| panic!("{data}: {error}"))
}

const fn at(x: f64, y: f64) -> Point<f64> {
    Point::new(x, y)
}

fn distance(one: Point<f64>, other: Point<f64>) -> f64 {
    (one.x - other.x).hypot(one.y - other.y)
}

/// Points along `path`, a hundredth of its length apart.
fn along(path: &Path) -> Vec<Point<f64>> {
    let measure = path.measure();
    let length = measure.total_length();
    (0..=100)
        .filter_map(|step| measure.position_and_tangent_at(length * f64::from(step) / 100.0))
        .map(|(point, _)| point)
        .collect()
}

/// Each command, absolute and relative, written out and in the short forms icon sets use, reads
/// as the segment it draws.
#[test]
pub(crate) fn each_command_reads_as_its_segment() {
    let rows: &[(&str, &[PathCommand])] = &[
        ("", &[]),
        ("  \n\t", &[]),
        ("M1 2", &[MoveTo(at(1.0, 2.0))]),
        ("M1 2L3 4", &[MoveTo(at(1.0, 2.0)), LineTo(at(3.0, 4.0))]),
        // More pairs after a move are lines, relative after a relative one.
        (
            "m1 2 3 4 5 6",
            &[
                MoveTo(at(1.0, 2.0)),
                LineTo(at(4.0, 6.0)),
                LineTo(at(9.0, 12.0)),
            ],
        ),
        (
            "M1,2 H5 v-3 h1 V9",
            &[
                MoveTo(at(1.0, 2.0)),
                LineTo(at(5.0, 2.0)),
                LineTo(at(5.0, -1.0)),
                LineTo(at(6.0, -1.0)),
                LineTo(at(6.0, 9.0)),
            ],
        ),
        // Numbers with nothing between them, and in powers of ten.
        (
            "M.5.25-1-1.5+2e1 1E-1",
            &[
                MoveTo(at(0.5, 0.25)),
                LineTo(at(-1.0, -1.5)),
                LineTo(at(20.0, 0.1)),
            ],
        ),
        (
            "M1 1c1 0 2 1 2 2C0 0 1 0 9 9",
            &[
                MoveTo(at(1.0, 1.0)),
                CubicTo(at(2.0, 1.0), at(3.0, 2.0), at(3.0, 3.0)),
                CubicTo(at(0.0, 0.0), at(1.0, 0.0), at(9.0, 9.0)),
            ],
        ),
        (
            "M1 1q1 0 2 2Q0 0 9 9",
            &[
                MoveTo(at(1.0, 1.0)),
                QuadraticTo(at(2.0, 1.0), at(3.0, 3.0)),
                QuadraticTo(at(0.0, 0.0), at(9.0, 9.0)),
            ],
        ),
    ];
    for (data, expected) in rows {
        let read: Vec<PathCommand> = read(data).commands().collect();
        assert_eq!(&read[..], *expected, "{data}");
    }
}

/// A smooth curve goes on from the control point of a curve of its own kind alone, and leaves
/// the current point straight after anything else.
#[test]
pub(crate) fn a_smooth_curve_reflects_a_curve_of_its_own_kind() {
    let cubic = |first| CubicTo(first, at(8.0, 4.0), at(9.0, 5.0));
    let rows: &[(&str, PathCommand)] = &[
        ("M0 0C1 1 3 3 4 1S8 4 9 5", cubic(at(5.0, -1.0))),
        ("M0 0S3 3 4 1S8 4 9 5", cubic(at(5.0, -1.0))),
        ("M0 0C1 1 3 3 4 1s4 3 5 4", cubic(at(5.0, -1.0))),
        ("M0 0L4 1S8 4 9 5", cubic(at(4.0, 1.0))),
        ("M0 0Q3 3 4 1S8 4 9 5", cubic(at(4.0, 1.0))),
        ("M0 0A2 2 0 0 1 4 1S8 4 9 5", cubic(at(4.0, 1.0))),
        ("M4 1C1 1 3 3 9 9ZS8 4 9 5", cubic(at(4.0, 1.0))),
        ("M0 0Q3 3 4 1T9 5", QuadraticTo(at(5.0, -1.0), at(9.0, 5.0))),
        // Each of a run reflects the control point the one before it was given.
        (
            "M0 0Q3 3 4 1T6 1T9 5",
            QuadraticTo(at(7.0, 3.0), at(9.0, 5.0)),
        ),
        ("M0 0L4 1t5 4", QuadraticTo(at(4.0, 1.0), at(9.0, 5.0))),
        (
            "M0 0C1 1 3 3 4 1T9 5",
            QuadraticTo(at(4.0, 1.0), at(9.0, 5.0)),
        ),
    ];
    for (data, expected) in rows {
        let last = read(data).commands().last();
        assert_eq!(last, Some(*expected), "{data}");
    }
}

/// What follows a close begins where its contour began, and a relative move after it counts from
/// there.
#[test]
pub(crate) fn a_close_returns_to_the_start_of_its_contour() {
    let triangle = [
        MoveTo(at(1.0, 1.0)),
        LineTo(at(5.0, 1.0)),
        LineTo(at(5.0, 5.0)),
        Close,
    ];
    let rows: &[(&str, &[PathCommand])] = &[
        ("M1 1h4v4z", &[]),
        ("M1 1h4v4zZ", &[]),
        (
            "M1 1h4v4zl2 3",
            &[MoveTo(at(1.0, 1.0)), LineTo(at(3.0, 4.0))],
        ),
        ("M1 1h4v4zm2 3", &[MoveTo(at(3.0, 4.0))]),
        (
            "M1 1h4v4zZh1z",
            &[MoveTo(at(1.0, 1.0)), LineTo(at(2.0, 1.0)), Close],
        ),
    ];
    for (data, after) in rows {
        let read: Vec<PathCommand> = read(data).commands().collect();
        let (first, rest) = read.split_at(triangle.len());
        assert_eq!(first, triangle, "{data}");
        assert_eq!(rest, *after, "{data}");
    }
}

/// The flags choose one of the four arcs two points and a radius allow; each ends exactly where
/// the data says, and strays from the circle by no more than three parts in ten thousand.
#[test]
pub(crate) fn an_arc_is_the_one_its_flags_choose() {
    // Radius 5 through (0, 0) and (6, 0): centres (3, 4) and (3, -4).
    let short = 10.0 * (0.6_f64).asin();
    let long = 10.0 * PI - short;
    for (flags, centre, middle, length) in [
        ("0 0", at(3.0, -4.0), at(3.0, 1.0), short),
        ("0 1", at(3.0, 4.0), at(3.0, -1.0), short),
        ("1 0", at(3.0, 4.0), at(3.0, 9.0), long),
        ("1 1", at(3.0, -4.0), at(3.0, -9.0), long),
        // Flags are one digit and need nothing after them.
        ("11", at(3.0, -4.0), at(3.0, -9.0), long),
    ] {
        for data in [
            format!("M0 0A5 5 0 {flags} 6 0"),
            format!("M0 0a-5,5,90,{flags},6,0"),
        ] {
            let arc = read(&data);
            let points = along(&arc);
            assert!((arc.length() - length).abs() < 0.01, "{data}");
            assert!(
                distance(points[50], middle) < 0.01,
                "{data}: {:?}",
                points[50]
            );
            for point in &points {
                let off = (distance(*point, centre) - 5.0).abs();
                assert!(off <= 5.0 * 3e-4, "{data}: {point:?} is {off} off");
            }
            let end = arc.commands().last();
            assert!(
                matches!(end, Some(CubicTo(_, _, end)) if end == at(6.0, 0.0)),
                "{data}: {end:?}"
            );
        }
    }
    // A quarter turn is one curve, at any size.
    for data in ["M0 0a.5.5 0 01.5.5", "M0 0a500 500 0 01500 500"] {
        assert_eq!(read(data).commands().len(), 2, "{data}");
    }
}

/// An ellipse turned about is the circle of radius one, scaled and then turned.
#[test]
pub(crate) fn an_arc_follows_its_ellipse_as_it_is_turned() {
    let place = Matrix4::rotation_z(0.5) * Matrix4::scaling(10.0, 4.0, 1.0);
    for flags in ["0 0", "0 1", "1 0", "1 1"] {
        let circle = read(&format!("M0 0A1 1 0 {flags} 1.2 .4"));
        let (x, y) = place.transform_point(1.2, 0.4);
        let turned = read(&format!(
            "M0 0A10 4 {} {flags} {x} {y}",
            (0.5_f64).to_degrees()
        ));
        let expected = circle.transform(&place).expect("a finite map");
        for (one, other) in turned.commands().zip(expected.commands()) {
            let points = |command| match command {
                CubicTo(first, second, end) => vec![first, second, end],
                _ => Vec::new(),
            };
            for (one, other) in points(one).into_iter().zip(points(other)) {
                assert!(distance(one, other) < 1e-9, "{flags}: {one:?}, {other:?}");
            }
        }
        assert_eq!(
            turned.commands().len(),
            expected.commands().len(),
            "{flags}"
        );
        assert!(turned.commands().len() > 1, "{flags}");
    }
}

/// An arc whose radii do not reach is scaled up until they do, one with a radius of zero is a
/// line, one between equal ends is nothing, and one whose ends all but meet is the whole circle.
#[test]
pub(crate) fn an_arc_its_radii_do_not_fit_is_still_drawn() {
    let half = read("M0 0A1 1 0 0 1 6 0");
    assert!((half.length() - 3.0 * PI).abs() < 0.01, "{}", half.length());
    assert!(distance(along(&half)[50], at(3.0, -3.0)) < 0.01);
    // By how much they fall short is no matter.
    for short in ["1e-9", "1e-320"] {
        let far = read(&format!("M0 0A{short} {short} 0 0 1 6 0")).length();
        assert!((far - 3.0 * PI).abs() < 0.01, "{short}: {far}");
    }

    let line = [MoveTo(at(0.0, 0.0)), LineTo(at(6.0, 1.0))];
    for data in [
        "M0 0A0 5 0 0 1 6 1",
        "M0 0A5 0 0 1 1 6 1",
        "M0 0A0 0 0 1 0 6 1",
    ] {
        let read: Vec<PathCommand> = read(data).commands().collect();
        assert_eq!(read, line, "{data}");
    }
    let nothing: Vec<PathCommand> = read("M6 1A5 5 0 1 1 6 1L0 0").commands().collect();
    assert_eq!(nothing, [MoveTo(at(6.0, 1.0)), LineTo(at(0.0, 0.0))]);

    for gap in ["1e-3 0", "1e-9 0", "1e-30 0", "1e-300 0", "5e-324 5e-324"] {
        let whole = read(&format!("M0 0a5 5 0 1 1 {gap}"));
        let length = whole.length();
        assert!((length - 10.0 * PI).abs() < 0.02, "{gap}: {length}");
    }
}

/// An ellipse is turned by whole half turns for nothing, and by a quarter exactly: a flat one shows a
/// lean of its long axis far past its width.
#[test]
pub(crate) fn an_arc_is_turned_by_what_is_left_of_its_half_turns() {
    let turned = |degrees: &str| read(&format!("M0 0A50 20 {degrees} 0 1 30 40"));
    for (degrees, left) in [
        ("1e17", "100"),
        ("-260", "100"),
        ("540", "0"),
        ("-90", "90"),
    ] {
        assert_eq!(turned(degrees), turned(left), "{degrees}");
    }
    for (degrees, end) in [("90", "0 6"), ("-270", "0 6"), ("180", "6 0")] {
        let flat = read(&format!("M0 0A1 1e-20 {degrees} 1 0 {end}"));
        let size = flat.compute_bounds().size();
        assert!(size.width.max(size.height) < 6.01, "{degrees}: {size:?}");
        assert!(size.width.min(size.height) < 1e-15, "{degrees}: {size:?}");
    }
}

/// Half a circle is two curves whichever way it points: a rounding does not add a third.
#[test]
pub(crate) fn a_half_circle_is_two_curves_in_every_direction() {
    for turn in 0..100_u8 {
        let (y, x) = f64::from(turn).sin_cos();
        let (x, y) = (6.0 * x, 6.0 * y);
        // The radius of the first is scaled up, the one of the second is half the chord.
        for radius in [1.0, x.hypot(y) / 2.0] {
            for flags in ["0 0", "0 1", "1 0", "1 1"] {
                let arc = read(&format!("M1 2a{radius} {radius} 0 {flags} {x} {y}"));
                assert_eq!(arc.commands().len(), 3, "{radius} {flags} {x} {y}");
            }
        }
    }
}

/// An arc that is all but straight is laid along its chord however far off its centre is.
#[test]
pub(crate) fn an_all_but_straight_arc_stays_on_its_chord() {
    for radius in ["1e9", "1e13", "3e17", "1e18", "1e100", "1e308"] {
        for sweep in [0, 1] {
            let arc = read(&format!("M7 5a{radius} {radius} 0 0 {sweep} 60 80"));
            let curves: Vec<PathCommand> = arc.commands().skip(1).collect();
            let [CubicTo(first, second, end)] = curves[..] else {
                panic!("{radius}: {curves:?}");
            };
            // It passes from the chord by an eighth of its square over the radius, 1.25e-6
            // at the least of these.
            for (point, third) in [(first, 1.0), (second, 2.0), (end, 3.0)] {
                let on = at(7.0 + 20.0 * third, 5.0 + 80.0 / 3.0 * third);
                assert!(
                    distance(point, on) < 2e-6,
                    "{radius} {sweep}: {point:?}, {on:?}"
                );
            }
        }
    }
}

/// Data written in very large or very small numbers draws an arc in as many curves as any other,
/// a line where one radius is nothing beside the other, or is refused; never a path with a
/// coordinate that is not a number.
#[test]
pub(crate) fn extreme_numbers_give_a_finite_path_or_an_error() {
    let sizes = [
        "0", "5e-324", "1e-322", "1e-320", "1e-200", "1e-160", "1", "1e160", "1e200", "1e308",
    ];
    for (radius, other) in sizes
        .iter()
        .flat_map(|radius| sizes.map(|other| (radius, other)))
    {
        let [long, short] = {
            let [a, b] = [radius, &other].map(|size| size.parse::<f64>().expect("a number"));
            [a.max(b), a.min(b)]
        };
        let flat = long == 0.0 || short / long == 0.0;
        // An ellipse this much longer than wide, or this large, may reach past what an `f64` holds
        // once it is scaled up to its ends.
        let reaches = long <= 1e200 && (long == 0.0 || short / long > 1e-100);
        for start in ["M0 0", "M1 0"] {
            for end in sizes {
                for flags in ["0 0", "1 1"] {
                    let data = format!("{start}A{radius} {other} 20 {flags} {end} {end}");
                    let path = match Path::try_from_svg(&data) {
                        Ok(path) => path,
                        Err(error) => {
                            assert_eq!(error, SvgPathError::OutOfRange, "{data}");
                            assert!(!reaches || end == "1e308", "{data} is refused");
                            continue;
                        }
                    };
                    assert!(path.to_svg().is_some(), "{data}");
                    let drawn: Vec<PathCommand> = path.commands().skip(1).collect();
                    let as_asked = match drawn[..] {
                        [] => start == "M0 0" && end == "0",
                        [LineTo(_)] => flat,
                        _ => !flat && drawn.len() <= 4 && drawn.iter().all(is_cubic),
                    };
                    assert!(as_asked, "{data}: {drawn:?}");
                }
            }
        }
    }
    let past = Path::try_from_svg("M1e308 0h1e308");
    assert_eq!(past, Err(SvgPathError::OutOfRange));
}

fn is_cubic(command: &PathCommand) -> bool {
    matches!(command, CubicTo(..))
}

/// Data that does not read is refused, where SVG draws what comes before the fault.
#[test]
pub(crate) fn malformed_data_is_refused() {
    for data in [
        "L1 1",
        "1 1",
        "M",
        "M1",
        "M1 1L2",
        "M1 1 2",
        "M1 1K2 2",
        "M1 1L2 2 garbage",
        "M1 1z2 2",
        "M1 1L2,,2",
        "M0 0A5 5 0 2 1 6 0",
        "M0 0L1e 2",
        "M0 0LNaN 2",
        "M0 0L1e999 2",
        "M0 0L\u{661} 2",
    ] {
        let read = Path::try_from_svg(data);
        assert!(
            matches!(read, Err(SvgPathError::Malformed { .. })),
            "{data}: {read:?}"
        );
    }
    let error = Path::try_from_svg("M1 1K2 2").expect_err("no such command");
    assert_eq!(
        error.to_string(),
        "SVG path data is malformed: unexpected data at position 5"
    );
}

/// What a path is written as reads back as the same curves, to the last bit.
#[test]
pub(crate) fn a_path_reads_back_as_it_was_written() {
    let bounds = Rect::from_origin_size(Point::new(0.1, -0.7), Size::new(1.0 / 3.0, 70.0));
    let mut open = Path::new();
    open.move_to(at(f64::MAX, f64::MIN_POSITIVE));
    open.line_to(at(-1e-300, 5e-324));
    open.quadratic_bezier_to(at(1e16, -1e15), at(-0.0, 1e-5));
    open.cubic_to(at(0.1, 0.2), at(0.3, 9.999e-6), at(123_456.789, 1e21));
    let paths = [
        ("nothing", Path::new()),
        ("an open contour", open),
        ("an oval", Path::oval(bounds)),
        (
            "a rounded rectangle",
            Path::from_rrect(RRect::from_rect_circular(bounds, 0.1)),
        ),
        ("two contours", read("M0 0h1v1zM5 5l.1.2")),
    ];
    for (name, path) in paths {
        let data = path.to_svg().expect("a finite path");
        let back = read(&data);
        let bits = |path: &Path| -> Vec<u64> {
            let points = path.commands().flat_map(|command| match command {
                MoveTo(p) | LineTo(p) => vec![p],
                QuadraticTo(c, p) => vec![c, p],
                CubicTo(c1, c2, p) => vec![c1, c2, p],
                Close => vec![],
            });
            points
                // A negative zero is written as zero.
                .flat_map(|p| [p.x, p.y].map(|value| (value + 0.0).to_bits()))
                .collect()
        };
        assert!(back.commands().eq(path.commands()), "{name}: {data}");
        assert_eq!(bits(&back), bits(&path), "{name}: {data}");
        // A cubic is at most six numbers of 24 characters, and what parts them.
        assert!(data.len() <= 150 * path.commands().len(), "{name}: {data}");
    }
    assert_eq!(
        read("M4 12l5 5L20 6z").to_svg().as_deref(),
        Some("M4 12L9 17L20 6Z")
    );

    let mut below = Path::new();
    below.move_to(at(-0.0, 0.0));
    assert_eq!(below.to_svg().as_deref(), Some("M0 0"));

    let mut holey = Path::new();
    holey.move_to(at(f64::NAN, 0.0));
    assert_eq!(holey.to_svg(), None, "SVG has no number for it");
}
