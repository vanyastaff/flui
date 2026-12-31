//! What a line mesh holds, which widths its lines take, and what drawing one records.

use flui_foundation::geometry::Rect;
use flui_painting::{
    Canvas, CommandValues, DamageExtent, DisplayList, LineMark, LineMesh, LineMeshBuilder,
    LineMeshError, LinePattern, LineStroke, LineWidth, MeasuringCanvas, WidthStops,
    WidthStopsError, styling::Color,
};

const BREAK: [f32; 2] = LineMesh::BREAK;
const RING: [f32; 2] = LineMesh::RING_BREAK;

fn mesh(add: impl FnOnce(&mut LineMeshBuilder)) -> LineMesh {
    let mut builder = LineMesh::builder();
    add(&mut builder);
    builder.finish().expect("points within reach")
}

fn drawn(mesh: &LineMesh, width: impl Into<LineStroke>, color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_line_mesh(mesh, width, color);
    canvas.finish()
}

/// Every segment has the points beside it next to it, and a break where there is none: lines share
/// the break between them, a ring is hidden past its ends, and a point is a segment of no length.
#[test]
fn points_stand_as_the_renderer_reads_them() {
    let [a, b, c, d] = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [-1.0, 7.0]];
    assert_eq!(mesh(|_| ()).points(), [[0.0; 2]; 0]);
    assert!(mesh(|_| ()).is_empty());
    assert_eq!(
        mesh(|lines| _ = lines.line([a, b, b, c]).line([d]).line([])).points(),
        [BREAK, a, b, c, BREAK, d, d, BREAK],
        "a point that stands twice is one"
    );
    let ring = [RING, c, a, b, c, a, b, RING];
    assert_eq!(mesh(|lines| _ = lines.ring([a, b, c])).points(), ring);
    assert_eq!(
        mesh(|lines| _ = lines.ring([a, b, c, a])).points(),
        ring,
        "a ring closed by its first point is the same ring"
    );
    assert_eq!(
        mesh(|lines| _ = lines.ring([a, b, a]).ring([])).points(),
        [BREAK, a, b, BREAK],
        "two points are no ring"
    );
    let both = mesh(|lines| _ = lines.line([a, b]).ring([a, b, c]).line([d, a]));
    let expected = [&[BREAK, a, b, BREAK][..], &ring, &[BREAK, d, a, BREAK]].concat();
    assert_eq!(both.points(), expected);
    assert_eq!(both.bounds(), Rect::from_ltrb(-1.0, 0.0, 4.0, 7.0));
    assert_eq!(both.size_bytes(), expected.len() * 8);
}

/// A point that is not a number or too far, and too many of them, refuse the mesh, whatever is
/// added after.
#[test]
fn a_mesh_with_a_point_out_of_reach_is_refused() {
    for bad in [f32::NAN, f32::INFINITY, -2e9, f32::MAX] {
        for point in [[bad, 0.0], [0.0, bad]] {
            let mut lines = LineMesh::builder();
            lines.line([[0.0, 0.0], point]).line([[1.0, 1.0]]);
            let refused = lines.finish().expect_err("a point out of reach");
            assert_eq!(refused, LineMeshError::PointOutOfReach, "{point:?}");
        }
    }
    let row = |points: usize| {
        let mut lines = LineMesh::builder();
        lines.line((0..points).map(|at| [at as f32, 0.0]));
        lines.finish().map(|mesh| mesh.points().len())
    };
    assert_eq!(row(LineMesh::MAX_POINTS - 2), Ok(LineMesh::MAX_POINTS));
    assert_eq!(
        row(LineMesh::MAX_POINTS - 1),
        Err(LineMeshError::TooManyPoints)
    );
}

