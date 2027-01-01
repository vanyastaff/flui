//! [`MeshGradientBox`] as an application mounts it: around its child, and moved from one gradient to
//! another by [`AnimatedLerp`] and by [`AnimatedMeshGradient`].

use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{MotionClock, MotionOverride};
use flui_foundation::geometry::{Point, Size};
use flui_layer::{MeshTrack, TrackTime};
use flui_objects::{RenderAnimatedMeshGradient, RenderDecoratedBox, RenderMeshGradient};
use flui_painting::styling::{Color, MeshGradient};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_view::environment::AnimationRegistryScope;
use flui_widgets::{
    AnimatedLerp, AnimatedMeshGradient, Center, ColoredBox, DriftingMeshGradient, MeshGradientBox,
    MotionBuilder, SizedBox, TickerMode,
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
    let made = t.frame().report().pipeline;
    assert_eq!(made.frames_produced, 0, "the raster side moves it");
    let shown = middle(&track, now);
    assert!(FROM.x < shown.x && shown.x < TO.x, "{shown:?}");

    t.replace_root(at(FROM));
    t.pump();
    let (back, _, turned) = moving(&mut t);
    let (back, turned) = (back.expect("a track draws it"), turned.expect("a tick"));
    let speed = |track: &MeshTrack| {
        let later = turned.saturating_add(Duration::from_millis(2));
        (middle(track, later).x - middle(track, turned).x) / 0.002
    };
    assert!((middle(&back, turned).x - middle(&track, turned).x).abs() < 0.02);
    let (was, is) = (speed(&track), speed(&back));
    assert!(was > 1.0 && (was - is).abs() < 0.4 * was, "{was}, {is}");

    t.pump_for(Duration::from_millis(600));
    t.settle();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, mesh(FROM)));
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

/// The raster side sways the mesh for as long as it is shown, each sway by its own period, and the
/// tree draws no frame for it. Where the subtree is muted the mesh stands at rest.
#[test]
fn a_drifting_mesh_gradient_sways_by_a_track_without_end() {
    let seconds = Duration::from_secs;
    let drifts = |first, moves| {
        let drifting = DriftingMeshGradient::new(mesh(FROM))
            .sway(mesh(TO), seconds(first))
            .sway(mesh(Point::new(0.25, 0.9)), seconds(3))
            .child(SizedBox::new(40.0, 20.0));
        Center::new().child(TickerMode::new(drifting).enabled(moves))
    };
    let mut t = Tester::mount(drifts(2, true));
    let (track, rest, start) = moving(&mut t);
    let (track, start) = (track.expect("a track draws it"), start.expect("a tick"));
    assert_eq!((&rest, track.settles_at()), (&mesh(FROM), TrackTime::REST));

    // What a test reads of the screen is the mesh in motion, not the one its command holds.
    t.pump_for(Duration::from_millis(400));
    let now = moving(&mut t).2.expect("a tick");
    let commands = t.frame().shown_commands();
    let shown: Vec<_> = commands
        .iter()
        .filter_map(|shown| shown.mesh.as_ref())
        .collect();
    assert_eq!(shown, [&track.mesh_at(now)]);

    // A round of both at once takes six seconds.
    let at = |track: &MeshTrack, millis| {
        let at = start.saturating_add(Duration::from_millis(millis));
        track.mesh_at(at).points()[4].at
    };
    let near = |is: Point<f64>, x: f64, y: f64| (is.x - x).abs() < 0.02 && (is.y - y).abs() < 0.02;
    let shown = [0, 1_000, 1_500, 6_000].map(|millis| at(&track, millis));
    assert!(near(shown[0], 0.25, 0.5), "{shown:?}");
    assert!(near(shown[1], 0.75, 0.8), "{shown:?}");
    assert!(near(shown[2], 0.5, 0.9), "{shown:?}");
    assert!(near(shown[3], 0.25, 0.5), "{shown:?}");

    // A sway of another period goes on from where it is, and the other is as it was.
    t.pump_for(Duration::from_millis(600));
    let made = t.frame().report().pipeline;
    assert_eq!(made.frames_produced, 0, "the raster side moves it");
    t.replace_root(drifts(4, true));
    t.pump();
    let slower = moving(&mut t).0.expect("a track draws it");
    let (was, is) = (at(&track, 1_100), at(&slower, 1_100));
    assert!(
        (was.x - is.x).abs() < 0.06 && (was.y - is.y).abs() < 0.02,
        "{was:?}, {is:?}"
    );
    assert!(
        at(&slower, 2_000).x > 0.45,
        "half a round of four seconds is ahead"
    );

    t.replace_root(drifts(4, false));
    t.pump();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, mesh(FROM)));
    t.finish();
}

