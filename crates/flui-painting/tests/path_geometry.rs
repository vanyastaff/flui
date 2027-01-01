//! Path geometry: length, trim, transform and lerp, read through the public `Path` API.

use std::f64::consts::{FRAC_PI_2, PI};

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::paint::{Path, PathCommand, PathFillType};

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual}, expected {expected}"
    );
}

/// A 100 x 100 square traced clockwise from the origin (y-down).
fn square() -> Path {
    Path::rectangle(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0))
}

fn commands(path: &Path) -> Vec<PathCommand> {
    path.commands().collect()
}

fn contours(path: &Path) -> usize {
    path.commands()
        .filter(|command| matches!(command, PathCommand::MoveTo(_)))
        .count()
}

fn endpoints(path: &Path) -> (Point<f64>, Point<f64>) {
    let mut first = None;
    let mut last = None;
    for command in path.commands() {
        let point = match command {
            PathCommand::MoveTo(p)
            | PathCommand::LineTo(p)
            | PathCommand::QuadraticTo(_, p)
            | PathCommand::CubicTo(_, _, p) => p,
            PathCommand::Close => continue,
        };
        first.get_or_insert(point);
        last = Some(point);
    }
    (first.expect("a point"), last.expect("a point"))
}

fn triangle(offset: f64) -> Path {
    Path::polygon(&[
        Point::new(offset, 0.0),
        Point::new(offset + 10.0, 0.0),
        Point::new(offset, 10.0),
    ])
}

/// A closed square counts its closing edge; an open polyline does not; a circle is its
/// circumference.
#[test]
pub(crate) fn length_traces_what_a_stroke_draws() {
    close(square().length(), 400.0, 1e-9, "square");
    let mut open = Path::new();
    open.move_to(Point::new(0.0, 0.0));
    open.line_to(Point::new(30.0, 0.0));
    open.line_to(Point::new(30.0, 40.0));
    close(open.length(), 70.0, 1e-9, "open polyline");
    let circle = Path::circle(Point::new(0.0, 0.0), 50.0);
    close(circle.length(), 2.0 * PI * 50.0, 1e-2, "circle");
    close(Path::new().length(), 0.0, 0.0, "empty");

    // Finite but extreme points overflow the measured length: it measures as zero and
    // trims to nothing, never to an infinite length or NaN fractions.
    let mut extreme = Path::new();
    extreme.move_to(Point::new(-f64::MAX, 0.0));
    extreme.line_to(Point::new(f64::MAX, 0.0));
    close(extreme.length(), 0.0, 0.0, "an overflowing length");
    assert!(
        extreme.trim(0.25, 0.75).is_empty(),
        "an overflowing path trims to nothing"
    );

    // A representable length above sqrt(f64::MAX) is kept, and trims like any other.
    let mut long = Path::new();
    long.move_to(Point::new(0.0, 0.0));
    long.line_to(Point::new(1e200, 0.0));
    close(long.length() / 1e200, 1.0, 1e-9, "a 1e200 line");

    // Accuracy: a sharply bent cubic measures within 1e-3 of a 10⁶-segment polyline, which
    // is exact to far better than that.
    let (p0, p1, p2, p3) = (
        Point::new(0.0, 0.0),
        Point::new(300.0, 0.0),
        Point::new(-200.0, 100.0),
        Point::new(100.0, 100.0),
    );
    let mut bent = Path::new();
    bent.move_to(p0);
    bent.cubic_to(p1, p2, p3);
    let at = |param: f64| {
        let rest = 1.0 - param;
        let weights = [
            rest * rest * rest,
            3.0 * rest * rest * param,
            3.0 * rest * param * param,
            param * param * param,
        ];
        let points = [p0, p1, p2, p3];
        (
            weights
                .iter()
                .zip(&points)
                .map(|(w, p)| w * p.x)
                .sum::<f64>(),
            weights
                .iter()
                .zip(&points)
                .map(|(w, p)| w * p.y)
                .sum::<f64>(),
        )
    };
    let steps = 1_000_000;
    let mut polyline = 0.0;
    let mut previous = at(0.0);
    for step in 1..=steps {
        let next = at(f64::from(step) / f64::from(steps));
        polyline += (next.0 - previous.0).hypot(next.1 - previous.1);
        previous = next;
    }
    close(bent.length(), polyline, 1e-3, "a sharply bent cubic");
    close(
        long.trim(0.25, 0.75).length() / 1e200,
        0.5,
        1e-9,
        "its middle half",
    );
    let mut huge_curve = Path::new();
    huge_curve.move_to(Point::new(0.0, 0.0));
    huge_curve.cubic_to(
        Point::new(1e200, 1e200),
        Point::new(2e200, -1e200),
        Point::new(3e200, 0.0),
    );
    let curve_length = huge_curve.length();
    assert!(
        curve_length > 3e200 && curve_length.is_finite(),
        "a huge curve is longer than its chord: {curve_length}"
    );

    // Adjacent large coordinates keep their tiny but representable length.
    let near = f64::from_bits(0x552d_4671_86e6_142d);
    let next = f64::from_bits(0x552d_4671_86e6_142e);
    let mut sliver = Path::new();
    sliver.move_to(Point::new(near, 0.0));
    sliver.line_to(Point::new(next, 0.0));
    close(
        sliver.length() / (next - near),
        1.0,
        1e-6,
        "two adjacent large coordinates",
    );
    assert!(
        !sliver.trim(0.0, 0.5).is_empty(),
        "trimming it keeps a piece"
    );

    // A tiny but representable length survives too.
    let mut speck = Path::new();
    speck.move_to(Point::new(0.0, 0.0));
    speck.line_to(Point::new(1e-200, 0.0));
    close(speck.length() / 1e-200, 1.0, 1e-9, "a 1e-200 line");
    assert!(
        !speck.trim(0.0, 0.5).is_empty(),
        "trimming the tiny line keeps a piece"
    );
    // Even a subnormal span, whose reciprocal is infinite.
    let mut subnormal = Path::new();
    subnormal.move_to(Point::new(0.0, 0.0));
    subnormal.line_to(Point::new(f64::from_bits(2), 0.0));
    assert!(
        subnormal.length() > 0.0,
        "a subnormal line has a length: {}",
        subnormal.length()
    );
    assert!(
        !subnormal.trim(0.0, 0.5).is_empty(),
        "trimming the subnormal line keeps a piece"
    );

    // A collinear cubic whose control point sits at f64::MAX has a representable length,
    // and trimming it neither overflows nor publishes NaN.
    let mut spike = Path::new();
    spike.move_to(Point::new(0.0, 0.0));
    spike.cubic_to(
        Point::new(f64::MAX, 0.0),
        Point::new(0.0, 0.0),
        Point::new(0.0, 0.0),
    );
    let spike_length = spike.length();
    assert!(
        spike_length > 0.0 && spike_length.is_finite(),
        "a representable length: {spike_length}"
    );
    let first_half = spike.trim(0.0, 0.5);
    assert!(
        !first_half.is_empty() && first_half.length().is_finite(),
        "its first half is finite"
    );

    // A non-finite point that traces nothing still poisons the path.
    let mut stray = Path::new();
    stray.move_to(Point::new(f64::NAN, 0.0));
    stray.move_to(Point::new(0.0, 0.0));
    stray.line_to(Point::new(1.0, 0.0));
    close(stray.length(), 0.0, 0.0, "a stray NaN move");
    assert!(stray.trim(0.0, 1.0).is_empty(), "it trims to nothing");
}

