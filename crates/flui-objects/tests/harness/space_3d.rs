//! Rows of `RenderSpace3d` (ADR-0591): its planes are drawn from the farthest and hit from the
//! nearest, where they are drawn; a hidden back is neither; and a turn lays nothing out.

use std::f64::consts::{FRAC_PI_2, PI};

use super::overflow_bar::{assert_line, with_baseline};
use flui_foundation::geometry::{EdgeInsets, Matrix4, Point, Rect, Size};
use flui_layer::{Layer, PlanePart};
use flui_objects::{
    BackFace, Placement3d, RenderColoredBox, RenderPadding, RenderSpace3d, RenderTransform,
};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, box_node, inspect, update_render_object,
};
use flui_rendering::traits::{Motion, TextBaseline};

const COLORS: [Color; 3] = [Color::RED, Color::GREEN, Color::BLUE];
const PLANES: [fn(f64, f64) -> RenderColoredBox; 3] = [
    RenderColoredBox::red,
    RenderColoredBox::green,
    RenderColoredBox::blue,
];
const NAMES: [&str; 3] = ["0", "1", "2"];

fn shown(pose: Matrix4) -> Placement3d {
    Placement3d::new(pose, BackFace::Mirrored)
}

fn away(z: f64) -> Matrix4 {
    Matrix4::translation(0.0, 0.0, z)
}

/// A space of a plane for each of `planes`, under a camera 600 px away.
fn space(planes: &[(Placement3d, Size)]) -> FrameRun {
    let places = planes.iter().map(|(place, _)| *place).collect();
    let mut node = box_node(RenderSpace3d::new(places).with_perspective(Some(600.0)));
    for (index, (_, size)) in planes.iter().enumerate() {
        let plane = PLANES[index](size.width, size.height);
        node = node.child(box_node(plane).label(NAMES[index]));
    }
    RenderTester::mount(node)
        .with_constraints(BoxConstraints::loose(Size::new(400.0, 400.0)))
        .run_frame()
}

/// The planes by their place in the list, as the frame draws them.
fn drawn(run: &FrameRun) -> Vec<usize> {
    let list = run.draw_list();
    let colors = list
        .commands()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => COLORS.iter().position(|color| *color == paint.color),
            _ => None,
        });
    colors.collect()
}

/// The places of the parts of each plane that is drawn in parts.
fn parts(run: &FrameRun) -> Vec<Vec<u32>> {
    let tree = run.layer_tree().expect("a painted frame");
    let planes = tree.iter().filter_map(|(_, node)| match node.layer() {
        Layer::Crossing(layer) if !layer.is_space() => Some(layer.parts()),
        _ => None,
    });
    let places = planes.map(|parts| parts.iter().map(PlanePart::place).collect());
    places.collect()
}

/// Which plane a pointer at the point meets.
fn hit(run: &FrameRun, x: f64, y: f64) -> Option<usize> {
    let first = run.hit_first(x, y)?;
    (0..3).find(|&index| run.try_id(NAMES[index]) == Some(first))
}

fn turn(run: &mut FrameRun, next: RenderSpace3d) -> RenderUpdateImpact {
    let (root, mut next) = (run.root(), Some(next));
    let mut asked = RenderUpdateImpact::NONE;
    update_render_object::<RenderSpace3d>(run.owner_mut(), root, |space| {
        asked = space.set_space(next.take().expect("once"));
        asked
    });
    run.pump();
    asked
}

pub(super) fn harness_space_3d_draws_its_planes_from_the_farthest_and_hits_the_nearest() {
    let size = Size::new(100.0, 60.0);
    let mut run = space(&[
        (shown(away(20.0)), size),
        (shown(away(-20.0)), size),
        (shown(away(0.0)), size),
    ]);
    assert_eq!(
        run.box_geometry(run.root()),
        size,
        "a pose does not lay out"
    );
    assert_eq!(drawn(&run), [1, 2, 0]);
    assert_eq!(hit(&run, 50.0, 30.0), Some(0));
    let met = [run.id("0"), run.root()];
    assert_eq!(run.hit(50.0, 30.0), met, "the planes behind it are not met");

    // Turned to its back, the nearest is the farthest.
    let places = [20.0, -20.0, 0.0].map(|z| shown(away(z))).to_vec();
    let turned = || {
        RenderSpace3d::new(places.clone())
            .with_perspective(Some(600.0))
            .with_pose(Matrix4::rotation_y(PI))
    };
    let moved = RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS;
    assert_eq!(turn(&mut run, turned()), moved);
    assert_eq!(drawn(&run), [0, 2, 1]);
    assert_eq!(hit(&run, 50.0, 30.0), Some(1));

    assert_eq!(turn(&mut run, turned()), RenderUpdateImpact::NONE);
    let under_way = turned().with_motion(Motion::when(true));
    assert_eq!(turn(&mut run, under_way), RenderUpdateImpact::PAINT);
}

