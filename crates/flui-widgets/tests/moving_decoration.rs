//! A box whose decoration moves, as an application mounts it: to a new one by
//! [`AnimatedDecoratedBox`] and [`AnimatedContainer`], and without end by [`RepeatingDecoratedBox`].

use std::f64::consts::TAU;
use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{MotionClock, MotionOverride};
use flui_foundation::geometry::Offset;
use flui_layer::{DecorationTrack, TrackTime};
use flui_objects::{RenderAnimatedDecoratedBox, RenderContainer, RenderDecoratedBox};
use flui_painting::DrawOp;
use flui_painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
    Color, Gradient, SweepGradient,
};
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_view::environment::AnimationRegistryScope;
use flui_widgets::{
    AnimatedContainer, AnimatedDecoratedBox, Center, ColoredBox, MotionBuilder,
    RepeatingDecoratedBox, SizedBox, TickerMode,
};

/// The track that is drawn, the decoration it rests at, and the tick the window shows.
fn moving(t: &mut Tester) -> (Option<DecorationTrack>, BoxDecoration, Option<TrackTime>) {
    let mut frame = t.frame();
    let mut boxes = frame.read_all::<Mounted<RenderAnimatedDecoratedBox>, _>(|node| {
        let node = node.configuration();
        (node.drawn_track().cloned(), node.decoration().clone())
    });
    assert_eq!(boxes.len(), 1, "one box is mounted");
    let (_, (track, rest)) = boxes.remove(0);
    (track, rest, frame.shown_at())
}

/// Red in corners of `radius`, with a shadow as far under it.
fn raised(radius: f64) -> BoxDecoration {
    let shadow = BoxShadow::new(Color::BLACK, Offset::new(0.0, radius), 4.0, 0.0);
    BoxDecoration::with_color(Color::RED)
        .set_border_radius(Some(BorderRadius::circular(radius)))
        .set_box_shadow(Some(vec![shadow]))
}

fn radius(decoration: &BoxDecoration) -> f64 {
    decoration.border_radius.expect("rounded").top_left.x
}

/// Where the radius is, by the tree or by the track, and whether by the track.
fn shown(t: &mut Tester) -> (bool, f64) {
    let (track, held, now) = moving(t);
    let is_tracked = track.is_some();
    let decoration = track.map_or(held, |track| track.decoration_at(now.expect("a tick")));
    (is_tracked, radius(&decoration))
}

/// The raster side moves the decoration: one frame of the tree states the run, and one after it
/// settled lets go of it. Sent elsewhere midway it goes on from what it shows, at the speed it has.
#[test]
fn an_animated_decorated_box_states_its_motion_once() {
    let at = |to: f64| {
        let boxed = AnimatedDecoratedBox::new(raised(to)).duration(Duration::from_millis(400));
        Center::new().child(boxed.child(SizedBox::new(80.0, 60.0)))
    };
    let mut t = Tester::mount(at(4.0));
    assert_eq!(moving(&mut t).0, None);

    t.replace_root(at(24.0));
    t.pump_for(Duration::from_millis(200));
    let (track, rest, now) = moving(&mut t);
    let (track, now) = (track.expect("a track draws it"), now.expect("a tick"));
    assert_eq!((track.rest(), &rest), (&raised(24.0), &raised(24.0)));
    let made = t.frame().report().pipeline;
    assert_eq!(made.frames_produced, 0, "the raster side moves it");
    let (_, midway) = shown(&mut t);
    assert!(4.0 < midway && midway < 24.0, "{midway}");
    // What a test reads of the screen is the decoration in motion, not what the tree recorded.
    let drawn = t.frame().shown_commands();
    let corners = drawn.iter().find_map(|shown| match &shown.command.op {
        DrawOp::RRect { rrect, .. } => Some(shown.command.payload(*rrect).top_left.x),
        _ => None,
    });
    assert_eq!(corners, Some(midway));

    t.replace_root(at(4.0));
    t.pump();
    let (back, _, turned) = moving(&mut t);
    let (back, turned) = (back.expect("a track draws it"), turned.expect("a tick"));
    let speed = |track: &DecorationTrack| {
        let later = turned.saturating_add(Duration::from_millis(2));
        (radius(&track.decoration_at(later)) - radius(&track.decoration_at(turned))) / 0.002
    };
    let (was, is) = (speed(&track), speed(&back));
    assert!(was > 40.0 && (was - is).abs() < 0.4 * was, "{was}, {is}");
    assert!(now < turned);

    t.pump_for(Duration::from_millis(600));
    t.settle();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, raised(4.0)));
    t.finish();
}