/// A width by the scale rises evenly with each doubling between two stops and stays past them.
#[test]
fn a_width_follows_the_scale() {
    let stops = WidthStops::try_new([(1.0, 2.0), (4.0, 6.0), (8.0, 5.0)]).expect("rising stops");
    for (scale, width) in [
        (0.0, 2.0),
        (0.1, 2.0),
        (1.0, 2.0),
        (2.0, 4.0),
        (4.0, 6.0),
        (32.0_f64.sqrt(), 5.5),
        (8.0, 5.0),
        (1e9, 5.0),
    ] {
        let at = stops.at(scale);
        assert!((at - width).abs() < 1e-12, "{at} at {scale}");
    }
    assert_eq!(LineWidth::Local(3.0).physical(0.5), 1.5);
    assert_eq!(LineWidth::Physical(3.0).physical(0.5), 3.0);
    assert_eq!(LineWidth::Physical(-3.0).physical(0.5), 0.0);
    for (refused, why) in [
        (vec![], WidthStopsError::NoStop),
        (vec![(0.0, 1.0)], WidthStopsError::ScaleOutOfOrder(0)),
        (
            vec![(1.0, 1.0), (1.0, 2.0)],
            WidthStopsError::ScaleOutOfOrder(1),
        ),
        (vec![(f64::NAN, 1.0)], WidthStopsError::ScaleOutOfOrder(0)),
        (
            vec![(1.0, 1.0), (f64::INFINITY, 1.0)],
            WidthStopsError::ScaleOutOfOrder(1),
        ),
        (vec![(1.0, -1.0)], WidthStopsError::NotAWidth(0)),
        (vec![(1.0, f64::INFINITY)], WidthStopsError::NotAWidth(0)),
    ] {
        assert_eq!(
            WidthStops::try_new(refused.clone()),
            Err(why),
            "{refused:?}"
        );
    }
}

/// The extent holds a width of the canvas. One of the screen is told apart, since no box of the
/// canvas holds it at every scale; and one thinner than a pixel is drawn a pixel wide.
#[test]
fn the_extent_holds_what_the_canvas_can_say_of_a_width() {
    let line = mesh(|lines| _ = lines.line([[10.0, 10.0], [30.0, 10.0]]));
    let stops = WidthStops::try_new([(1.0, 9.0), (2.0, 4.0)]).expect("rising stops");
    for (width, around, past) in [
        (LineWidth::Local(4.0), 2.0, 0.0),
        (LineWidth::Physical(4.0), 0.0, 2.0),
        (LineWidth::Physical(0.2), 0.0, 0.5),
        (LineWidth::PhysicalByScale(stops), 0.0, 4.5),
    ] {
        let list = drawn(&line, width.clone(), Color::RED);
        let extent = line.bounds().expand(around);
        assert_eq!(
            list.damage_extent(),
            Some(DamageExtent::Bounded(extent)),
            "{width:?}"
        );
        assert_eq!(list.physical_reach(), past, "{width:?}");
        let anywhere = if past > 0.0 {
            DamageExtent::Unbounded
        } else {
            DamageExtent::Bounded(extent)
        };
        assert_eq!(list.extent_at_any_scale(), Some(anywhere), "{width:?}");
    }
}

/// What draws nothing records nothing, so no reader of a list takes it for ink.
#[test]
fn lines_that_do_not_show_are_not_recorded() {
    let line = mesh(|lines| _ = lines.line([[10.0, 10.0], [30.0, 10.0]]));
    let none = WidthStops::try_new([(1.0, 0.0)]).expect("a stop of no width");
    for (what, list) in [
        (
            "no line",
            drawn(&mesh(|_| ()), LineWidth::Physical(4.0), Color::RED),
        ),
        (
            "no width",
            drawn(&line, LineWidth::Physical(0.0), Color::RED),
        ),
        (
            "less than none",
            drawn(&line, LineWidth::Local(-1.0), Color::RED),
        ),
        (
            "none at any scale",
            drawn(&line, LineWidth::PhysicalByScale(none), Color::RED),
        ),
        (
            "no colour",
            drawn(&line, LineWidth::Local(4.0), Color::TRANSPARENT),
        ),
    ] {
        assert!(list.is_empty(), "{what}");
    }
}

/// A flat line and a dot have a box with an area, whatever the mesh stands at: a box without one is
/// read as nothing to draw.
#[test]
fn the_box_of_a_line_has_an_area() {
    for far in [0.0, 5e4, -1e9] {
        for ends in [
            [[far, far], [far + 64.0, far]],
            [[far, far], [far, far + 64.0]],
            [[far, far], [far, far]],
        ] {
            let around = mesh(|lines| _ = lines.line(ends)).bounds();
            assert!(around.width() > 0.0 && around.height() > 0.0, "{around:?}");
        }
    }
    assert_eq!(mesh(|_| ()).bounds(), Rect::ZERO);
}