/// A narrow plane stands before the far end of a wide one that leans. The middle of the wide one is
/// nearer, and it is behind.
pub(super) fn harness_space_3d_draws_a_wide_plane_behind_a_narrow_one_first() {
    let lean = Matrix4::rotation_y(0.6);
    let narrow = lean * Matrix4::translation(110.0, 0.0, 6.0);
    let run = space(&[
        (shown(narrow), Size::new(40.0, 40.0)),
        (shown(lean), Size::new(300.0, 80.0)),
    ]);
    assert_eq!(drawn(&run), [1, 0]);
    let seen = run
        .owner()
        .transform_to(run.id("0"), run.root())
        .expect("a place")
        .project_plane_point(20.0, 20.0)
        .expect("in front of the camera");
    assert_eq!(hit(&run, seen.0, seen.1), Some(0));
}

/// The two sides of a card that flips.
pub(super) fn harness_space_3d_neither_draws_nor_hits_a_hidden_back() {
    let size = Size::new(100.0, 60.0);
    let back = Placement3d::new(Matrix4::rotation_y(PI), BackFace::Hidden);
    let front = Placement3d::new(Matrix4::IDENTITY, BackFace::Hidden);
    let mut run = space(&[(front, size), (back, size)]);
    let at = |angle: f64| {
        RenderSpace3d::new(vec![front, back])
            .with_perspective(Some(600.0))
            .with_pose(Matrix4::rotation_y(angle))
    };
    for (angle, side) in [
        (FRAC_PI_2 - 0.2, 0),
        (FRAC_PI_2 + 0.2, 1),
        (PI, 1),
        (1.5 * PI + 0.2, 0),
        (0.0, 0),
    ] {
        let _ = turn(&mut run, at(angle));
        assert_eq!(drawn(&run), [side], "{angle}");
        assert_eq!(hit(&run, 50.0, 30.0), Some(side), "{angle}");
    }
    // From behind, and with nothing on the back, there is nothing.
    let alone = RenderSpace3d::new(vec![front, front]).with_pose(Matrix4::rotation_y(PI));
    let _ = turn(&mut run, alone);
    assert_eq!(drawn(&run), [0_usize; 0]);
    assert_eq!(hit(&run, 50.0, 30.0), None);
}

/// What a coordinate query answers is where the plane is drawn, and a hit there reads the point of the
/// plane under it: one smaller than the space, out of its middle.
pub(super) fn harness_space_3d_answers_where_a_plane_is_drawn() {
    let pose = Matrix4::rotation_y(0.5) * Matrix4::translation(30.0, 0.0, 90.0);
    let run = space(&[
        (shown(away(-50.0)), Size::new(200.0, 100.0)),
        (shown(pose), Size::new(40.0, 20.0)),
    ]);
    let plane = run.id("1");
    let to_root = run
        .owner()
        .transform_to(plane, run.root())
        .expect("a place");
    // By hand: the corner (-20, -10) of the plane about its middle.
    let [x, y, z] = pose.transform_point3([-20.0, -10.0, 0.0]);
    let nearer = 1.0 - z / 600.0;
    let expected = (100.0 + x / nearer, 50.0 + y / nearer);
    let corner = to_root.project_plane_point(0.0, 0.0).expect("in front");
    assert!(
        (corner.0 - expected.0).hypot(corner.1 - expected.1) < 1e-9,
        "{corner:?}"
    );

    let list = run.draw_list();
    let [rect] = list.rects_of(COLORS[1])[..] else {
        panic!("it is drawn once");
    };
    let whole = Rect::from_origin_size(Point::ZERO, Size::new(40.0, 20.0));
    let answered = to_root.transform_rect(&whole);
    assert!(
        (rect.left() - answered.left()).abs() < 1e-6,
        "{rect:?} {answered:?}"
    );
    assert!(
        (rect.bottom() - answered.bottom()).abs() < 1e-6,
        "{rect:?} {answered:?}"
    );

    let (x, y) = to_root.project_plane_point(3.0, 4.0).expect("in front");
    let path = run.hit_with_transforms(x, y);
    let (_, transform) = path.iter().find(|(id, _)| *id == plane).expect("it is hit");
    let read = inspect::localize_hit_point(transform.expect("recorded"), x, y).expect("a point");
    assert!((read.dx - 3.0).hypot(read.dy - 4.0) < 1e-9, "{read:?}");
}

/// A plane that turned out past the box of the space is hit there, as a tilted card is.
pub(super) fn harness_space_3d_is_hit_on_a_plane_past_its_box() {
    let size = Size::new(40.0, 40.0);
    let run = space(&[(shown(Matrix4::translation(100.0, 0.0, 0.0)), size)]);
    assert_eq!(hit(&run, 120.0, 20.0), Some(0));
    assert_eq!(hit(&run, 20.0, 20.0), None);
}