/// A curve the raster side is not told is drawn by the tree, which takes a run of the raster side over
/// from what it shows.
#[test]
fn an_animated_decorated_box_moves_by_the_tree_where_no_track_can() {
    let at = |to: f64, bounces: bool| {
        let boxed = AnimatedDecoratedBox::new(raised(to))
            .duration(Duration::from_millis(400))
            .child(SizedBox::new(80.0, 60.0));
        let boxed = if bounces {
            boxed.curve(flui_animation::curves::BOUNCE_OUT)
        } else {
            boxed
        };
        Center::new().child(boxed)
    };
    let mut t = Tester::mount(at(4.0, false));
    t.replace_root(at(24.0, false));
    t.pump_for(Duration::from_millis(200));
    let (is_tracked, midway) = shown(&mut t);
    assert!(is_tracked);
    t.replace_root(at(4.0, true));
    t.pump();
    let (is_tracked, taken) = shown(&mut t);
    assert!(!is_tracked, "the tree moves it");
    assert!((taken - midway).abs() < 3.0, "{taken}, {midway}");
    t.pump_for(Duration::from_millis(600));
    t.settle();
    assert_eq!(moving(&mut t).1, raised(4.0));
    t.finish();
}

/// The decoration is painted over the child where the widget says so, moving or not.
#[test]
fn a_moving_decoration_lies_behind_its_child_or_over_it() {
    let at = |to: f64, over: bool| {
        let boxed = AnimatedDecoratedBox::new(raised(to))
            .duration(Duration::from_millis(400))
            .child(ColoredBox::new(Color::BLUE).child(SizedBox::new(80.0, 60.0)));
        Center::new().child(if over { boxed.foreground() } else { boxed })
    };
    for over in [false, true] {
        let mut t = Tester::mount(at(4.0, over));
        for to in [4.0, 24.0] {
            t.replace_root(at(to, over));
            t.pump_for(Duration::from_millis(100));
            let drawn = t.frame().shown_commands();
            let place = |is: &dyn Fn(&DrawOp) -> bool| {
                let found = drawn.iter().position(|shown| is(&shown.command.op));
                found.expect("both are drawn")
            };
            let child =
                place(&|op| matches!(op, DrawOp::Rect { paint, .. } if paint.color == Color::BLUE));
            let decoration = place(&|op| matches!(op, DrawOp::RRect { .. }));
            assert_eq!(decoration > child, over, "to {to}");
        }
        t.pump_for(Duration::from_millis(600));
        t.settle();
        t.finish();
    }
}

fn halo(turned: f64) -> BoxDecoration {
    let colors = [Color::RED, Color::GREEN, Color::RED];
    let sweep = SweepGradient::centered(colors).angles(turned, turned + TAU);
    BoxDecoration::with_gradient(Gradient::Sweep(sweep))
}