/// At any scale lines of a width of the screen reach no farther than the clips around them leave
/// open, or than the bound of the drawing they are in: the same for a painter that is painted as
/// for one that is measured.
#[test]
fn a_clip_and_a_bound_hold_lines_at_any_scale() {
    let line = mesh(|lines| _ = lines.line([[10.0, 10.0], [30.0, 10.0]]));
    let chart = Rect::from_ltrb(0.0, 0.0, 200.0, 40.0);
    let width = LineWidth::Physical(4.0);
    let within = Some(DamageExtent::Bounded(chart));

    let clipped = |canvas: &mut Canvas| {
        canvas.clip_rect(chart);
        canvas.draw_line_mesh(&line, width.clone(), Color::RED);
    };
    let bounded = |canvas: &mut Canvas| {
        canvas.draw_within(chart, |canvas| {
            canvas.draw_line_mesh(&line, width.clone(), Color::RED);
        });
    };
    let paints: [&dyn Fn(&mut Canvas); 2] = [&clipped, &bounded];
    for paint in paints {
        let mut canvas = Canvas::new();
        paint(&mut canvas);
        let mut list = canvas.finish();
        assert_eq!(list.extent_at_any_scale(), within);
        let mut measuring = MeasuringCanvas::new();
        paint(measuring.canvas());
        assert_eq!(measuring.take().extent, within);

        // What a list says goes with its commands, and leaves with them.
        let mut whole = DisplayList::new();
        whole.append(&mut list);
        assert_eq!(whole.extent_at_any_scale(), within);
        assert_eq!(list.extent_at_any_scale(), None);
        let mut kept = drawn(&line, LineWidth::Local(1.0), Color::RED);
        kept.append(&mut whole);
        assert_eq!(kept.extent_at_any_scale(), within);
        let mut other = DisplayList::new();
        other.refill(&mut kept);
        assert_eq!(other.extent_at_any_scale(), within);
        other.clear();
        assert_eq!(other.extent_at_any_scale(), None);
    }

    let mut canvas = Canvas::new();
    canvas.draw_line_mesh(&line, width.clone(), Color::RED);
    bounded(&mut canvas);
    let anywhere = Some(DamageExtent::Unbounded);
    let list = canvas.finish();
    assert_eq!(
        list.extent_at_any_scale(),
        anywhere,
        "a line before the bound"
    );
}

/// A caller's iterator that panics adds nothing of its line, and the builder goes on.
#[test]
fn a_line_that_panics_midway_is_not_added() {
    let mut lines = LineMesh::builder();
    lines.line([[0.0, 0.0], [4.0, 0.0]]);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lines.ring((0..5).map(|at| {
            assert!(at < 3, "the points end here");
            [at as f32 * 90.0, 70.0]
        }));
    }));
    assert!(caught.is_err());
    let whole = lines.line([[0.0, 3.0], [4.0, 3.0]]).finish();
    let expected = mesh(|lines| {
        lines
            .line([[0.0, 0.0], [4.0, 0.0]])
            .line([[0.0, 3.0], [4.0, 3.0]]);
    });
    let whole = whole.expect("points within reach");
    assert_eq!(whole.points(), expected.points());
    assert_eq!(whole.bounds(), expected.bounds());
    let next = lines.finish().expect("no line");
    assert!(next.is_empty(), "a finished builder begins anew");
}

/// Two recordings are one picture where they draw one mesh in one width and one colour.
#[test]
fn a_recording_tells_two_line_meshes_apart() {
    let points = [[0.0, 0.0], [9.0, 5.0]];
    let line = mesh(|lines| _ = lines.line(points));
    let list = drawn(&line, LineWidth::Local(2.0), Color::RED);
    let mut values = CommandValues::default();
    let again = drawn(&line, LineWidth::Local(2.0), Color::RED);
    assert!(list.draws_as(&again, &mut values));
    assert_eq!(list.fingerprint(), again.fingerprint());

    let other = mesh(|lines| _ = lines.line([[0.0, 0.0], [9.0, 5.5]]));
    let stops = WidthStops::try_new([(1.0, 2.0)]).expect("a stop");
    for (what, other) in [
        (
            "the points",
            drawn(&other, LineWidth::Local(2.0), Color::RED),
        ),
        ("the width", drawn(&line, LineWidth::Local(2.5), Color::RED)),
        (
            "its unit",
            drawn(&line, LineWidth::Physical(2.0), Color::RED),
        ),
        (
            "its stops",
            drawn(&line, LineWidth::PhysicalByScale(stops), Color::RED),
        ),
        (
            "the colour",
            drawn(&line, LineWidth::Local(2.0), Color::BLUE),
        ),
    ] {
        assert!(!list.draws_as(&other, &mut values), "{what}");
        assert_ne!(list.fingerprint(), other.fingerprint(), "{what}");
    }
}