/// The first half of the square runs along the top and right edges to the far corner.
#[test]
pub(crate) fn a_half_trim_keeps_the_first_half() {
    let half = square().trim(0.0, 0.5);
    close(half.length(), 200.0, 1e-6, "half length");
    let (start, end) = endpoints(&half);
    assert_eq!(start, Point::new(0.0, 0.0));
    close(end.x, 100.0, 1e-6, "end x");
    close(end.y, 100.0, 1e-6, "end y");

    let curved = Path::circle(Point::new(0.0, 0.0), 50.0).trim(0.25, 0.5);
    close(
        curved.length(),
        PI * 50.0 / 2.0,
        1e-2,
        "a quarter of the circle",
    );
}

/// A window past the end wraps through the start: the left edge, then the top edge.
#[test]
pub(crate) fn a_trim_with_start_after_end_wraps_through_the_start() {
    let wrapped = square().trim(0.75, 0.25);
    close(wrapped.length(), 200.0, 1e-6, "wrapped length");
    assert_eq!(contours(&wrapped), 2, "{:?}", commands(&wrapped));
    let (start, end) = endpoints(&wrapped);
    assert_eq!(
        start,
        Point::new(0.0, 100.0),
        "starts at the bottom-left corner"
    );
    close(end.x, 100.0, 1e-6, "ends at the top-right corner x");
    close(end.y, 0.0, 1e-6, "ends at the top-right corner y");
}

/// A window over two contours keeps a piece of each, as separate contours.
#[test]
pub(crate) fn a_trim_across_contours_keeps_each_piece_apart() {
    let mut two = square();
    two.add_rect(Rect::from_ltrb(200.0, 0.0, 300.0, 100.0));
    let middle = two.trim(0.25, 0.75);
    close(middle.length(), 400.0, 1e-6, "half of 800");
    assert_eq!(contours(&middle), 2, "{:?}", commands(&middle));

    // Wrapping measures the concatenated length too: the tail of the second square, then
    // the head of the first.
    let wrapped = two.trim(0.875, 0.125);
    close(wrapped.length(), 200.0, 1e-6, "a quarter of 800");
    assert_eq!(contours(&wrapped), 2, "{:?}", commands(&wrapped));
    let (start, end) = endpoints(&wrapped);
    assert_eq!(
        start,
        Point::new(200.0, 100.0),
        "starts on the second square's left edge"
    );
    close(end.x, 100.0, 1e-6, "ends at the first square's top-right x");
    close(end.y, 0.0, 1e-6, "ends at the first square's top-right y");

    // A zero-length contour between them contributes nothing.
    let mut with_dot = square();
    with_dot.move_to(Point::new(150.0, 50.0));
    with_dot.line_to(Point::new(150.0, 50.0));
    with_dot.add_rect(Rect::from_ltrb(200.0, 0.0, 300.0, 100.0));
    let middle = with_dot.trim(0.25, 0.75);
    close(middle.length(), 400.0, 1e-6, "the dot adds no length");
    assert_eq!(
        contours(&middle),
        2,
        "the dot is not a piece: {:?}",
        commands(&middle)
    );

    // A closed contour covered whole keeps its Close (a stroke joins the seam); a partial
    // piece stays open.
    let first_and_some = two.trim(0.0, 0.625);
    assert_eq!(
        commands(&first_and_some),
        vec![
            PathCommand::MoveTo(Point::new(0.0, 0.0)),
            PathCommand::LineTo(Point::new(100.0, 0.0)),
            PathCommand::LineTo(Point::new(100.0, 100.0)),
            PathCommand::LineTo(Point::new(0.0, 100.0)),
            PathCommand::Close,
            PathCommand::MoveTo(Point::new(200.0, 0.0)),
            PathCommand::LineTo(Point::new(300.0, 0.0)),
        ],
        "the first square whole and closed, the second's first edge open"
    );
    let half = square().trim(0.0, 0.5);
    assert_ne!(
        commands(&half).last(),
        Some(&PathCommand::Close),
        "a partial piece is not closed"
    );

    // A closed contour that begins with a zero-length edge still counts as covered whole.
    let mut dotted = Path::new();
    dotted.move_to(Point::new(0.0, 0.0));
    dotted.line_to(Point::new(0.0, 0.0));
    dotted.line_to(Point::new(100.0, 0.0));
    dotted.line_to(Point::new(100.0, 100.0));
    dotted.line_to(Point::new(0.0, 100.0));
    dotted.close();
    dotted.add_rect(Rect::from_ltrb(200.0, 0.0, 300.0, 100.0));
    let first = dotted.trim(0.0, 0.5);
    assert_eq!(
        commands(&first).last(),
        Some(&PathCommand::Close),
        "the first contour is closed: {:?}",
        commands(&first)
    );

    // So does one that returns to its start, then adds a zero-length edge before closing.
    let mut trailing = Path::new();
    trailing.move_to(Point::new(0.0, 0.0));
    trailing.line_to(Point::new(100.0, 0.0));
    trailing.line_to(Point::new(100.0, 100.0));
    trailing.line_to(Point::new(0.0, 100.0));
    trailing.line_to(Point::new(0.0, 0.0));
    trailing.line_to(Point::new(0.0, 0.0));
    trailing.close();
    trailing.add_rect(Rect::from_ltrb(200.0, 0.0, 300.0, 100.0));
    let first = trailing.trim(0.0, 0.5);
    assert_eq!(
        commands(&first).last(),
        Some(&PathCommand::Close),
        "a trailing zero-length edge still closes: {:?}",
        commands(&first)
    );

    // A zero-length closed contour of its own does not close the open line before it.
    let mut lines = Path::new();
    lines.move_to(Point::new(0.0, 0.0));
    lines.line_to(Point::new(100.0, 0.0));
    lines.move_to(Point::new(50.0, 50.0));
    lines.line_to(Point::new(50.0, 50.0));
    lines.close();
    lines.move_to(Point::new(0.0, 10.0));
    lines.line_to(Point::new(100.0, 10.0));
    assert_eq!(
        commands(&lines.trim(0.0, 0.5)),
        vec![
            PathCommand::MoveTo(Point::new(0.0, 0.0)),
            PathCommand::LineTo(Point::new(100.0, 0.0)),
        ],
        "the open line stays open"
    );

    // A segment kept whole keeps its exact endpoints, even when its local copy would round
    // a far one away.
    let mut far = Path::new();
    far.move_to(Point::new(1e300, 0.0));
    far.line_to(Point::new(1.0, 0.0));
    far.move_to(Point::new(0.0, 10.0));
    far.line_to(Point::new(1e300, 10.0));
    let kept = far.trim(0.0, 0.5);
    assert_eq!(
        commands(&kept)[..2],
        [
            PathCommand::MoveTo(Point::new(1e300, 0.0)),
            PathCommand::LineTo(Point::new(1.0, 0.0)),
        ],
        "the first line ends exactly at x = 1: {:?}",
        commands(&kept)
    );

    // A curve kept whole keeps its control points too. The second contour is the same curve
    // moved down, so both measure the same and the window ends exactly between them.
    let wide_cubic = |y: f64| {
        let mut path = Path::new();
        path.move_to(Point::new(1e300, y));
        path.cubic_to(Point::new(1.0, y), Point::new(2.0, y), Point::new(0.0, y));
        path
    };
    let mut pair = wide_cubic(0.0);
    for command in wide_cubic(10.0).commands() {
        match command {
            PathCommand::MoveTo(p) => pair.move_to(p),
            PathCommand::CubicTo(c1, c2, p) => pair.cubic_to(c1, c2, p),
            _ => unreachable!("the fixture holds a move and a cubic"),
        }
    }
    let first_curve = pair.trim(0.0, 0.5);
    assert_eq!(
        commands(&first_curve)[..2],
        [
            PathCommand::MoveTo(Point::new(1e300, 0.0)),
            PathCommand::CubicTo(
                Point::new(1.0, 0.0),
                Point::new(2.0, 0.0),
                Point::new(0.0, 0.0)
            ),
        ],
        "the whole curve is unchanged: {:?}",
        commands(&first_curve)
    );
}

