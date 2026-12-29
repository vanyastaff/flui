//! [`MeshGradientBox`] as an application mounts it: around its child, and moved from one gradient to
//! another by [`AnimatedLerp`] and by [`AnimatedMeshGradient`].

use std::time::Duration;

use flui_foundation::geometry::{Point, Size};
use flui_layer::{MeshTrack, TrackTime};
use flui_objects::{RenderAnimatedMeshGradient, RenderMeshGradient};
use flui_painting::styling::{Color, MeshGradient};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_widgets::{
    AnimatedLerp, AnimatedMeshGradient, Center, MeshGradientBox, MotionBuilder, SizedBox,
};

fn mesh(middle: Point<f64>) -> MeshGradient {
    MeshGradient::try_even(3, [Color::RED; 9])
        .expect("a grid of 3 by 3")
        .with_point_at(1, 1, middle)
}

/// The size of the box, and where the middle point of its gradient stands.
fn shown(t: &mut Tester) -> (Option<Size>, Point<f64>) {
    let boxes = t
        .frame()
        .read_all::<Mounted<RenderMeshGradient>, _>(|node| {
            node.configuration().mesh().points()[4].at
        });
    let [(geometry, middle)] = &boxes[..] else {
        panic!("one gradient is mounted");
    };
    (geometry.size, *middle)
}

#[test]
fn a_mesh_gradient_moves_around_its_child() {
    let at = |middle: Point<f64>| {
        let moved = AnimatedLerp::new(mesh(middle), |mesh: &MeshGradient| {
            MeshGradientBox::new(mesh.clone()).child(SizedBox::new(40.0, 20.0))
        });
        Center::new().child(moved.duration(Duration::from_millis(100)))
    };
    let (from, to) = (Point::new(0.25, 0.5), Point::new(0.75, 0.5));
    let size = Some(Size::new(40.0, 20.0));
    let mut t = Tester::mount(at(from));
    assert_eq!(shown(&mut t), (size, from));

    t.replace_root(at(to));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(50));
    let (_, middle) = shown(&mut t);
    assert!(from.x < middle.x && middle.x < to.x, "{middle:?}");
    t.pump_for(Duration::from_millis(200));
    assert_eq!(shown(&mut t), (size, to));
    t.finish();
}

/// The track that is drawn, the mesh it rests at, and the tick the window shows.
fn moving(t: &mut Tester) -> (Option<MeshTrack>, MeshGradient, Option<TrackTime>) {
    let mut frame = t.frame();
    let mut boxes = frame.read_all::<Mounted<RenderAnimatedMeshGradient>, _>(|node| {
        let node = node.configuration();
        (node.drawn_track().cloned(), node.mesh().clone())
    });
    assert_eq!(boxes.len(), 1, "one gradient is mounted");
    let (_, (track, rest)) = boxes.remove(0);
    (track, rest, frame.shown_at())
}

const FROM: Point<f64> = Point::new(0.25, 0.5);
const TO: Point<f64> = Point::new(0.75, 0.5);

/// The raster side moves the mesh: one frame of the tree states the run, and one after it settled
/// lets go of it. Sent elsewhere midway, the points go on from where they are.
#[test]
fn an_animated_mesh_gradient_states_its_motion_once() {
    let at = |middle: Point<f64>| {
        Center::new().child(
            AnimatedMeshGradient::new(mesh(middle))
                .duration(Duration::from_millis(400))
                .child(SizedBox::new(40.0, 20.0)),
        )
    };
    let middle = |track: &MeshTrack, at| track.mesh_at(at).points()[4].at;
    let mut t = Tester::mount(at(FROM));
    assert_eq!(moving(&mut t).0, None);

    t.replace_root(at(TO));
    t.pump_for(Duration::from_millis(200));
    let (track, rest, now) = moving(&mut t);
    let (track, now) = (track.expect("a track draws it"), now.expect("a tick"));
    assert_eq!((track.rest(), &rest), (&mesh(TO), &mesh(TO)));
    let shown = middle(&track, now);
    assert!(FROM.x < shown.x && shown.x < TO.x, "{shown:?}");

    t.replace_root(at(FROM));
    t.pump();
    let (back, _, _) = moving(&mut t);
    let back = back.expect("a track draws it");
    let goes_on = middle(&back, now.saturating_add(Duration::from_millis(1)));
    assert!((goes_on.x - shown.x).abs() < 0.02, "{shown:?}, {goes_on:?}");

    t.pump_for(Duration::from_millis(600));
    t.settle();
    assert_eq!(moving(&mut t), (None, mesh(FROM), moving(&mut t).2));
    t.finish();
}

/// A curve the raster side is not told is drawn by the tree, and a mesh of another grid is shown at
/// once.
#[test]
fn an_animated_mesh_gradient_moves_by_the_tree_where_no_track_can() {
    let at = |mesh: MeshGradient| {
        Center::new().child(
            AnimatedMeshGradient::new(mesh)
                .duration(Duration::from_millis(100))
                .curve(flui_animation::curves::BOUNCE_OUT)
                .child(SizedBox::new(40.0, 20.0)),
        )
    };
    let mut t = Tester::mount(at(mesh(FROM)));
    t.replace_root(at(mesh(TO)));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(30));
    let (track, shown, _) = moving(&mut t);
    assert_eq!(track, None);
    let x = shown.points()[4].at.x;
    assert!(FROM.x < x && x < TO.x, "{x}");
    t.pump_for(Duration::from_millis(200));
    assert_eq!(moving(&mut t).1, mesh(TO));

    let square = MeshGradient::try_even(2, [Color::BLUE; 4]).expect("a grid of 2 by 2");
    t.replace_root(at(square.clone()));
    t.pump();
    assert_eq!(moving(&mut t).1, square);
    t.finish();
}