/// The tree takes the sways over where they are as the clock leaves its own rate, and hands them back,
/// around the child it had. The clock's frames alone move them then.
#[test]
fn a_drifting_mesh_gradient_keeps_its_place_and_its_child_as_the_clock_changes_pace() {
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    assert!(!driver.set_real_time(true));
    let drifting = DriftingMeshGradient::new(mesh(FROM))
        .sway(mesh(TO), Duration::from_secs(2))
        .sway(mesh(Point::new(0.25, 0.9)), Duration::from_secs(4))
        .child(ColoredBox::new(Color::BLUE).child(SizedBox::new(40.0, 20.0)));
    let view = AnimationRegistryScope::new(
        driver.animation_registry().clone(),
        Center::new().child(drifting),
    );
    let mut t = Tester::mount(view);
    let child = |t: &mut Tester| {
        let boxes = t.frame().read_all::<Mounted<RenderDecoratedBox>, _>(|_| ());
        assert_eq!(boxes.len(), 1, "one child");
        boxes[0].0.render
    };
    // Where the middle is, by the tree or by the track.
    let middle = |t: &mut Tester| {
        let (track, mesh, now) = moving(t);
        let is_tracked = track.is_some();
        let mesh = track.map_or(mesh, |track| track.mesh_at(now.expect("a tick")));
        (is_tracked, mesh.points()[4].at)
    };
    let near = |is: Point<f64>, x: f64, y: f64| {
        assert!((is.x - x).abs() < 0.03 && (is.y - y).abs() < 0.03, "{is:?}");
    };
    let first = child(&mut t);
    t.pump_for(Duration::from_millis(500));
    let (is_tracked, at) = middle(&mut t);
    assert!(is_tracked);
    near(at, 0.5, 0.5 + 0.4 * 0.146);

    assert!(driver.set_real_time(false), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    let (is_tracked, at) = middle(&mut t);
    assert!(!is_tracked, "the tree moves it");
    near(at, 0.5, 0.5 + 0.4 * 0.146);
    driver.tick_all(&clock.frame(Duration::from_millis(500)));
    t.pump();
    near(middle(&mut t).1, 0.75, 0.7);
    assert_eq!(child(&mut t), first, "the child stays mounted");

    assert!(driver.set_real_time(true), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    let (is_tracked, at) = middle(&mut t);
    assert!(is_tracked, "back on the raster side");
    near(at, 0.75, 0.7);
    assert_eq!(child(&mut t), first, "the child stays mounted");
    t.finish_unchecked("a mesh drifts for as long as it is mounted");
}

/// Sways come and go beside those that run, and reduced motion holds the mesh at rest.
#[test]
fn a_drifting_mesh_gradient_takes_and_drops_sways() {
    let drifts = |sways: &[(Point<f64>, u64)]| {
        let drifting = DriftingMeshGradient::new(mesh(FROM)).child(SizedBox::new(40.0, 20.0));
        let sways = sways.iter().fold(drifting, |drifting, (to, period)| {
            drifting.sway(mesh(*to), Duration::from_secs(*period))
        });
        Center::new().child(sways)
    };
    let up = Point::new(0.25, 0.9);
    let mut t = Tester::mount(drifts(&[(TO, 2)]));
    let start = moving(&mut t).2.expect("a tick");
    let at = |track: &MeshTrack, millis| {
        track
            .mesh_at(start.saturating_add(Duration::from_millis(millis)))
            .points()[4]
            .at
    };
    let one = moving(&mut t).0.expect("a track draws it");
    t.pump_for(Duration::from_millis(500));
    t.replace_root(drifts(&[(TO, 2), (up, 3)]));
    t.pump();
    let two = moving(&mut t).0.expect("a track draws it");
    let (was, is) = (at(&one, 1_000), at(&two, 1_000));
    assert!(
        (was.x - is.x).abs() < 0.02 && is.y > was.y + 0.05,
        "{was:?}, {is:?}"
    );
    t.replace_root(drifts(&[(TO, 2)]));
    t.pump();
    let back = moving(&mut t).0.expect("a track draws it");
    let is = at(&back, 1_000);
    assert!(
        (was.x - is.x).abs() < 0.02 && (is.y - 0.5).abs() < 1e-9,
        "{was:?}, {is:?}"
    );

    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, mesh(FROM)));
    t.finish();
}

/// A run the raster side draws is taken over by the tree from the mesh shown, for a curve the raster
/// side is not told.
#[test]
fn an_animated_mesh_gradient_is_taken_over_by_the_tree() {
    let at = |middle: Point<f64>, curve: bool| {
        let gradient = AnimatedMeshGradient::new(mesh(middle))
            .duration(Duration::from_millis(400))
            .child(SizedBox::new(40.0, 20.0));
        let gradient = if curve {
            gradient.curve(flui_animation::curves::BOUNCE_OUT)
        } else {
            gradient
        };
        Center::new().child(gradient)
    };
    let mut t = Tester::mount(at(FROM, false));
    t.replace_root(at(TO, false));
    t.pump_for(Duration::from_millis(200));
    let (track, _, now) = moving(&mut t);
    let shown = track
        .expect("a track draws it")
        .mesh_at(now.expect("a tick"))
        .points()[4]
        .at
        .x;
    t.replace_root(at(FROM, true));
    t.pump();
    let (track, mesh, _) = moving(&mut t);
    assert_eq!(track, None);
    let goes_on = mesh.points()[4].at.x;
    assert!(
        FROM.x < goes_on && (goes_on - shown).abs() < 0.06,
        "{shown}, {goes_on}"
    );
    t.pump_for(Duration::from_millis(600));
    assert_eq!(moving(&mut t).1.points()[4].at, FROM);
    t.finish();
}