/// The full window is the path itself; degenerate windows and paths give an empty path;
/// fractions outside the unit range are clamped; the fill type survives.
#[test]
pub(crate) fn degenerate_trims_are_empty_and_finite() {
    let path = square();
    assert!(path.trim(0.0, 1.0).shares_commands_with(&path));
    assert!(path.trim(0.4, 0.4).is_empty(), "equal fractions");
    let poisoned = Path::polygon(&[
        Point::new(f64::NAN, 0.0),
        Point::new(1.0, 0.0),
        Point::new(0.0, 1.0),
    ]);
    assert!(
        poisoned.trim(0.0, 1.0).is_empty(),
        "the full window of a NaN path is not handed back"
    );
    assert!(path.trim(f64::NAN, 0.5).is_empty(), "NaN start");
    assert!(path.trim(0.0, f64::INFINITY).is_empty(), "infinite end");
    assert!(Path::new().trim(0.2, 0.8).is_empty(), "empty path");
    let mut point = Path::new();
    point.move_to(Point::new(5.0, 5.0));
    point.line_to(Point::new(5.0, 5.0));
    assert!(point.trim(0.2, 0.8).is_empty(), "a zero-length path");
    assert!(
        point.trim(0.0, 1.0).is_empty(),
        "the full window of a zero-length path"
    );
    close(path.trim(-1.0, 0.5).length(), 200.0, 1e-6, "clamped start");

    let mut even_odd = square();
    even_odd.set_fill_type(PathFillType::EvenOdd);
    assert_eq!(even_odd.trim(0.1, 0.6).fill_type(), PathFillType::EvenOdd);
}