/// A cache that names a mesh by its address holds the address and not the points.
#[test]
fn a_weak_mesh_keeps_the_address_and_not_the_points() {
    let line = mesh(|lines| _ = lines.line([[0.0, 0.0], [1.0, 0.0]]));
    let weak = line.downgrade();
    let clone = line.clone();
    assert_eq!(clone.address(), line.address());
    drop(line);
    assert!(!weak.is_gone());
    assert_eq!(weak.upgrade().as_ref(), Some(&clone));
    drop(clone);
    assert!(weak.is_gone());
    assert_eq!(weak.upgrade(), None);
}

/// A pattern is laid by how far along its line a point stands and how long that line is: a ring is as long as
/// the way around it, and the copies of its points beside it go on from its ends.
///
/// Red-check: measure a ring from the copy before its first point.
/// ```diff
/// src/display_list/line_mesh.rs
/// -    let outside = usize::from(is_ring);
/// +    let outside = 0;
/// ```
#[test]
fn lengths_are_measured_along_each_line() {
    let [a, b, c] = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0]];
    let both = mesh(|lines| _ = lines.line([a, b, c]).ring([a, b, c]).line([c]));
    let points = both.size_bytes();
    let none = [0.0; 2];
    let line = [none, [0.0, 7.0], [4.0, 7.0], [7.0, 7.0], none];
    let ring = [
        none,
        [-5.0, 12.0],
        [0.0, 12.0],
        [4.0, 12.0],
        [7.0, 12.0],
        [12.0, 12.0],
        [16.0, 12.0],
        none,
    ];
    let expected = [&line[..], &ring, &[none, none, none, none]].concat();
    assert_eq!(both.lengths(), expected);
    assert_eq!(both.lengths().len(), both.points().len());
    assert_eq!(both.size_bytes(), 2 * points, "they are held from then on");
    assert_eq!(mesh(|_| ()).lengths(), [none; 0]);
}

/// A pattern has a length above zero, and arrows room for themselves.
#[test]
fn a_pattern_that_cannot_be_drawn_is_refused() {
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(LinePattern::dashes(bad, 1.0).is_err());
        assert!(LinePattern::dashes(1.0, bad).is_err());
        assert!(LinePattern::arrows(bad).is_err());
    }
    assert!(LinePattern::dashes(f64::MAX, f64::MAX).is_err());
    assert!(LinePattern::arrows(LinePattern::CLOSEST_ARROWS - 0.1).is_err());
    let dashes = LinePattern::dashes(3.0, 2.0).expect("two lengths");
    assert_eq!((dashes.every(), dashes.mark()), (5.0, LineMark::Dash(3.0)));
    assert_eq!(dashes.backwards(), dashes);
    let arrows = LinePattern::arrows(9.0).expect("room for an arrow");
    assert_eq!(arrows.backwards().mark(), LineMark::ArrowBack);
    assert_eq!(arrows.backwards().backwards(), arrows);
}

/// Lines by another pattern are another drawing, over the same box.
#[test]
fn a_pattern_is_part_of_what_is_drawn() {
    let line = mesh(|lines| _ = lines.line([[0.0, 0.0], [9.0, 0.0]]));
    let width = || LineWidth::Local(2.0);
    let dashes = |on, off| LinePattern::dashes(on, off).expect("two lengths");
    let arrows = LinePattern::arrows(5.0).expect("room for an arrow");
    let lists = [
        drawn(&line, width(), Color::RED),
        drawn(&line, width().patterned(dashes(3.0, 2.0)), Color::RED),
        drawn(&line, width().patterned(dashes(2.0, 3.0)), Color::RED),
        drawn(&line, width().patterned(dashes(2.0, 1.0)), Color::RED),
        drawn(&line, width().patterned(arrows), Color::RED),
        drawn(&line, width().patterned(arrows.backwards()), Color::RED),
    ];
    for (at, list) in lists.iter().enumerate() {
        assert_eq!(list.bounds(), lists[0].bounds());
        for other in &lists[at + 1..] {
            assert_ne!(list.fingerprint(), other.fingerprint());
        }
    }
}