/// More children than places stand in the middle.
pub(super) fn harness_space_3d_stands_a_plane_with_no_place_in_the_middle() {
    let node = box_node(RenderSpace3d::new(Vec::new()))
        .child(box_node(RenderColoredBox::red(80.0, 40.0)).label("0"))
        .child(box_node(RenderColoredBox::green(20.0, 20.0)).label("1"));
    let run = RenderTester::mount(node)
        .with_constraints(BoxConstraints::loose(Size::new(400.0, 400.0)))
        .run_frame();
    let small = run.draw_list().rects_of(COLORS[1]);
    assert_eq!(small, [Rect::from_ltrb(30.0, 10.0, 50.0, 30.0)]);
    assert_eq!(hit(&run, 40.0, 20.0), Some(1));
    assert_eq!(hit(&run, 5.0, 5.0), Some(0));
}

/// Two pages through each other along an upright line: each is nearer on its own side of it, and is
/// hit there. A turn about Y brings the left side of a plane nearer.
pub(super) fn harness_space_3d_shows_each_of_two_that_cross_where_it_is_nearer() {
    let size = Size::new(100.0, 60.0);
    let mut run = space(&[
        (shown(Matrix4::rotation_y(0.6)), size),
        (shown(Matrix4::rotation_y(-0.6)), size),
    ]);
    // One is drawn whole, between two parts of the other, and each stands in the scene once.
    let places = parts(&run);
    assert_eq!(places, [vec![0, 2], vec![1]]);
    assert_eq!(drawn(&run).len(), 2);
    assert_eq!(hit(&run, 30.0, 30.0), Some(0));
    assert_eq!(hit(&run, 70.0, 30.0), Some(1));

    let apart = [shown(away(1.0)), shown(away(0.0))].to_vec();
    let _ = turn(
        &mut run,
        RenderSpace3d::new(apart).with_perspective(Some(600.0)),
    );
    assert_eq!(drawn(&run), [1, 0], "they are whole again");
    assert_eq!(parts(&run), [[0_u32; 0]; 0]);
}

/// A space stands in a line of text by the highest baseline of its planes, each in the middle of the space;
/// how a plane is turned changes nothing.
pub(super) fn harness_space_3d_has_the_highest_baseline_of_its_planes() {
    let places = vec![
        shown(away(20.0)),
        shown(Matrix4::rotation_y(0.6)),
        shown(away(0.0)),
    ];
    let space = || {
        box_node(RenderSpace3d::new(places.clone()).with_perspective(Some(600.0)))
            .child(with_baseline(30.0, 60.0, Some(50.0)))
            .child(with_baseline(40.0, 40.0, Some(12.0)))
            .child(with_baseline(20.0, 10.0, None))
    };
    let loose = BoxConstraints::loose(Size::new(400.0, 400.0));
    // The second lies 10 down in a space 60 high.
    assert_line(
        "three",
        space(),
        loose,
        TextBaseline::Alphabetic,
        Some(22.0),
    );
    assert_line("three", space(), loose, TextBaseline::Ideographic, None);
}

/// The boxes the layers with a camera state, which say how large each plane is drawn.
fn extents(run: &FrameRun) -> Vec<Option<Rect>> {
    let tree = run.layer_tree().expect("a painted frame");
    let turned = tree.iter().filter_map(|(_, node)| match node.layer() {
        Layer::Transform(layer) if layer.transform().has_perspective_row() => Some(layer.extent()),
        _ => None,
    });
    turned.collect()
}

/// Every layer with a camera states the box of what it holds, in its own space: a plane of a space
/// the plane, where it lies in the space, and a turned node its own.
pub(super) fn harness_space_3d_states_the_box_of_each_plane() {
    let lean = Matrix4::rotation_y(0.3);
    let sizes = [Size::new(40.0, 20.0), Size::new(100.0, 60.0)];
    let mut run = space(&sizes.map(|size| (shown(lean), size)));
    let boxes = [
        Rect::from_xywh(30.0, 20.0, 40.0, 20.0),
        Rect::from_xywh(0.0, 0.0, 100.0, 60.0),
    ];
    let mut stated = extents(&run);
    stated.sort_by(|one, other| {
        other
            .map(|it| it.left())
            .partial_cmp(&one.map(|it| it.left()))
            .expect("finite")
    });
    assert_eq!(stated, boxes.map(Some));
    let two = RenderSpace3d::new(vec![shown(lean); 2]).with_perspective(None);
    let _ = turn(&mut run, two);
    assert_eq!(extents(&run), [], "no camera, no box");

    let camera = Matrix4::camera_at(600.0) * lean;
    let turned = box_node(Mounted::new(RenderTransform::new(camera)));
    let padded = Mounted::new(RenderPadding::new(EdgeInsets::all(8.0)));
    let run = RenderTester::mount(
        box_node(padded).child(turned.child(box_node(RenderColoredBox::red(40.0, 20.0)))),
    )
    .with_constraints(BoxConstraints::loose(Size::new(400.0, 400.0)))
    .run_frame();
    assert_eq!(extents(&run), [Some(Rect::from_xywh(8.0, 8.0, 40.0, 20.0))]);
}