/// Scaling scales the length, rotating keeps it, translating matches `translate`;
/// perspective and non-finite matrices are refused.
#[test]
pub(crate) fn transform_maps_the_curves_and_refuses_perspective() {
    let circle = Path::circle(Point::new(0.0, 0.0), 10.0);
    let doubled = circle
        .transform(&Matrix4::scaling(2.0, 2.0, 1.0))
        .expect("an affine scale");
    close(
        doubled.length(),
        2.0 * circle.length(),
        1e-6,
        "scaled length",
    );

    let rotated = square()
        .transform(&Matrix4::rotation_z(FRAC_PI_2))
        .expect("an affine rotation");
    close(rotated.length(), 400.0, 1e-6, "rotated length");

    let moved = square()
        .transform(&Matrix4::translation(7.0, -3.0, 0.0))
        .expect("an affine translation");
    assert_eq!(
        commands(&moved),
        commands(&square().translate(Offset::new(7.0, -3.0)))
    );

    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.01;
    assert!(square().transform(&perspective).is_none(), "perspective");
    let mut broken = Matrix4::IDENTITY;
    broken.m[0] = f64::NAN;
    assert!(square().transform(&broken).is_none(), "non-finite");
    let mut pole = Matrix4::IDENTITY;
    pole.m[15] = 0.0;
    assert!(
        square().transform(&pole).is_none(),
        "w = 0 has no finite image"
    );

    // `Some` always carries finite geometry: a NaN source and an overflowing result are refused.
    let poisoned = Path::polygon(&[
        Point::new(f64::NAN, 0.0),
        Point::new(1.0, 0.0),
        Point::new(0.0, 1.0),
    ]);
    assert!(
        poisoned.transform(&Matrix4::IDENTITY).is_none(),
        "a NaN source"
    );
    let mut huge = Path::new();
    huge.move_to(Point::new(0.0, 0.0));
    huge.line_to(Point::new(f64::MAX, 0.0));
    assert!(
        huge.transform(&Matrix4::scaling(2.0, 1.0, 1.0)).is_none(),
        "a result that overflows f64"
    );

    // Terms that overflow on their own but cancel keep a representable image.
    let mut cancelling = Matrix4::IDENTITY;
    cancelling.m[0] = 1e308;
    cancelling.m[4] = 1e308;
    let mut diagonal = Path::new();
    diagonal.move_to(Point::new(2.0, -2.0));
    diagonal.line_to(Point::new(0.0, 0.0));
    let cancelled = diagonal
        .transform(&cancelling)
        .expect("a cancelling image is kept");
    assert_eq!(
        commands(&cancelled),
        vec![
            PathCommand::MoveTo(Point::new(0.0, -2.0)),
            PathCommand::LineTo(Point::new(0.0, 0.0)),
        ]
    );

    // A numerator that underflows below the normal range does not collapse a representable
    // coordinate to zero.
    let mut minute = Matrix4::IDENTITY;
    minute.m[0] = f64::MIN_POSITIVE;
    minute.m[15] = f64::MIN_POSITIVE;
    minute.m[5] = f64::MIN_POSITIVE;
    let mut tiny = Path::new();
    tiny.move_to(Point::new(0.0, 0.0));
    tiny.line_to(Point::new(f64::MIN_POSITIVE, 1.0));
    let kept = tiny
        .transform(&minute)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&kept),
        vec![
            PathCommand::MoveTo(Point::new(0.0, 0.0)),
            PathCommand::LineTo(Point::new(f64::MIN_POSITIVE, 1.0)),
        ],
        "MIN_POSITIVE · MIN_POSITIVE / MIN_POSITIVE stays MIN_POSITIVE"
    );

    // When every corrective form overflows, the finite direct quotient is kept.
    let (kx, tiniest) = (2f64.powi(-50), f64::from_bits(1));
    let k0 = -(2f64.powi(-50)) * (1.0 - 2f64.powi(-25));
    let mut stiff = Matrix4::IDENTITY;
    stiff.m[0] = kx;
    stiff.m[4] = tiniest;
    stiff.m[12] = k0;
    stiff.m[5] = tiniest;
    stiff.m[15] = tiniest;
    let mut unit = Path::new();
    unit.move_to(Point::new(1.0, 1.0));
    unit.line_to(Point::new(1.0, 1.0));
    let direct = (kx * 1.0 + tiniest * 1.0 + k0) / tiniest;
    assert!(
        direct.is_finite(),
        "the direct quotient is finite: {direct}"
    );
    let mapped = unit
        .transform(&stiff)
        .expect("the finite direct quotient is kept");
    match commands(&mapped)[0] {
        PathCommand::MoveTo(point) => {
            assert_eq!(point.x, direct, "x is the direct quotient");
            close(point.y, 1.0, 1e-12, "y");
        }
        other => panic!("expected a MoveTo, got {other:?}"),
    }

    // An evaluation that underflowed to zero does not hide a representable result.
    let mut huge_w = Matrix4::IDENTITY;
    huge_w.m[0] = f64::MIN_POSITIVE;
    huge_w.m[4] = tiniest;
    huge_w.m[5] = 0.0;
    huge_w.m[15] = f64::MAX;
    let mut corner = Path::new();
    corner.move_to(Point::new(f64::MAX, tiniest));
    corner.line_to(Point::new(f64::MAX, tiniest));
    let mapped = corner
        .transform(&huge_w)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(f64::MIN_POSITIVE, 0.0)),
        "MIN_POSITIVE · MAX / MAX stays MIN_POSITIVE"
    );

    // When every corrective form underflows to zero, a nonzero direct quotient is kept.
    let mut ulp = Matrix4::IDENTITY;
    ulp.m[4] = tiniest;
    ulp.m[12] = -f64::MAX.next_down();
    let mut far_corner = Path::new();
    far_corner.move_to(Point::new(f64::MAX, 1.0));
    far_corner.line_to(Point::new(f64::MAX, 1.0));
    let direct = (1.0 * f64::MAX + tiniest * 1.0 - f64::MAX.next_down()) / 1.0;
    assert!(direct > 0.0, "the direct quotient is one ULP: {direct}");
    let mapped = far_corner
        .transform(&ulp)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(direct, 1.0)),
        "the one-ULP difference survives"
    );

    // A coefficient whose point component is zero neither poisons nor rescales the term.
    let mut lopsided = Matrix4::IDENTITY;
    lopsided.m[0] = f64::MIN_POSITIVE;
    lopsided.m[4] = f64::MAX;
    lopsided.m[5] = f64::MIN_POSITIVE;
    lopsided.m[15] = f64::MIN_POSITIVE;
    let mut on_axis = Path::new();
    on_axis.move_to(Point::new(f64::MIN_POSITIVE, 0.0));
    on_axis.line_to(Point::new(f64::MIN_POSITIVE, 0.0));
    let mapped = on_axis
        .transform(&lopsided)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(f64::MIN_POSITIVE, 0.0)),
        "the y coefficient is irrelevant at y = 0"
    );

    // Products that cancel do not take a small offset down with them.
    let mut offset = Matrix4::IDENTITY;
    offset.m[0] = f64::MAX;
    offset.m[4] = f64::MAX;
    offset.m[12] = f64::MIN_POSITIVE;
    let mut balanced = Path::new();
    balanced.move_to(Point::new(2.0, -2.0));
    balanced.line_to(Point::new(2.0, -2.0));
    let mapped = balanced
        .transform(&offset)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(f64::MIN_POSITIVE, -2.0)),
        "MAX·2 − MAX·2 + MIN_POSITIVE is MIN_POSITIVE"
    );

    // An offset that cancels an overflowing linear term keeps the representable result.
    let mut pullback = Matrix4::IDENTITY;
    pullback.m[0] = f64::MAX;
    pullback.m[12] = -f64::MAX;
    let mut doubled = Path::new();
    doubled.move_to(Point::new(2.0, 0.0));
    doubled.line_to(Point::new(2.0, 0.0));
    let mapped = doubled
        .transform(&pullback)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(f64::MAX, 0.0)),
        "MAX·2 − MAX is MAX"
    );

    // Finite cancellation keeps the small term: MAX·1 + 1·1 − MAX is 1.
    let mut nearly = Matrix4::IDENTITY;
    nearly.m[0] = f64::MAX;
    nearly.m[4] = 1.0;
    nearly.m[12] = -f64::MAX;
    let mut ones = Path::new();
    ones.move_to(Point::new(1.0, 1.0));
    ones.line_to(Point::new(1.0, 1.0));
    let mapped = ones
        .transform(&nearly)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped)[0],
        PathCommand::MoveTo(Point::new(1.0, 1.0)),
        "MAX + 1 − MAX is 1"
    );

    // A tiny w would overflow the divided coefficients, but the image is representable.
    let mut tiny_w = Matrix4::IDENTITY;
    tiny_w.m[0] = 10.0; // 10 / MIN_POSITIVE overflows; 10 * MIN_POSITIVE / MIN_POSITIVE is 10
    tiny_w.m[5] = 0.0;
    tiny_w.m[15] = f64::MIN_POSITIVE;
    let mut speck = Path::new();
    speck.move_to(Point::new(0.0, 0.0));
    speck.line_to(Point::new(f64::MIN_POSITIVE, 0.0));
    let mapped = speck
        .transform(&tiny_w)
        .expect("a representable image is kept");
    assert_eq!(
        commands(&mapped),
        vec![
            PathCommand::MoveTo(Point::new(0.0, 0.0)),
            PathCommand::LineTo(Point::new(10.0, 0.0)),
        ]
    );
}