/// The raster side turns the ring for as long as it is shown, and the tree draws no frame for it.
/// Where the subtree is muted, and under reduced motion, the ring stands at its start.
#[test]
fn a_repeating_decorated_box_turns_by_a_track_without_end() {
    let turns = |seconds, moves| {
        let ring = RepeatingDecoratedBox::new(halo(0.0), halo(TAU), Duration::from_secs(seconds));
        let ring = ring.child(SizedBox::new(80.0, 80.0));
        Center::new().child(TickerMode::new(ring).enabled(moves))
    };
    let angle = |decoration: &BoxDecoration| match decoration.gradient.as_deref() {
        Some(Gradient::Sweep(sweep)) => sweep.start_angle,
        other => panic!("a sweep all the way: {other:?}"),
    };
    let mut t = Tester::mount(turns(4, true));
    let (track, rest, start) = moving(&mut t);
    let (track, start) = (track.expect("a track draws it"), start.expect("a tick"));
    assert_eq!((&rest, track.settles_at()), (&halo(0.0), TrackTime::REST));
    for (millis, turned) in [(0, 0.0), (1_000, TAU / 4.0), (6_000, TAU / 2.0)] {
        let at = start.saturating_add(Duration::from_millis(millis));
        let is = angle(&track.decoration_at(at));
        assert!((is - turned).abs() < 0.03, "after {millis} ms: {is}");
    }
    t.pump_for(Duration::from_secs(1));
    let made = t.frame().report().pipeline;
    assert_eq!(made.frames_produced, 0, "the raster side moves it");

    // Another period goes on from the angle shown.
    t.replace_root(turns(8, true));
    t.pump();
    let (slower, _, now) = moving(&mut t);
    let (slower, now) = (slower.expect("a track draws it"), now.expect("a tick"));
    let (was, is) = (
        angle(&track.decoration_at(now)),
        angle(&slower.decoration_at(now)),
    );
    assert!(was > 1.0 && (was - is).abs() < 0.1, "{was}, {is}");

    t.replace_root(turns(8, false));
    t.pump();
    assert_eq!(moving(&mut t).0, None);
    assert_eq!(moving(&mut t).1, halo(0.0));
    t.replace_root(turns(8, true));
    t.pump();
    assert!(moving(&mut t).0.is_some());
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, halo(0.0)));
    t.finish();
}