/// Compatible paths interpolate point by point with exact ends; incompatible ones, a
/// non-finite `t` and an overflowing result give `None`.
#[test]
pub(crate) fn lerp_morphs_compatible_paths_only() {
    let (a, b) = (triangle(0.0), triangle(20.0));
    let at = |t: f64| Path::lerp(&a, &b, t).expect("compatible");
    assert_eq!(commands(&at(0.0)), commands(&a), "exact at 0");
    assert_eq!(commands(&at(1.0)), commands(&b), "exact at 1");
    assert_eq!(
        commands(&at(0.5)),
        commands(&triangle(10.0)),
        "between at 0.5"
    );
    assert_eq!(
        commands(&at(1.5)),
        commands(&triangle(30.0)),
        "overshoot extrapolates"
    );

    let mut curved = Path::new();
    curved.move_to(Point::new(0.0, 0.0));
    curved.cubic_to(
        Point::new(1.0, 1.0),
        Point::new(2.0, 1.0),
        Point::new(10.0, 0.0),
    );
    curved.line_to(Point::new(0.0, 10.0));
    curved.close();
    assert!(Path::lerp(&a, &curved, 0.5).is_none(), "different kinds");
    assert!(
        Path::lerp(&a, &square(), 0.5).is_none(),
        "different lengths"
    );
    let mut even_odd = triangle(20.0);
    even_odd.set_fill_type(PathFillType::EvenOdd);
    assert!(Path::lerp(&a, &even_odd, 0.5).is_none(), "different fill");
    assert!(Path::lerp(&a, &b, f64::NAN).is_none(), "NaN t");
    let far = Path::polygon(&[
        Point::new(1e300, 0.0),
        Point::new(1e300, 1.0),
        Point::new(0.0, 1.0),
    ]);
    assert!(
        Path::lerp(&a, &far, 1e10).is_none(),
        "an overflowing result is refused"
    );

    // A coordinate both paths share stays put under overshoot, even at the edge of f64.
    let edge = |y: f64| {
        Path::polygon(&[
            Point::new(1e308, y),
            Point::new(1e308, y + 1.0),
            Point::new(0.0, y + 1.0),
        ])
    };
    let overshoot = Path::lerp(&edge(0.0), &edge(10.0), 2.0).expect("a finite result");
    assert_eq!(
        commands(&overshoot),
        commands(&edge(20.0)),
        "x = 1e308 survives t = 2"
    );
    // Both forms overflow, but the exact result -MAX/2 is representable.
    let wide = |x: f64| {
        Path::polygon(&[
            Point::new(x, 0.0),
            Point::new(0.0, 1.0),
            Point::new(0.0, 2.0),
        ])
    };
    let far = Path::lerp(&wide(f64::MAX), &wide(f64::MAX / 2.0), 3.0)
        .expect("a representable extrapolation");
    assert_eq!(
        commands(&far)[0],
        PathCommand::MoveTo(Point::new(-f64::MAX / 2.0, 0.0)),
        "MAX → MAX/2 at t = 3 is −MAX/2"
    );
    // A large overshoot uses the stable difference form, not the rounded weighted sum.
    let nudge = |x: f64| {
        Path::polygon(&[
            Point::new(x, 0.0),
            Point::new(0.0, 1.0),
            Point::new(0.0, 2.0),
        ])
    };
    let stretched = Path::lerp(&nudge(1.0), &nudge(1.0 + f64::EPSILON), 2f64.powi(54))
        .expect("a finite extrapolation");
    assert_eq!(
        commands(&stretched)[0],
        PathCommand::MoveTo(Point::new(5.0, 0.0)),
        "1 → 1 + ε at t = 2^54 is 5"
    );

    // The ends are the inputs themselves, so a rounded rectangle keeps its analytic route.
    // The far end is the same rounded rectangle moved, so both share one element sequence
    // and `translate` carries the hint along.
    let start = Path::from_rrect(RRect::from_rect_circular(
        Rect::from_ltrb(0.0, 0.0, 100.0, 60.0),
        12.0,
    ));
    let end = start.translate(Offset::new(30.0, 20.0));
    assert!(start.rrect_hint().is_some() && end.rrect_hint().is_some());
    assert_eq!(
        Path::lerp(&start, &end, 0.0).and_then(|path| path.rrect_hint()),
        start.rrect_hint(),
        "t = 0 keeps the hint"
    );
    assert_eq!(
        Path::lerp(&start, &end, 1.0).and_then(|path| path.rrect_hint()),
        end.rrect_hint(),
        "t = 1 keeps the hint"
    );
    assert!(
        Path::lerp(&start, &end, 0.5)
            .expect("compatible")
            .rrect_hint()
            .is_none(),
        "a midpoint is not a constructed rounded rectangle"
    );

    // A non-finite input is refused at its own end, not handed back.
    let poisoned = Path::polygon(&[
        Point::new(f64::NAN, 0.0),
        Point::new(10.0, 0.0),
        Point::new(0.0, 10.0),
    ]);
    assert!(
        Path::lerp(&poisoned, &a, 0.0).is_none(),
        "a NaN start at t = 0"
    );
    assert!(
        Path::lerp(&a, &poisoned, 1.0).is_none(),
        "a NaN end at t = 1"
    );
}

/// A rounded rectangle whose curves a fill or a shadow already built moves into a clip
/// layer without copying them: the moved copy records the offset and reads as the curves
/// moved. An edited path has no shape to defer to, so its move copies the curves.
#[test]
pub(crate) fn a_drawn_rounded_rectangle_moves_without_copying_its_curves() {
    let rrect = RRect::from_rect_circular(Rect::from_ltrb(0.0, 0.0, 120.0, 48.0), 12.0);
    let offset = Offset::new(16.0, 340.0);
    let drawn = Path::from_rrect(rrect);
    let built: Vec<PathCommand> = drawn.commands().collect();

    let (allocations, moved) = crate::foreign_image::allocations_during(|| drawn.translate(offset));
    assert_eq!(allocations, 0, "the move copied the built curves");
    let expected: Vec<PathCommand> = Path::from_rrect(rrect)
        .translate(offset)
        .commands()
        .collect();
    assert_eq!(moved.commands().collect::<Vec<PathCommand>>(), expected);
    assert_ne!(built, expected, "the move moved nothing");
    assert_eq!(
        moved.rrect_hint(),
        Some(RRect::from_rect_circular(
            Rect::from_ltrb(16.0, 340.0, 136.0, 388.0),
            12.0
        ))
    );

    let mut edited = Path::from_rrect(rrect);
    edited.line_to(Point::new(60.0, 24.0));
    let (allocations, moved) =
        crate::foreign_image::allocations_during(|| edited.translate(offset));
    assert!(
        allocations > 0,
        "an edited path's move shares curves it must not"
    );
    assert_eq!(moved.rrect_hint(), None);
    assert_eq!(
        moved.commands().last(),
        Some(PathCommand::LineTo(Point::new(76.0, 364.0)))
    );
}

/// A rectangle, oval or rounded rectangle leaves its curves unbuilt until they are read,
/// and a move of it only records the offset. Whether its curves were built before a move,
/// after it or never, it is the same path: equal, with the same elements to the bit, so a
/// morph between the two still works; its bounds hold the curves; and a clone shares the
/// curves the first read builds.
#[test]
pub(crate) fn a_shape_reads_alike_before_and_after_its_curves_are_built() {
    /// How far the curves built for an oval or an arc stray from the true ellipse.
    const CURVE_TOLERANCE: f64 = 1e-3;
    // A fixed linear congruential sequence: the same shapes on every run.
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |scale: f64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 * scale
    };
    let elements = |path: &Path| {
        path.commands()
            .map(|command| format!("{command:?}"))
            .collect::<Vec<_>>()
    };
    for case in 0..600 {
        let (left, top) = (next(2000.0) - 1000.0, next(2000.0) - 1000.0);
        let (width, height) = (next(400.0), next(400.0));
        let rect = Rect::from_ltrb(left, top, left + width, top + height);
        let radius = next(width.min(height) / 2.0);
        let shape = match case % 5 {
            0 => Path::rectangle(rect),
            1 => Path::oval(rect),
            2 => Path::from_rrect(RRect::from_rect_circular(rect, radius)),
            // Radii longer than their sides.
            3 => Path::from_rrect(RRect::from_rect_circular(rect, 400.0 + radius)),
            _ => Path::from_rrect(RRect::from_rect_xy(rect, radius, radius * 0.5)),
        };
        let offset = Offset::new(next(1000.0) - 500.0, next(1000.0) - 500.0);
        let what = format!("case {case}: {rect:?} radius {radius} moved by {offset:?}");

        let moved_unbuilt = shape.translate(offset);
        let bounds = moved_unbuilt.compute_bounds();
        // Read after the unbuilt move was taken, so that move saw no curves.
        let _ = elements(&shape);
        let moved_built = shape.translate(offset);

        assert!(moved_unbuilt == moved_built, "{what}: equality");
        assert_eq!(
            elements(&moved_unbuilt),
            elements(&moved_built),
            "{what}: elements"
        );
        assert_eq!(
            moved_unbuilt.rrect_hint(),
            moved_built.rrect_hint(),
            "{what}: analytic shape"
        );
        assert!(
            Path::lerp(&moved_unbuilt, &moved_built, 0.5).is_some(),
            "{what}: morph"
        );
        let built_bounds = moved_built.compute_bounds();
        for (edge, outside) in [
            ("left", built_bounds.left() - bounds.left()),
            ("top", built_bounds.top() - bounds.top()),
            ("right", bounds.right() - built_bounds.right()),
            ("bottom", bounds.bottom() - built_bounds.bottom()),
        ] {
            assert!(
                (-1e-9..=CURVE_TOLERANCE + 1e-9).contains(&outside),
                "{what}: the {edge} bound lies {outside} outside the built curves'"
            );
        }
    }

    // Separate constructions share nothing; a clone of an unbuilt shape builds alike but
    // apart; a clone of built curves shares them; the bounds a path cached do not make it a
    // different path.
    let rrect = RRect::from_rect_circular(Rect::from_ltrb(10.0, 20.0, 130.0, 64.0), 12.0);
    let (first, second) = (Path::from_rrect(rrect), Path::from_rrect(rrect));
    assert!(
        !first.shares_commands_with(&second),
        "separate constructions"
    );
    let unbuilt_copy = first.clone();
    assert_eq!(
        elements(&unbuilt_copy),
        elements(&first),
        "an unbuilt clone"
    );
    assert!(
        !unbuilt_copy.shares_commands_with(&first),
        "an unbuilt clone builds its own curves"
    );
    let copy = first.clone();
    assert!(
        copy.shares_commands_with(&first),
        "a clone shares the built curves"
    );
    let wide = Rect::from_ltrb(0.0, 0.0, 10.0, 40.0);
    // Elliptical corners, a corner wider than half the shorter side, radii longer than their
    // sides and a corner zero on one axis fill from the hint: each clone builds its own curves.
    for drawn_from_hint in [
        Path::from_rrect(RRect::from_rect_xy(rrect.rect, 8.0, 4.0)),
        Path::from_rrect(RRect::from_rect_and_corners(
            wide,
            Radius::circular(0.0),
            Radius::circular(8.0),
            Radius::circular(0.0),
            Radius::circular(0.0),
        )),
        Path::from_rrect(RRect::from_rect_xy(rrect.rect, 80.0, 4.0)),
        Path::from_rrect(RRect::from_rect_and_corners(
            rrect.rect,
            Radius::elliptical(8.0, 0.0),
            Radius::circular(8.0),
            Radius::circular(8.0),
            Radius::circular(8.0),
        )),
    ] {
        assert!(
            !drawn_from_hint
                .clone()
                .shares_commands_with(&drawn_from_hint),
            "a rounded rectangle is left unbuilt"
        );
    }
    for drawn_from_curves in [
        Path::oval(rrect.rect),
        Path::rectangle(rrect.rect),
        Path::from_rrect(RRect::from_rect_circular(rrect.rect, -5.0)),
    ] {
        assert!(
            drawn_from_curves
                .clone()
                .shares_commands_with(&drawn_from_curves),
            "a shape no analytic route draws is built once for all its clones"
        );
    }

    // Far from the origin a coordinate's rounding passes the curve tolerance, so such a
    // shape is built at once and its bounds are its curves'.
    let far = Path::from_rrect(RRect::from_rect_circular(
        Rect::from_ltrb(0.0, 0.0, 3.3, 7.7),
        1.0,
    ))
    .translate(Offset::new(1.1e14, -1.1e14));
    let far_bounds = far.compute_bounds();
    let built: Vec<_> = elements(&far);
    assert_eq!(far_bounds, far.compute_bounds(), "far bounds: {built:?}");
    assert_eq!(Path::new(), Path::new().translate(Offset::new(3.0, 4.0)));
}