/// The tree takes the rounds over where they are as the clock leaves its own rate, and hands them
/// back, around the child the box had. A sway goes back before its round ends.
#[test]
fn a_repeating_decorated_box_keeps_its_place_and_its_child_as_the_clock_changes_pace() {
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    assert!(!driver.set_real_time(true));
    let breathes = RepeatingDecoratedBox::new(raised(0.0), raised(20.0), Duration::from_secs(2))
        .there_and_back()
        .child(ColoredBox::new(Color::BLUE).child(SizedBox::new(80.0, 60.0)));
    let view = AnimationRegistryScope::new(
        driver.animation_registry().clone(),
        Center::new().child(breathes),
    );
    let mut t = Tester::mount(view);
    let child = |t: &mut Tester| {
        let boxes = t.frame().read_all::<Mounted<RenderDecoratedBox>, _>(|_| ());
        assert_eq!(boxes.len(), 1, "one child");
        boxes[0].0.render
    };
    // Within what it moves in two frames, where it is fastest.
    let near = |(by_track, is): (bool, f64), wanted: (bool, f64)| {
        assert!(
            by_track == wanted.0 && (is - wanted.1).abs() < 1.1,
            "{by_track}, {is}"
        );
    };
    let first = child(&mut t);
    t.pump_for(Duration::from_millis(500));
    near(shown(&mut t), (true, 10.0));

    assert!(driver.set_real_time(false), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    near(shown(&mut t), (false, 10.0));
    driver.tick_all(&clock.frame(Duration::from_millis(500)));
    t.pump();
    near(shown(&mut t), (false, 20.0));

    assert!(driver.set_real_time(true), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    near(shown(&mut t), (true, 20.0));
    t.pump_for(Duration::from_millis(500));
    near(shown(&mut t), (true, 10.0));
    assert_eq!(child(&mut t), first, "the child stays mounted");
    t.finish_unchecked("a glow breathes for as long as it is mounted");
}

/// The decoration a container shows at the tick of its window, and whether a track draws it; and the
/// width of its child.
fn contained(t: &mut Tester) -> (Option<BoxDecoration>, bool, f64) {
    let mut frame = t.frame();
    let at = frame.shown_at();
    let mut boxes = frame.read_all::<Mounted<RenderContainer>, _>(|node| {
        let node = node.configuration();
        let track = node.drawn_decoration_track().cloned();
        (node.decoration().cloned(), track)
    });
    let (_, (held, track)) = boxes.pop().expect("a container");
    let child = frame
        .only::<Mounted<RenderDecoratedBox>>()
        .expect("a child");
    let width = child.rect().expect("laid out").width();
    match (track, at) {
        (Some(track), Some(at)) => (Some(track.decoration_at(at)), true, width),
        _ => (held, false, width),
    }
}

/// The raster side moves the decoration of a container, beside a width the tree moves and after it.
#[test]
fn a_container_states_the_motion_of_its_decoration_once() {
    let at = |look: Option<BoxDecoration>, width: f64| {
        let container = AnimatedContainer::new()
            .width(width)
            .height(60.0)
            .duration(Duration::from_millis(400))
            .child(ColoredBox::new(Color::BLACK));
        Center::new().child(match look {
            Some(look) => container.decoration(look),
            None => container,
        })
    };
    let mut t = Tester::mount(at(None, 80.0));
    t.replace_root(at(Some(raised(4.0)), 80.0));
    t.pump();
    let (shown, is_tracked, _) = contained(&mut t);
    assert_eq!((shown, is_tracked), (Some(raised(4.0)), false), "at once");

    t.replace_root(at(Some(raised(24.0)), 80.0));
    t.pump_for(Duration::from_millis(200));
    let (shown, is_tracked, _) = contained(&mut t);
    let midway = radius(&shown.expect("a decoration"));
    assert!(is_tracked && 4.0 < midway && midway < 24.0, "{midway}");
    assert_eq!(t.frame().report().pipeline.frames_produced, 0);

    // A width of its own leaves the run of the decoration as it was.
    t.replace_root(at(Some(raised(24.0)), 160.0));
    t.pump_for(Duration::from_millis(100));
    let (shown, is_tracked, width) = contained(&mut t);
    let later = radius(&shown.expect("a decoration"));
    assert!(is_tracked && midway < later && later < 24.0, "{later}");
    assert!(80.0 < width && width < 160.0, "{width}");
    t.pump_for(Duration::from_millis(600));
    t.settle();
    assert_eq!(contained(&mut t), (Some(raised(24.0)), false, 160.0));

    t.replace_root(at(None, 160.0));
    t.pump();
    assert_eq!(contained(&mut t), (None, false, 160.0));
    t.finish();
}

/// A border that grows insets the child, so the tree moves it, and the child with it. One that takes
/// another colour is drawn by a track.
#[test]
fn a_container_moves_its_child_with_the_border_that_insets_it() {
    let at = |color: Color, width: f64| {
        let side = BorderSide::new(color, width, BorderStyle::Solid);
        let look = BoxDecoration::with_color(Color::WHITE).set_border(Some(Border::all(side)));
        let container = AnimatedContainer::new().width(100.0).height(60.0);
        let container = container
            .duration(Duration::from_millis(400))
            .decoration(look);
        Center::new().child(container.child(ColoredBox::new(Color::BLACK)))
    };
    let mut t = Tester::mount(at(Color::RED, 2.0));
    assert_eq!(contained(&mut t).2, 96.0);
    t.replace_root(at(Color::RED, 20.0));
    t.pump_for(Duration::from_millis(200));
    let (_, is_tracked, width) = contained(&mut t);
    assert!(!is_tracked, "the tree moves it");
    assert!(62.0 < width && width < 94.0, "{width}");
    t.settle();
    assert_eq!(contained(&mut t).2, 60.0);

    t.replace_root(at(Color::BLUE, 20.0));
    t.pump_for(Duration::from_millis(200));
    let (shown, is_tracked, width) = contained(&mut t);
    let side = shown.and_then(|shown| shown.border?.top).expect("a border");
    assert!(is_tracked && side.color != Color::RED && side.color != Color::BLUE);
    assert_eq!(width, 60.0);
    t.finish();
}

/// Sent on midway, a decoration goes on from what is shown: from a track to a track where the border
/// stays as wide as it was, whatever share of the way it is at, and from a track to the tree and back
/// where it does not.
#[test]
fn a_container_sent_on_midway_goes_on_from_what_it_shows() {
    let at = |color: Color, width: f64| {
        // A share of 2 is drawn as one of 1, and is that on the way.
        let side = BorderSide::new(color, width, BorderStyle::Solid).with_stroke_align(2.0);
        let look = BoxDecoration::with_color(Color::WHITE).set_border(Some(Border::all(side)));
        let container = AnimatedContainer::new().width(100.0).height(60.0);
        let container = container
            .duration(Duration::from_millis(400))
            .decoration(look);
        Center::new().child(container.child(ColoredBox::new(Color::WHITE)))
    };
    let shown = |t: &mut Tester| {
        let (shown, is_tracked, _) = contained(t);
        let side = shown.and_then(|shown| shown.border?.top).expect("a border");
        (is_tracked, side)
    };
    let mut t = Tester::mount(at(Color::BLACK, 1.3));
    for color in [
        Color::RED,
        Color::BLUE,
        Color::GREEN,
        Color::BLACK,
        Color::RED,
    ] {
        t.replace_root(at(color, 1.3));
        for _ in 0..7 {
            t.pump_for(Duration::from_millis(16));
            let (is_tracked, side) = shown(&mut t);
            assert!(is_tracked, "towards {color:?}");
            assert_eq!(side.width, 1.3);
        }
    }
    let (_, before) = shown(&mut t);
    t.replace_root(at(Color::RED, 13.0));
    t.pump();
    let (is_tracked, after) = shown(&mut t);
    assert!(!is_tracked, "a border that grows");
    assert!(
        (after.color.red_f32() - before.color.red_f32()).abs() < 0.16,
        "{before:?}, {after:?}"
    );
    t.pump_for(Duration::from_millis(200));
    let (_, before) = shown(&mut t);
    assert!(1.3 < before.width && before.width < 13.0);
    t.replace_root(at(Color::RED, 1.3));
    t.pump();
    let (is_tracked, after) = shown(&mut t);
    assert!(
        !is_tracked && (after.width - before.width).abs() < 1.5,
        "{before:?}, {after:?}"
    );
    t.settle();
    assert_eq!(shown(&mut t).1.width, 1.3);
    t.finish();
}

/// Borders of one width that stand inside the box and around it inset the child by all of it and by
/// none, so the tree moves the way between them.
#[test]
fn a_container_moves_its_child_as_the_border_leaves_the_box() {
    let at = |align: f64| {
        let side = BorderSide::new(Color::RED, 10.0, BorderStyle::Solid).with_stroke_align(align);
        let look = BoxDecoration::new().set_border(Some(Border::all(side)));
        let container = AnimatedContainer::new().width(100.0).height(60.0);
        let container = container
            .duration(Duration::from_millis(400))
            .decoration(look);
        Center::new().child(container.child(ColoredBox::new(Color::BLACK)))
    };
    let mut t = Tester::mount(at(0.0));
    let inside = contained(&mut t).2;
    t.replace_root(at(1.0));
    t.pump_for(Duration::from_millis(200));
    let (_, is_tracked, midway) = contained(&mut t);
    t.settle();
    let outside = contained(&mut t).2;
    let (least, most) = (inside.min(outside), inside.max(outside));
    assert!(
        !is_tracked && least < midway && midway < most,
        "{inside}, {midway}, {outside}"
    );
    t.finish();
}