/// A path made as a rounded shape holds the corners it is drawn with, whatever radii it was
/// given: longer than their sides scaled to fit, zero or negative on an axis square, and all
/// of them square a rectangle. Its curves are those of the shape it answers, so a reader of
/// the shape and a reader of the curves see one outline.
#[test]
pub(crate) fn a_path_holds_the_corners_it_is_drawn_with() {
    let rect = Rect::from_ltrb(10.0, 20.0, 130.0, 64.0);
    let pill = RRect::from_rect_circular(rect, 22.0);
    for radius in [22.0, 60.0, 9999.0, 1e300] {
        let path = Path::from_rrect(RRect::from_rect_circular(rect, radius));
        assert_eq!(path.rrect_hint(), Some(pill), "a pill given {radius}");
        assert!(path == Path::from_rrect(pill), "one pill given {radius}");

        let squircle = Path::from_rsuperellipse(RSuperellipse::from_rect_circular(rect, radius));
        assert_eq!(
            squircle.rsuperellipse_hint(),
            Some(RSuperellipse::from_rect_circular(rect, 22.0)),
            "a superellipse pill given {radius}"
        );
    }

    let one_axis = |corner| {
        RRect::from_rect_and_corners(
            rect,
            corner,
            Radius::circular(8.0),
            Radius::circular(8.0),
            Radius::circular(8.0),
        )
    };
    for corner in [
        Radius::elliptical(6.0, 0.0),
        Radius::elliptical(0.0, 6.0),
        Radius::circular(-6.0),
    ] {
        assert_eq!(
            Path::from_rrect(one_axis(corner)).rrect_hint(),
            Some(one_axis(Radius::ZERO)),
            "a corner of {corner:?}"
        );
    }
    let negative = Path::from_rrect(RRect::from_rect_circular(rect, -5.0));
    assert_eq!(negative.rect_hint(), Some(rect));
    let no_height = Rect::from_ltrb(10.0, 20.0, 130.0, 20.0);
    let flat = Path::from_rrect(RRect::from_rect_circular(no_height, 8.0));
    assert_eq!(flat.rect_hint(), Some(no_height));

    // A value that is not finite leaves no outline to fit: the shape stays as given.
    let nowhere = Path::from_rrect(one_axis(Radius::circular(f64::NAN)));
    let held = nowhere.rrect_hint().map(|rrect| rrect.top_left);
    assert!(held.is_some_and(|corner| corner.x.is_nan()), "{held:?}");
}

/// A corner without a positive radius on both axes is square and takes no room from the others,
/// for the shape as for the path of it: beside such a corner the radii that fit stay as they
/// are, and the ones that do not are scaled without it. A hit test of the shape and one of its
/// path answer alike.
#[test]
pub(crate) fn a_corner_square_on_one_axis_takes_no_room_from_the_others() {
    let rect = Rect::from_xywh(3.0, 5.0, 100.0, 20.0);
    let square = [
        Radius::elliptical(200.0, 0.0),
        Radius::elliptical(0.0, 200.0),
        Radius::elliptical(200.0, -4.0),
        Radius::elliptical(-4.0, 200.0),
    ];
    // Radii that fit the box, and radii scaled to half of what they are.
    for others in [10.0, 20.0].map(Radius::circular) {
        for (corner, at) in square
            .into_iter()
            .flat_map(|c| (0..4).map(move |at| (c, at)))
        {
            let mut given = [others; 4];
            given[at] = corner;
            let mut drawn = [Radius::circular(10.0); 4];
            drawn[at] = Radius::ZERO;

            let [tl, tr, br, bl] = given;
            let rounded = RRect::from_rect_and_corners(rect, tl, tr, br, bl);
            let squircle = RSuperellipse::from_rect_and_corners(rect, tl, tr, br, bl);
            let [tl, tr, br, bl] = drawn;
            assert_eq!(
                rounded.normalized(),
                RRect::from_rect_and_corners(rect, tl, tr, br, bl),
                "{given:?}"
            );
            assert_eq!(
                squircle.normalized(),
                RSuperellipse::from_rect_and_corners(rect, tl, tr, br, bl),
                "{given:?}"
            );

            let rounded_path = Path::from_rrect(rounded);
            agree(
                rect,
                |at| rounded.contains(at),
                |at| rounded_path.contains(at),
            );
            let squircle_path = Path::from_rsuperellipse(squircle);
            agree(
                rect,
                |at| squircle.contains(at),
                |at| squircle_path.contains(at),
            );
        }
    }
}

/// Asserts that `shape` and `path` hold the same points of `rect` and around it, apart from those
/// within a tenth of the outline, where the curves of a path only come close to the shape.
fn agree(rect: Rect<f64>, shape: impl Fn(Point<f64>) -> bool, path: impl Fn(Point<f64>) -> bool) {
    let mut held = 0;
    for row in 0..48 {
        for column in 0..208 {
            let at = Point::new(
                rect.left() - 1.8 + f64::from(column) * 0.5,
                rect.top() - 1.8 + f64::from(row) * 0.5,
            );
            let inside = shape(at);
            let around = [(-0.1, 0.0), (0.1, 0.0), (0.0, -0.1), (0.0, 0.1)];
            if around
                .iter()
                .any(|&(dx, dy)| shape(Point::new(at.x + dx, at.y + dy)) != inside)
            {
                continue;
            }
            assert_eq!(path(at), inside, "{at:?}");
            held += usize::from(inside);
        }
    }
    assert!(held > 7_000, "{held} points inside");
}

/// A pill whose height is not a whole number stays one wherever it is moved: the move may round
/// its side an ulp shorter than its two radii, which are then fitted to the side it has.
#[test]
pub(crate) fn a_moved_pill_keeps_radii_that_fit_its_sides() {
    let mut rounded_shorter = 0;
    for step in 0..2_000 {
        let height = 24.0 + f64::from(step % 97) * 0.337;
        let rect = Rect::from_ltrb(0.0, 0.0, 170.0, height);
        let offset = Offset::new(f64::from(step) * 0.61, f64::from(step) * 1.37);
        let radius = height / 2.0;
        let moved = rect.translate_offset(offset);
        rounded_shorter += usize::from(moved.height() < height);

        let path = Path::from_rrect(RRect::from_rect_circular(rect, radius)).translate(offset);
        let held = path
            .rrect_hint()
            .expect("a moved pill is a rounded rectangle");
        assert_eq!(held.rect, moved);
        let corner = held.top_left;
        assert!(held.is_uniform() && corner.is_circular(), "{held:?}");
        assert!(corner.x + corner.x <= moved.height(), "{held:?}");
        assert!((corner.x - radius).abs() < 1e-9, "{held:?}");

        let squircle = Path::from_rsuperellipse(RSuperellipse::from_rect_circular(rect, radius))
            .translate(offset);
        let held = squircle
            .rsuperellipse_hint()
            .expect("a moved superellipse pill is a rounded superellipse");
        assert!(held.tl_radius().y + held.bl_radius().y <= moved.height());
    }
    assert!(
        rounded_shorter > 200,
        "only {rounded_shorter} moves rounded the height down, so this shows little"
    );
}

#[test]
pub(crate) fn boolean_union_of_dense_comb_keeps_its_crossings_and_gaps() {
    use flui_painting::paint::PathOp;

    // Two orthogonal multi-tooth comb polygons producing > 2,500 split vertices and > 5,000
    // refined edges. How the union's work grows with the teeth is bounded beside the union, in
    // `paint/path/ops.rs`, by a count of the candidates its scans visit.
    let build_horizontal_comb = |teeth: usize| -> Path {
        let mut pts = Vec::with_capacity(teeth * 4 + 2);
        pts.push(Point::new(0.0, 0.0));
        for i in 0..teeth {
            let y0 = f64::from(i as u32) * 4.0;
            pts.push(Point::new(0.0, y0 + 1.0));
            pts.push(Point::new(260.0, y0 + 1.0));
            pts.push(Point::new(260.0, y0 + 2.5));
            pts.push(Point::new(0.0, y0 + 2.5));
        }
        pts.push(Point::new(-6.0, f64::from(teeth as u32) * 4.0));
        pts.push(Point::new(-6.0, 0.0));
        Path::polygon(&pts)
    };
    let build_vertical_comb = |teeth: usize| -> Path {
        let mut pts = Vec::with_capacity(teeth * 4 + 2);
        pts.push(Point::new(0.0, 0.0));
        for i in 0..teeth {
            let x0 = f64::from(i as u32) * 4.0;
            pts.push(Point::new(x0 + 1.0, 0.0));
            pts.push(Point::new(x0 + 1.0, 260.0));
            pts.push(Point::new(x0 + 2.5, 260.0));
            pts.push(Point::new(x0 + 2.5, 0.0));
        }
        pts.push(Point::new(f64::from(teeth as u32) * 4.0, -6.0));
        pts.push(Point::new(0.0, -6.0));
        Path::polygon(&pts)
    };

    let h = build_horizontal_comb(48);
    let v = build_vertical_comb(48);
    let united = Path::op(&h, &v, PathOp::Union).expect("boolean union succeeds");
    assert!(
        united.contains(Point::new(1.75, 1.75)),
        "tooth intersection lies inside union"
    );
    assert!(
        !united.contains(Point::new(3.25, 3.25)),
        "gap hole between teeth lies outside union"
    );
}

/// A quadratic whose control point stands on one of its ends has no derivative there, and leaves
/// that end along its chord. SVG's `T` with no quadratic before it is such a curve.
#[test]
pub(crate) fn a_quadratic_with_its_control_on_an_end_points_along_the_chord() {
    let on_the_start = Path::try_from_svg("M0 0Q0 0 0 100").expect("a path");
    let on_the_end = Path::try_from_svg("M0 0Q30 40 30 40").expect("a path");
    let smooth = Path::try_from_svg("M0 0T0 100").expect("a path");
    for (case, path, expected) in [
        ("control on the start", on_the_start, (0.0, 1.0)),
        ("control on the end", on_the_end, (0.6, 0.8)),
        ("T with nothing to reflect", smooth, (0.0, 1.0)),
    ] {
        let measure = path.measure();
        for distance in [0.0, measure.total_length()] {
            let (_, tangent) = measure
                .position_and_tangent_at(distance)
                .expect("a point of the path");
            assert!(
                (tangent.x - expected.0).abs() < 1e-9 && (tangent.y - expected.1).abs() < 1e-9,
                "{case} at {distance}: {tangent:?}"
            );
        }
    }
}

/// A cubic whose control points stand on one of its ends has no derivative there, and leaves that
/// end toward the first control point that stands apart, at any size of the curve.
#[test]
pub(crate) fn a_cubic_with_controls_on_an_end_points_at_the_next_control() {
    let toward_control = (2.0 / 5.0_f64.sqrt(), 1.0 / 5.0_f64.sqrt());
    for size in [1.0, 1e-120, 1e120] {
        let at = |(x, y): (f64, f64)| Point::new(x * size, y * size);
        let cubic = |points: [(f64, f64); 4]| {
            let [start, first, second, end] = points.map(at);
            let mut path = Path::new();
            path.move_to(start);
            path.cubic_to(first, second, end);
            path
        };
        let (origin, end) = ((0.0, 0.0), (30.0, 40.0));
        for (case, points, at_the_end, expected) in [
            (
                "one control on the start",
                [origin, origin, (100.0, 50.0), (100.0, 0.0)],
                false,
                toward_control,
            ),
            (
                "both controls on the start",
                [origin, origin, origin, end],
                false,
                (0.6, 0.8),
            ),
            (
                "one control on the end",
                [origin, (-70.0, -10.0), end, end],
                true,
                toward_control,
            ),
            (
                "both controls on the end",
                [origin, end, end, end],
                true,
                (0.6, 0.8),
            ),
        ] {
            let measure = cubic(points).measure();
            let (distance, corner) = if at_the_end {
                (measure.total_length(), at(points[3]))
            } else {
                (0.0, at(points[0]))
            };
            let (point, tangent) = measure
                .position_and_tangent_at(distance)
                .expect("a point of the path");
            assert!(
                (point.x - corner.x).hypot(point.y - corner.y) <= 1e-9 * size,
                "{case} at size {size}: {point:?}"
            );
            assert!(
                (tangent.x - expected.0).abs() < 1e-9 && (tangent.y - expected.1).abs() < 1e-9,
                "{case} at size {size}: {tangent:?}"
            );
        }
    }
}

/// A query answers the point its distance along the curve reaches: the piece `extract` cuts there
/// ends within five thousandths of a pixel of it, the errors of both added.
#[test]
pub(crate) fn a_query_answers_where_a_cut_at_its_distance_ends() {
    let mut path = Path::new();
    path.move_to(Point::new(5.0, 7.0));
    path.line_to(Point::new(40.0, 7.0));
    path.cubic_to(
        Point::new(120.0, -80.0),
        Point::new(200.0, 300.0),
        Point::new(400.0, 40.0),
    );
    path.quadratic_bezier_to(Point::new(450.0, -20.0), Point::new(420.0, 90.0));
    let measure = path.measure();
    let length = measure.total_length();
    for step in 1..200 {
        let distance = length * f64::from(step) / 200.0;
        let (point, _) = measure
            .position_and_tangent_at(distance)
            .expect("a point of the path");
        let end = match measure.extract(0.0, distance).commands().last() {
            Some(
                PathCommand::LineTo(end)
                | PathCommand::QuadraticTo(_, end)
                | PathCommand::CubicTo(_, _, end),
            ) => end,
            other => panic!("the cut at {distance} ends with {other:?}"),
        };
        let apart = (point.x - end.x).hypot(point.y - end.y);
        assert!(apart < 5e-3, "{apart} apart at {distance}");
    }
}
