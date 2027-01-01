//! `Effects`, `Transition`, `Animate` and `AnimatedSwitcher`: the timeline
//! arithmetic as a pure table, and every trigger and switch through a mounted
//! tree, read back from the laid-out opacity and the composed transform of the
//! child. `Shimmer` and `Skeleton`: the shared band read back from the painted
//! gradients.
//!
//! A row mounts the tree on the scenario tester, whose first frame anchors a run started on
//! mount; after a root replacement the next frame does. The child is a [`probe`], so its
//! matrix into the window is the composed transform of the stages above it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{
    Animation, AnimationController, MotionClock, MotionOverride, Stagger, StaggerOrigin, curves,
};
use flui_foundation::geometry::{Matrix4, Offset, Point, Size};
use flui_objects::TranslationFraction;
use flui_objects::{RenderAnimatedOpacity, RenderSemanticsAnnotations, ShimmerBand};
use flui_painting::Alignment;
use flui_painting::DrawOp;
use flui_painting::paint::Shader;
use flui_painting::styling::Color;
use flui_protocol::wire::Role as WireRole;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::{Tester, find};
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, IntoView, ViewExt};
use flui_widgets::{Animate, AnimateExt, Effect, Effects, Shimmer, Skeleton, Transition, Trigger};
use flui_widgets::{
    AnimatedSwitcher, ColoredBox, Column, MotionScope, RepeatingMotion, Row, Semantics, SizedBox,
    Text, TickerMode,
};

/// The animated child's side.
const SIDE: f64 = 40.0;

/// The name of the animated child.
const CHILD: &str = "child";

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// `child`, named `name` so that [`to_window`] finds it.
fn probe(name: &'static str, child: impl IntoView) -> Semantics {
    Semantics::new().identifier(name).child(child)
}

fn child() -> Semantics {
    probe(CHILD, SizedBox::new(SIDE, SIDE))
}

/// Linear 100 ms entries, so a sample's expected value is its elapsed share.
fn linear(duration: u64) -> Effects {
    Effects::new().duration(ms(duration)).curve(curves::LINEAR)
}

/// `view` laid out under loose 400 × 400 constraints at the window's top-left corner.
fn shown(view: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(400.0, 400.0)).child(view)
}

fn mount(view: impl IntoView) -> Tester {
    Tester::mount(shown(view))
}

/// The fade stages in the frame, in tree order, with their opacity.
fn fades(t: &mut Tester) -> Vec<(RenderGeometry, f64)> {
    t.frame()
        .read_all::<Mounted<RenderAnimatedOpacity>, f64>(|fade| fade.configuration().opacity())
}

/// The single animated opacity in the tree.
fn opacity(t: &mut Tester) -> f64 {
    let fades = fades(t);
    let [(_, opacity)] = fades.as_slice() else {
        panic!("one fade stage expected, found {}", fades.len());
    };
    *opacity
}

/// The matrices into the window of every view [`probe`] named `name`.
fn probes(t: &mut Tester, name: &str) -> Vec<Matrix4> {
    t.frame()
        .read_all::<Mounted<RenderSemanticsAnnotations>, Option<String>>(|annotations| {
            annotations
                .configuration()
                .configuration()
                .identifier()
                .map(str::to_owned)
        })
        .into_iter()
        .filter(|(_, identifier)| identifier.as_deref() == Some(name))
        .map(|(geometry, _)| geometry.to_window.expect("the probe is laid out"))
        .collect()
}

/// The matrix into the window of the one view [`probe`] named `name`.
fn to_window(t: &mut Tester, name: &str) -> Matrix4 {
    let matrices = probes(t, name);
    let [matrix] = matrices.as_slice() else {
        panic!("one {name} expected, found {}", matrices.len());
    };
    *matrix
}

/// Where the composed stages map the child's local point `(x, y)` in the
/// window, whose origin the mounted tree's top-left corner stands at.
fn map(t: &mut Tester, (x, y): (f64, f64)) -> (f64, f64) {
    to_window(t, CHILD).transform_point(x, y)
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: expected {expected} ± {tolerance}, got {actual}"
    );
}

/// Entries inherit delay, duration and curve; `then` moves the base to the
/// previous end; the stagger shifts the whole timeline; the total is the
/// latest end, not the last entry's.
#[test]
pub(crate) fn effects_timeline_places_each_entry() {
    let stagger = Stagger::new(ms(30), StaggerOrigin::First);
    // (case, timeline, expected spans in ms, expected total in ms)
    type Row = (&'static str, Effects, &'static [(u64, u64)], u64);
    let rows: [Row; 9] = [
        ("empty", Effects::new(), &[], 0),
        ("default timing", Effects::new().fade_in(), &[(0, 200)], 200),
        (
            "duration carries to later entries",
            Effects::new().duration(ms(300)).fade_in().slide_y(0.2),
            &[(0, 300), (0, 300)],
            300,
        ),
        (
            "delay carries to later entries",
            Effects::new().delay(ms(100)).fade_in().scale(0.9),
            &[(100, 300), (100, 300)],
            300,
        ),
        (
            "then starts at the previous end",
            Effects::new().duration(ms(300)).fade_in().then().scale(0.9),
            &[(0, 300), (300, 600)],
            600,
        ),
        (
            "then resets the delay and keeps the duration",
            Effects::new()
                .delay(ms(50))
                .duration(ms(100))
                .fade_in()
                .then()
                .scale(0.9)
                .delay(ms(10))
                .rotate(0.25),
            &[(50, 150), (150, 250), (160, 260)],
            260,
        ),
        (
            "then before any entry keeps the start",
            Effects::new().then().fade_in(),
            &[(0, 200)],
            200,
        ),
        (
            "total is the latest end",
            Effects::new()
                .duration(ms(500))
                .fade_in()
                .duration(ms(100))
                .delay(ms(50))
                .scale(0.9),
            &[(0, 500), (50, 150)],
            500,
        ),
        (
            "stagger delays every entry",
            Effects::new()
                .duration(ms(100))
                .fade_in()
                .then()
                .scale(0.9)
                .stagger(stagger, 2, 5),
            &[(60, 160), (160, 260)],
            260,
        ),
    ];
    for (name, effects, spans, total) in rows {
        let expected: Vec<_> = spans.iter().map(|&(a, b)| ms(a)..ms(b)).collect();
        assert_eq!(
            effects.spans().collect::<Vec<_>>(),
            expected,
            "{name}: spans"
        );
        assert_eq!(effects.total(), ms(total), "{name}: total");
    }
}

/// `a + b` keeps each slot from the right operand when it fills it, from the
/// left otherwise.
#[test]
pub(crate) fn transition_merge_keeps_the_right_operand_per_slot() {
    let a = Transition::fade() + Transition::slide_in(TranslationFraction::new(0.0, 0.5));
    let b = Transition::effect(Effect::Fade { from: 0.5, to: 1.0 });
    // At rest hidden, a transition shows its entry's starting pose.
    let rows = [
        (
            "a + b: b's fade, a's slide",
            a.clone() + b.clone(),
            0.5,
            20.0,
        ),
        ("b + a: a's fade, a's slide", b + a.clone(), 0.0, 20.0),
        (
            "a + scale: a's fade and slide survive",
            a + Transition::scale_in(1.0),
            0.0,
            20.0,
        ),
    ];
    for (name, transition, alpha, dy) in rows {
        let mut t = mount(Animate::transition(transition, child()).trigger(Trigger::Target(0.0)));
        close(opacity(&mut t), alpha, 1e-9, name);
        close(map(&mut t, (0.0, 0.0)).1, dy, 1e-9, name);
    }
}

/// A scale about a corner keeps that corner fixed; the slide composes after it.
#[test]
pub(crate) fn a_scale_effect_keeps_its_alignment_fixed() {
    let scale = Effect::Scale {
        from: 0.5,
        alignment: Alignment::BOTTOM_RIGHT,
    };
    let mut t = mount(
        Animate::new(Effects::new().effect(scale).slide_x(0.25), child())
            .trigger(Trigger::Target(0.0)),
    );
    let corner = map(&mut t, (SIDE, SIDE));
    close(
        corner.0,
        SIDE + SIDE / 4.0,
        1e-9,
        "the corner, then the slide",
    );
    close(corner.1, SIDE, 1e-9, "the corner stays put vertically");
    let origin = map(&mut t, (0.0, 0.0));
    close(
        origin.0,
        SIDE / 2.0 + SIDE / 4.0,
        1e-9,
        "the far corner moves in",
    );
}

/// Mounting plays the timeline once: the first entry, then the one after
/// `then`, each from its start look to its rest.
#[test]
pub(crate) fn on_mount_plays_the_timeline_in_order() {
    let mut t = mount(child().animate(linear(100).fade_in().then().slide_y(1.0)));
    close(opacity(&mut t), 0.0, 1e-9, "mounted at the start");
    close(map(&mut t, (0.0, 0.0)).1, SIDE, 1e-9, "the slide waits");

    t.pump_for(ms(50));
    close(opacity(&mut t), 0.5, 0.05, "halfway through the fade");
    close(
        map(&mut t, (0.0, 0.0)).1,
        SIDE,
        1e-9,
        "the slide still waits",
    );

    t.pump_for(ms(100));
    close(opacity(&mut t), 1.0, 1e-9, "the fade is done");
    close(
        map(&mut t, (0.0, 0.0)).1,
        SIDE / 2.0,
        2.0,
        "halfway through the slide",
    );

    t.pump_for(ms(100));
    close(map(&mut t, (0.0, 0.0)).1, 0.0, 1e-9, "the slide is done");
}

/// `OnChange` replays from the start for a new value, and only then.
#[test]
pub(crate) fn on_change_replays_only_for_a_new_value() {
    let tree = |value| {
        shown(Animate::new(linear(100).fade_in(), child()).trigger(Trigger::OnChange(value)))
    };
    let mut t = Tester::mount(tree(1));
    t.pump_for(ms(200));
    close(opacity(&mut t), 1.0, 1e-9, "the mount run finished");

    t.replace_root(tree(1));
    t.pump_for(ms(20));
    close(opacity(&mut t), 1.0, 1e-9, "the same value does not replay");

    t.replace_root(tree(2));
    close(
        opacity(&mut t),
        0.0,
        1e-9,
        "a new value restarts at the start",
    );
    t.pump();
    t.pump_for(ms(50));
    close(opacity(&mut t), 0.5, 0.05, "and plays again");
}

/// A target reached mid-run reverses from the displayed pose along the same
/// side of an asymmetric transition; from rest, each direction plays its side.
#[test]
pub(crate) fn target_reverses_mid_flight_without_a_jump() {
    let transition = Transition::asymmetric(Transition::fade(), Transition::scale_in(0.5))
        .duration(ms(100))
        .curve(curves::LINEAR);
    let tree = |position| {
        shown(Animate::transition(transition.clone(), child()).trigger(Trigger::Target(position)))
    };
    let scale = |t: &mut Tester| {
        let (a, b) = (map(t, (0.0, 0.0)), map(t, (SIDE, 0.0)));
        (b.0 - a.0) / SIDE
    };
    let mut t = Tester::mount(tree(0.0));
    close(opacity(&mut t), 0.0, 1e-9, "hidden at rest");

    t.replace_root(tree(1.0));
    t.pump();
    t.pump_for(ms(50));
    let seam = opacity(&mut t);
    assert!(seam > 0.2 && seam < 0.8, "entering: {seam}");
    close(scale(&mut t), 1.0, 1e-9, "the entry does not scale");

    t.replace_root(tree(0.0));
    close(
        opacity(&mut t),
        seam,
        1e-9,
        "the reversal starts at the seam",
    );
    close(
        scale(&mut t),
        1.0,
        1e-9,
        "the reversal keeps the entry's effects",
    );
    t.pump_for(ms(5));
    let next = opacity(&mut t);
    assert!(
        next <= seam && seam - next < 0.1,
        "moving back continuously: {seam} -> {next}"
    );
    t.pump_for(ms(200));
    close(opacity(&mut t), 0.0, 1e-9, "back to hidden");

    t.replace_root(tree(1.0));
    t.pump();
    t.pump_for(ms(200));
    close(opacity(&mut t), 1.0, 1e-9, "shown");
    t.replace_root(tree(0.0));
    t.pump();
    t.pump_for(ms(50));
    close(opacity(&mut t), 1.0, 1e-9, "the exit does not fade");
    let exiting = scale(&mut t);
    assert!(
        exiting > 0.55 && exiting < 0.95,
        "the exit scales: {exiting}"
    );
}

/// The same effects staggered by index start one step apart.
#[test]
pub(crate) fn staggered_effects_start_one_step_apart() {
    let stagger = Stagger::new(ms(100), StaggerOrigin::First);
    let children: Vec<BoxedView> = (0..3)
        .map(|index| {
            child()
                .animate(linear(100).fade_in().stagger(stagger, index, 3))
                .boxed()
        })
        .collect();
    let mut t = mount(Column::new(children));
    t.pump_for(ms(150));
    let alphas: Vec<f64> = fades(&mut t).into_iter().map(|(_, alpha)| alpha).collect();
    close(alphas[0], 1.0, 1e-9, "the first finished");
    close(alphas[1], 0.5, 0.05, "the second is halfway");
    close(alphas[2], 0.0, 1e-9, "the third has not started");
}

/// A caller's controller is the progress itself.
#[test]
pub(crate) fn a_controller_trigger_follows_its_animation() {
    let controller = AnimationController::builder(ms(100)).build();
    let progress: Rc<dyn Animation<f64>> = Rc::new(controller.clone());
    let mut t = mount(
        child()
            .animate(linear(100).fade_in())
            .trigger(Trigger::Controller(progress)),
    );
    close(opacity(&mut t), 0.0, 1e-9, "at the controller's start");
    controller.set_value(0.25).expect("no build is running");
    t.pump();
    close(opacity(&mut t), 0.25, 1e-9, "at the controller's value");
}

/// Under reduced motion a mounting effect paints its end on the first frame;
/// at full motion the same mount paints its start.
#[test]
pub(crate) fn reduced_motion_paints_the_end_on_the_first_frame() {
    for (policy, alpha, dy) in [
        (MotionOverride::Full, 0.0, SIDE),
        (MotionOverride::Reduce, 1.0, 0.0),
    ] {
        let tree = |animated: bool| -> Constrain {
            let content = if animated {
                child()
                    .animate(
                        Effects::new()
                            .duration(Duration::from_secs(10))
                            .fade_in()
                            .slide_y(1.0),
                    )
                    .boxed()
            } else {
                child().boxed()
            };
            shown(content)
        };
        let mut t = Tester::mount(tree(false));
        t.platform().set_motion(policy);
        t.replace_root(tree(true));
        t.pump();
        close(
            opacity(&mut t),
            alpha,
            1e-6,
            &format!("{policy:?}: opacity"),
        );
        close(
            map(&mut t, (0.0, 0.0)).1,
            dy,
            1e-3,
            &format!("{policy:?}: slide"),
        );
    }
}

/// Scales compose without intermediate overflow: a zero scale collapses the
/// child whatever huge scales precede it.
#[test]
pub(crate) fn extreme_scales_compose_without_overflow() {
    let scale = |from| Effect::Scale {
        from,
        alignment: Alignment::CENTER,
    };
    // (case, starting scales, timeline position, composed scale)
    let rows: [(&str, &[f64], f64, f64); 5] = [
        (
            "zero after two huge scales",
            &[f64::MAX, f64::MAX, 0.0],
            0.0,
            0.0,
        ),
        (
            "zero before two huge scales",
            &[0.0, f64::MAX, f64::MAX],
            0.0,
            0.0,
        ),
        ("ordinary scales multiply", &[0.5, 0.5, 2.0], 0.0, 0.5),
        (
            "huge and tiny factors meet at one",
            &[1e200, 1e110, 1e-310],
            0.0,
            1.0,
        ),
        ("a huge start rests exactly", &[f64::MAX], 1.0, 1.0),
    ];
    for (name, scales, position, expected) in rows {
        let effects = scales
            .iter()
            .fold(linear(100), |effects, &from| effects.effect(scale(from)));
        let mut t = mount(Animate::new(effects, child()).trigger(Trigger::Target(position)));
        let (left, right) = (map(&mut t, (0.0, 0.0)), map(&mut t, (SIDE, 0.0)));
        close((right.0 - left.0) / SIDE, expected, 1e-9, name);
    }
}

/// Handing progress to a caller's controller stops the owned run, so the
/// presentation stops requesting frames for it.
#[test]
pub(crate) fn adopting_a_controller_stops_the_owned_run() {
    let idle: Rc<dyn Animation<f64>> = Rc::new(AnimationController::builder(ms(100)).build());
    let tree = |trigger| {
        shown(
            Animate::new(
                Effects::new().duration(Duration::from_secs(10)).fade_in(),
                child(),
            )
            .trigger(trigger),
        )
    };
    let mut t = Tester::mount(tree(Trigger::OnMount));
    t.pump_for(ms(20));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the mount run is playing"
    );
    t.replace_root(tree(Trigger::Controller(Rc::clone(&idle))));
    t.pump_for(ms(20));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "no seat keeps running once the controller drives progress"
    );
}

/// A controller whose status-subscription removal panics.
#[derive(Debug)]
struct RemovalPanics {
    inner: AnimationController,
    anchor: Rc<()>,
}

impl flui_foundation::Listenable for RemovalPanics {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        self.inner.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.inner.listen_with_recovery(relay)
    }
}

impl Animation<f64> for RemovalPanics {
    fn value(&self) -> f64 {
        self.inner.value()
    }

    fn status(&self) -> flui_animation::AnimationStatus {
        self.inner.status()
    }

    fn is_animating(&self) -> bool {
        self.inner.is_animating()
    }

    fn listen_status_with_recovery(
        &self,
        _observer: flui_animation::StatusObserver,
    ) -> flui_foundation::Subscription {
        fn remove(_: &(), (): (), _: &mut flui_foundation::panic::RecoveryScope<'_>) {
            panic!("status subscription removal panics");
        }
        flui_foundation::Subscription::for_source(&self.anchor, (), remove)
    }
}

/// A panicking subscription removal while progress returns from a caller's
/// controller still completes the handoff: the owned run takes over from the
/// controller's value.
#[test]
pub(crate) fn a_panicking_controller_release_still_hands_progress_back() {
    let inner = AnimationController::builder(ms(100)).build();
    inner.set_value(0.5).expect("no build is running");
    let controller: Rc<dyn Animation<f64>> = Rc::new(RemovalPanics {
        inner,
        anchor: Rc::new(()),
    });
    let tree = |trigger| shown(Animate::new(linear(100).fade_in(), child()).trigger(trigger));
    let mut t = Tester::mount(tree(Trigger::Controller(controller)));
    close(opacity(&mut t), 0.5, 1e-9, "at the controller's value");
    // The lifecycle boundary contains the removal panic; the identical
    // rebuild after it changes nothing.
    t.replace_root(tree(Trigger::Target(1.0)));
    t.replace_root(tree(Trigger::Target(1.0)));
    t.pump();
    t.pump_for(ms(200));
    close(opacity(&mut t), 1.0, 1e-9, "the owned run took over");
}

/// The side of the switcher's second child, a coloured box of a different
/// type than the first, so swapping them starts a transition.
const SMALL: f64 = SIDE / 2.0;

/// The name of the switcher's second child.
const SECOND: &str = "second";

fn first() -> BoxedView {
    child().boxed()
}

fn second() -> BoxedView {
    ColoredBox::new(Color::rgb(10, 20, 30))
        .child(probe(SECOND, SizedBox::new(SMALL, SMALL)))
        .boxed()
}

/// A switcher whose own duration is far longer than any transition here, so
/// a run that settles in time follows the transition's duration.
fn switcher(transition: &Transition, child: BoxedView) -> Constrain {
    shown(
        AnimatedSwitcher::new(Duration::from_secs(10))
            .transition(transition.clone())
            .child(child),
    )
}

/// The fade stage of each switcher entry showing a child of `side`, with its opacity.
fn entries_of(t: &mut Tester, side: f64) -> Vec<(RenderGeometry, f64)> {
    fades(t)
        .into_iter()
        .filter(|(fade, _)| {
            fade.size
                .is_some_and(|size| (size.width - side).abs() < 1e-9)
        })
        .collect()
}

/// The single entry showing a child of `side`: its fade's matrix into the window and opacity,
/// and the child's matrix into the window.
fn entry(t: &mut Tester, side: f64) -> (Matrix4, f64, Matrix4) {
    let fades = entries_of(t, side);
    let [(fade, opacity)] = fades.as_slice() else {
        panic!("one entry shows the {side} child, found {}", fades.len());
    };
    let name = if side == SIDE { CHILD } else { SECOND };
    let fade = fade.to_window.expect("the entry is laid out");
    (fade, *opacity, to_window(t, name))
}

/// The single entry showing a child of `side`: its opacity, and the child's scale in the
/// fade's space.
fn entry_pose(t: &mut Tester, side: f64) -> (f64, f64) {
    let (fade, opacity, child) = entry(t, side);
    let width =
        |matrix: Matrix4| matrix.transform_point(side, 0.0).0 - matrix.transform_point(0.0, 0.0).0;
    (opacity, width(child) / width(fade))
}

/// How far the child of the entry showing `side` stands below its fade's origin.
fn entry_dy(t: &mut Tester, side: f64) -> f64 {
    let (fade, _, child) = entry(t, side);
    child.transform_point(0.0, 0.0).1 - fade.transform_point(0.0, 0.0).1
}

/// Enter fades, exit scales: the asymmetric transition shows which side plays.
fn fade_in_scale_out() -> Transition {
    Transition::asymmetric(Transition::fade(), Transition::scale_in(0.5))
        .duration(ms(100))
        .curve(curves::LINEAR)
}

/// A switcher given a transition plays its entry on the incoming child and its
/// exit on the outgoing one, over the transition's duration rather than the
/// switcher's, and drops the outgoing child once the exit settles.
#[test]
pub(crate) fn a_switcher_plays_its_transition_on_both_sides() {
    let transition = fade_in_scale_out();
    let mut t = Tester::mount(switcher(&transition, first()));
    close(
        entry_pose(&mut t, SIDE).0,
        1.0,
        1e-9,
        "the first child rests shown",
    );

    t.replace_root(switcher(&transition, second()));
    t.pump();
    t.pump_for(ms(50));
    let (alpha, scale) = entry_pose(&mut t, SMALL);
    close(alpha, 0.5, 0.1, "the incoming child fades in");
    close(scale, 1.0, 1e-9, "the entry does not scale");
    let (alpha, scale) = entry_pose(&mut t, SIDE);
    close(alpha, 1.0, 1e-9, "the exit does not fade");
    close(scale, 0.75, 0.05, "the outgoing child scales out");

    t.pump_for(ms(100));
    t.pump();
    assert!(entries_of(&mut t, SIDE).is_empty(), "the exit has settled");
    close(
        entry_pose(&mut t, SMALL).0,
        1.0,
        1e-9,
        "the entry has settled",
    );
}

/// Switching back to a child mid-exit takes that entry back: its exit reverses
/// from the pose it reached, along the exit's effects, instead of a fresh
/// entry fading in beside it.
#[test]
pub(crate) fn switching_back_mid_exit_reverses_from_current_progress() {
    let transition = fade_in_scale_out();
    let mut t = Tester::mount(switcher(&transition, first()));
    t.replace_root(switcher(&transition, second()));
    t.pump();
    t.pump_for(ms(50));
    let (_, seam) = entry_pose(&mut t, SIDE);
    assert!(seam > 0.6 && seam < 0.9, "mid-exit: {seam}");

    t.replace_root(switcher(&transition, first()));
    let (alpha, scale) = entry_pose(&mut t, SIDE);
    close(alpha, 1.0, 1e-9, "the returning child does not fade in");
    close(scale, seam, 1e-9, "the reversal starts at the seam");
    t.pump_for(ms(5));
    let (_, next) = entry_pose(&mut t, SIDE);
    assert!(
        next >= seam && next - seam < 0.05,
        "growing back continuously: {seam} -> {next}"
    );

    t.pump_for(ms(200));
    t.pump();
    let (alpha, scale) = entry_pose(&mut t, SIDE);
    close(alpha, 1.0, 1e-9, "shown");
    close(scale, 1.0, 1e-9, "back at full size");
    assert!(
        entries_of(&mut t, SMALL).is_empty(),
        "the interrupted entry has left"
    );
}

/// Under reduced motion a switch shows the new child in place on its first
/// frame and drops the old one; at full motion the same switch has only begun.
#[test]
pub(crate) fn reduced_motion_switches_at_once() {
    let transition = Transition::fade() + Transition::slide_in(TranslationFraction::new(0.0, 1.0));
    for (policy, alpha, dy, remaining) in [
        (MotionOverride::Full, 0.0, SMALL, 1),
        (MotionOverride::Reduce, 1.0, 0.0, 0),
    ] {
        let mut t = Tester::mount(switcher(&transition, first()));
        t.platform().set_motion(policy);
        t.replace_root(switcher(&transition, second()));
        t.pump();
        close(
            entry_pose(&mut t, SMALL).0,
            alpha,
            1e-6,
            &format!("{policy:?}: the incoming child"),
        );
        close(
            entry_dy(&mut t, SMALL),
            dy,
            1e-6,
            &format!("{policy:?}: the incoming slide"),
        );
        assert_eq!(
            entries_of(&mut t, SIDE).len(),
            remaining,
            "{policy:?}: the outgoing child"
        );
    }
}

// ── Shimmer and Skeleton ──

/// A skeleton as the screen shows it: its colour, and where its gradient begins and ends in the
/// window (`None` when flat).
type Fill = (Color, Option<(Point, Point)>);

/// Every skeleton on the screen, in paint order: a rounded rectangle in one colour or in a band the
/// painter placed, or a band the raster side moves behind a clip of the skeleton's shape.
fn skeleton_fills(t: &mut Tester) -> Vec<Fill> {
    t.frame()
        .shown_commands()
        .into_iter()
        .filter_map(|shown| {
            let (DrawOp::RRect { paint, .. } | DrawOp::Rect { paint, .. }) = &shown.command.op
            else {
                return None;
            };
            let place = |at: Offset| {
                let (x, y) = shown.command.transform.transform_point(at.dx, at.dy);
                Point::new(x, y)
            };
            let band = match &paint.shader {
                Some(Shader::LinearGradient { from, to, .. }) => Some((place(*from), place(*to))),
                _ => None,
            };
            Some((paint.color, band))
        })
        .collect()
}

/// Two 50 px skeletons with a 30 px gap: the second sits 80 px right of the
/// first.
fn two_skeletons() -> Row {
    Row::new(vec![
        Skeleton::rect(Size::new(50.0, 20.0)).boxed(),
        SizedBox::new(30.0, 20.0).boxed(),
        Skeleton::rect(Size::new(50.0, 20.0)).boxed(),
    ])
}

/// Every skeleton under one shimmer cuts its window out of one band: their
/// gradients lie at one place of the window, frame after frame, and the band
/// moves with the phase.
#[test]
pub(crate) fn skeletons_share_one_band() {
    let mut t = mount(Shimmer::new(two_skeletons()));
    let mut previous = None;
    for _ in 0..3 {
        t.pump_for(ms(375));
        let fills = skeleton_fills(&mut t);
        assert_eq!(fills.len(), 2, "{fills:?}");
        let first = fills[0].1.expect("the first skeleton shimmers");
        let second = fills[1].1.expect("the second skeleton shimmers");
        close(first.0.x, second.0.x, 1e-9, "one leading edge");
        close(first.1.x, second.1.x, 1e-9, "one trailing edge");
        assert_ne!(previous, Some(first), "the band moves with the phase");
        previous = Some(first);
    }
}

/// The leading edge of the band over two skeletons, in the window.
fn band_leads(t: &mut Tester) -> f64 {
    skeleton_fills(t)[0].1.expect("shimmering").0.x
}

/// How far the band goes over 400 px in a sweep of 1.5 s, in the refreshes between a clock's reading
/// and the time the window shows.
const NEAR: f64 = SWEEP * 50.0 / 1_500.0;

/// The way of the band over 400 px, its own width of 160 px with it.
const SWEEP: f64 = 560.0;

/// Moves the clock by `after` and checks that the band went on evenly by the time the window shows.
fn sweeps_on(t: &mut Tester, after: Duration) {
    let shown = |t: &mut Tester| t.frame().shown_at().expect("a cadence");
    let (began, from) = (shown(t), band_leads(t));
    t.pump_for(after);
    let went = shown(t).saturating_duration_since(began).as_secs_f64() / 1.5 * SWEEP;
    let lead = (from + 160.0 + went) % SWEEP - 160.0;
    close(band_leads(t), lead, 1e-6, "on by the time that passed");
}

/// One sweep takes 1.5 s by default: half way through, the band (two fifths
/// of the 400 px shimmer) leads at 0.5 × 560 − 160 = 120 px, and a whole
/// period later it is back where it started.
#[test]
pub(crate) fn a_shimmer_sweeps_once_per_default_period() {
    let mut t = mount(Shimmer::new(two_skeletons()));
    let lead = band_leads;
    close(
        lead(&mut t),
        -160.0,
        1e-9,
        "the band starts before the leading edge",
    );
    t.pump_for(ms(750));
    close(lead(&mut t), 120.0, NEAR, "half a period");
    t.pump_for(ms(750));
    close(lead(&mut t), -160.0, NEAR, "a whole period");
}

/// The raster side sweeps the band: the tree makes no frame of it, and a round later it is where it
/// was.
///
/// Red-check: leave the track out of what `Shimmer` hands its skeletons.
/// ```diff
/// src/motion/shimmer.rs
/// -                    track: self.sweep.track().filter(|_| sweeping),
/// +                    track: None,
/// ```
#[test]
pub(crate) fn a_shimmer_sweeps_with_no_frame_of_the_tree() {
    let mut t = mount(Shimmer::new(two_skeletons()));
    for _ in 0..5 {
        sweeps_on(&mut t, ms(375));
        let made = t.frame().report().pipeline;
        assert_eq!((made.frames_produced, made.nodes_painted), (0, 0));
    }
    assert!(t.freeze_at(Duration::ZERO).ticking(), "named as running");
    t.finish_unchecked("a shimmer sweeps for as long as it is mounted");
}

/// A shimmer goes from the raster side to the tree and back as the motion clock leaves its own rate
/// and takes it again, each time from the band's place on the screen: a slowed clock moves it by
/// its frames alone.
///
/// Red-check: answer `Run::sync` with no hold at the phase shown, start a track at the phase `0.0`, or
/// leave `AnimationRegistry::listen_pace` out of `RepeatingMotion::follow`.
/// ```diff
/// src/animated/repeating_motion.rs
/// -            failure.contain(|| self.hold(phase));
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -            let into = self.period.get().mul_f64(phase.clamp(0.0, 1.0));
/// +            let into = Duration::ZERO;
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -        drop(run.pace.replace(pace));
/// +        drop(pace);
/// ```
#[test]
pub(crate) fn a_shimmer_keeps_its_place_as_the_clock_changes_pace() {
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    assert!(!driver.set_real_time(true));
    let view = AnimationRegistryScope::new(
        driver.animation_registry().clone(),
        Shimmer::new(two_skeletons()),
    );
    let mut t = mount(view);
    t.pump_for(ms(375));
    assert_eq!(t.frame().report().pipeline.frames_produced, 0, "a track");
    close(band_leads(&mut t), -20.0, NEAR, "a quarter");

    assert!(driver.set_real_time(false), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    let held = band_leads(&mut t);
    close(held, -20.0, NEAR, "the tree takes it where it was");
    t.pump_for(ms(500));
    assert_eq!(band_leads(&mut t), held, "a clock that gives no frame");
    driver.tick_all(&clock.frame(ms(375)));
    t.pump();
    close(
        band_leads(&mut t),
        held + 140.0,
        1e-6,
        "a quarter by its frames",
    );

    assert!(driver.set_real_time(true), "a frame is owed");
    driver.tick_all(&clock.frame(ms(375)));
    t.pump();
    close(
        band_leads(&mut t),
        held + 140.0,
        NEAR,
        "back on the raster side",
    );
    sweeps_on(&mut t, ms(375));
    assert_eq!(t.frame().report().pipeline.frames_produced, 0, "a track");
    t.finish_unchecked("a shimmer sweeps for as long as it is mounted");
}

/// A shimmer given another period goes on from the band's place at the new pace, also where a round of
/// that period would have begun before the clock did; one stopped and started goes on from where it
/// stopped.
///
/// Red-check: leave the hold or the end of the track out of `RepeatingMotion::set_period`, start the
/// track a part of a round ago in place of `RepeatTrack::advanced`, or drop the phase in
/// `RepeatingMotion::run`.
/// ```diff
/// src/animated/repeating_motion.rs
/// -        run.sync(phase, true);
/// +        run.sync(phase, false);
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -        if anew || before.is_some() || start.is_some() || !self.runs.get() {
/// +        if before.is_some() || start.is_some() || !self.runs.get() {
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -        let track = RepeatTrack::try_new(start, self.run.period.get(), 0.0, 1.0).ok()?;
/// -        Some(track.advanced(into))
/// +        let ago = TrackTime::from_nanos(start.as_nanos().saturating_sub(into.as_nanos() as u64));
/// +        RepeatTrack::try_new(ago, self.run.period.get(), 0.0, 1.0).ok()
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -            self.run.sync(phase, false);
/// +            let _ = phase;
/// +            self.run.sync(0.0, false);
/// ```
#[test]
pub(crate) fn a_shimmer_keeps_its_place_over_a_new_period_and_a_stop() {
    let view = |seconds, enabled| {
        let period = Duration::from_secs(seconds);
        let shimmer = Shimmer::new(two_skeletons())
            .period(period)
            .enabled(enabled);
        shown(shimmer)
    };
    let mut t = Tester::mount(view(1, true));
    t.pump_for(ms(500));
    let half = band_leads(&mut t);
    // The way the band goes in the frame that shows the change.
    let near = SWEEP * 0.05;
    close(half, 120.0, near, "half of a second");
    t.replace_root(view(100, true));
    close(band_leads(&mut t), half, near, "a longer round");
    let from = band_leads(&mut t);
    t.pump_for(ms(5_000));
    close(band_leads(&mut t), from + SWEEP / 20.0, 1.0, "at its pace");

    let from = band_leads(&mut t);
    t.replace_root(view(100, false));
    t.pump_for(ms(5_000));
    assert_eq!(skeleton_fills(&mut t)[0].1, None, "stopped");
    t.replace_root(view(100, true));
    close(band_leads(&mut t), from, 1.0, "from where it stopped");
    t.finish_unchecked("a shimmer sweeps for as long as it is mounted");

    // At another rate the tree runs it, and the new period is what its controller repeats.
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    let under = |seconds| {
        AnimationRegistryScope::new(
            driver.animation_registry().clone(),
            Shimmer::new(two_skeletons()).period(Duration::from_secs(seconds)),
        )
    };
    let mut t = mount(under(1));
    t.pump_for(ms(500));
    assert!(driver.set_real_time(false), "a frame is owed");
    driver.tick_all(&clock.frame(Duration::ZERO));
    t.pump();
    t.replace_root(shown(under(100)));
    let from = band_leads(&mut t);
    driver.tick_all(&clock.frame(Duration::ZERO));
    driver.tick_all(&clock.frame(ms(5_000)));
    t.pump();
    close(
        band_leads(&mut t),
        from + SWEEP / 20.0,
        1.0,
        "at its pace by the clock's frames",
    );
    t.finish_unchecked("a shimmer sweeps for as long as it is mounted");
}

/// What a [`Turning`] handed out in its last build.
#[derive(Default)]
struct Turn {
    on_track: Cell<bool>,
    phase: RefCell<Option<Rc<dyn Animation<f64>>>>,
}

impl Turn {
    fn phase(&self) -> Rc<dyn Animation<f64>> {
        Rc::clone(self.phase.borrow().as_ref().expect("built"))
    }
}

/// A motion of `period` a round, for `turn` to see.
#[derive(Clone, StatefulView)]
struct Turning {
    period: Duration,
    turn: Rc<Turn>,
}

struct TurningState {
    motion: RepeatingMotion,
}

impl StatefulView for Turning {
    type State = TurningState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> TurningState {
        let motion = RepeatingMotion::new("Turning", self.period, ctx.rebuild_handle());
        motion.run(true);
        TurningState { motion }
    }
}

impl ViewState<Turning> for TurningState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.follow(&MotionScope::of(ctx));
    }

    fn did_update_view(&mut self, _old: &Turning, new: &Turning) {
        self.motion.set_period(new.period);
    }

    fn build(&self, view: &Turning, _ctx: &dyn BuildContext) -> impl IntoView {
        view.turn.on_track.set(self.motion.track().is_some());
        *view.turn.phase.borrow_mut() = Some(Rc::clone(self.motion.phase()));
        SizedBox::shrink()
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// A listener of the phase that fails while the clock changes pace, either way, reaches the frame,
/// and the motion runs on by the one that has it now.
///
/// Red-check: let the hold in `Run::sync` out of its `contain`, or the call of `Run::sync` in
/// `Run::pace_changed`.
/// ```diff
/// src/animated/repeating_motion.rs
/// -            failure.contain(|| self.hold(phase));
/// +            self.hold(phase);
/// ```
/// ```diff
/// src/animated/repeating_motion.rs
/// -        failure.contain(|| run.sync(run.phase(), false));
/// +        run.sync(run.phase(), false);
/// ```
#[test]
pub(crate) fn a_repeating_motion_outlives_a_listener_that_fails_as_it_changes_hands() {
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    let _ = driver.set_real_time(true);
    let turn = Rc::new(Turn::default());
    let view = Turning {
        period: ms(1_000),
        turn: Rc::clone(&turn),
    };
    let mut t = mount(AnimationRegistryScope::new(
        driver.animation_registry().clone(),
        view,
    ));
    t.pump_for(ms(250));
    assert!(turn.on_track.get(), "a track");

    let fails = Rc::new(Cell::new(false));
    let _listening = turn.phase().listen({
        let fails = Rc::clone(&fails);
        Rc::new(move || assert!(!fails.replace(false), "a listener fails"))
    });
    for real in [false, true] {
        fails.set(true);
        assert!(driver.set_real_time(real), "a frame is owed");
        let mut frame = || driver.tick_all(&clock.frame(Duration::ZERO));
        let failure = flui_foundation::panic::catch(&mut frame);
        assert!(failure.is_err(), "the failure reaches the frame: {real}");
        t.pump();
        assert_eq!(turn.on_track.get(), real, "rebuilt for the one that has it");
        let from = turn.phase().value();
        driver.tick_all(&clock.frame(ms(100)));
        let moved = turn.phase().value() - from;
        close(moved, if real { 0.0 } else { 0.1 }, 1e-6, "by the tree");
    }
    t.finish_unchecked("the motion runs for as long as it is mounted");
}

/// A round too long for a track is the controller's, also where the motion gets it in the middle of
/// another.
///
/// Red-check: leave `Run::raster_side_can_run` out of `Run::sync`.
/// ```diff
/// src/animated/repeating_motion.rs
/// -        let start = (self.runs.get() && self.raster_side_can_run())
/// +        let start = self.runs.get()
/// ```
#[test]
pub(crate) fn a_round_of_centuries_is_run_by_the_tree() {
    let driver = AnimationRegistryDriver::new();
    let mut clock = MotionClock::new();
    let _ = driver.set_real_time(true);
    let turn = Rc::new(Turn::default());
    let view = |period| {
        let turn = Rc::clone(&turn);
        shown(AnimationRegistryScope::new(
            driver.animation_registry().clone(),
            Turning { period, turn },
        ))
    };
    let mut t = Tester::mount(view(ms(1_000)));
    t.pump_for(ms(250));
    assert!(turn.on_track.get(), "a track");
    t.replace_root(view(Duration::MAX));
    assert!(!turn.on_track.get(), "no track holds it");
    let asked = Rc::new(Cell::new(false));
    driver.set_frame_requester(Some({
        let asked = Rc::clone(&asked);
        Rc::new(move || asked.set(true))
    }));
    driver.tick_all(&clock.frame(ms(100)));
    assert!(asked.get(), "the tree runs it, frame after frame");
    close(turn.phase().value(), 0.25, 0.05, "from where it was");
    t.replace_root(view(ms(1_000)));
    assert!(turn.on_track.get(), "a track again");
    t.finish_unchecked("the motion runs for as long as it is mounted");
}

/// Pumps two frames and checks every skeleton painted flat both times.
fn assert_flat(t: &mut Tester, what: &str) {
    for _ in 0..2 {
        t.pump_for(ms(300));
        let fills = skeleton_fills(t);
        assert_eq!(fills.len(), 2, "{what}: {fills:?}");
        assert!(
            fills.iter().all(|(_, gradient)| gradient.is_none()),
            "{what}: a still shimmer paints flat: {fills:?}"
        );
    }
}

#[test]
fn flat_under_reduced_motion() {
    let mut t = mount(SizedBox::shrink());
    t.platform().set_motion(MotionOverride::Reduce);
    t.replace_root(shown(Shimmer::new(two_skeletons())));
    assert_flat(&mut t, "reduced motion");
}

#[test]
fn flat_once_motion_is_reduced_mid_sweep() {
    let mut t = mount(Shimmer::new(two_skeletons()));
    t.platform().set_motion(MotionOverride::Full);
    t.pump_for(ms(300));
    assert!(skeleton_fills(&mut t)[0].1.is_some(), "full motion sweeps");
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    assert_flat(&mut t, "reduced while running");
}

#[test]
fn flat_when_disabled() {
    let mut t = mount(Shimmer::new(two_skeletons()).enabled(false));
    assert_flat(&mut t, "enabled(false)");
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a disabled shimmer asks for no frames"
    );
}

#[test]
fn flat_under_a_disabled_ticker_mode() {
    let mut t = mount(TickerMode::new(Shimmer::new(two_skeletons())).enabled(false));
    assert_flat(&mut t, "disabled ticker mode");
}

#[test]
fn flat_without_a_clock() {
    let mut t = mount(AnimationRegistryScope::detached(Shimmer::new(
        two_skeletons(),
    )));
    assert_flat(&mut t, "no clock");
}

/// Assistive technology hears one loading indicator for the whole
/// placeholder region and none of the placeholders inside it.
#[test]
pub(crate) fn a_shimmer_announces_one_loading_region() {
    let mut t = mount(
        Shimmer::new(Column::new((Text::new("Inbox"), Skeleton::text(2)))).label("Loading mail"),
    );
    let region = t.read(&find::role(WireRole::ProgressIndicator));
    assert_eq!(
        region.name.as_deref(),
        Some("Loading mail"),
        "the shimmer announces the loading region"
    );
    assert!(
        t.find_all(&find::text("Inbox").all()).is_empty(),
        "placeholder content is not announced"
    );
}

/// The shimmer effect sweeps a shader mask over arbitrary content once:
/// masked mid-sweep, unmasked before and after.
#[test]
pub(crate) fn a_shimmer_effect_masks_the_child_mid_sweep() {
    let mut t = mount(Animate::new(
        linear(100).shimmer(ShimmerBand::new(Color::WHITE)),
        child(),
    ));
    let masked = |t: &mut Tester| t.frame().layers().kinds().any(|kind| kind == "ShaderMask");
    assert!(!masked(&mut t), "the band starts off the child");
    t.pump_for(ms(50));
    assert!(masked(&mut t), "{:?}", t.frame().layers());
    t.pump_for(ms(60));
    assert!(!masked(&mut t), "the band rests past the child");
}
/// A non-finite effect value is the identity; its siblings still apply.
#[test]
pub(crate) fn a_non_finite_effect_leaves_its_siblings_applied() {
    let effects = linear(100)
        .effect(Effect::Fade { from: 0.5, to: 1.0 })
        .slide(TranslationFraction::new(f64::INFINITY, 0.0))
        .slide_y(0.5);
    let mut t = mount(Animate::new(effects, child()).trigger(Trigger::Target(0.0)));
    close(opacity(&mut t), 0.5, 1e-9, "the fade applies");
    let origin = map(&mut t, (0.0, 0.0));
    close(origin.0, 0.0, 1e-9, "the infinite slide is left out");
    close(origin.1, SIDE / 2.0, 1e-9, "the finite slide applies");
}

/// A transition with no effect settles at once and drives no frames.
#[test]
pub(crate) fn replacing_a_running_transition_with_none_stops_frames() {
    let tree = |transition: Transition, position| {
        shown(Animate::transition(transition, child()).trigger(Trigger::Target(position)))
    };
    let slow = || Transition::fade().duration(Duration::from_secs(10));
    let mut t = Tester::mount(tree(slow(), 0.0));
    t.replace_root(tree(slow(), 1.0));
    t.pump();
    t.pump_for(ms(20));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the entry is playing"
    );
    t.replace_root(tree(Transition::none(), 1.0));
    t.pump_for(ms(20));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "an empty transition settles the run in flight"
    );
}

/// Scales about a corner whose intermediate offset overflows `f64` still
/// compose to the representable translation the last tiny scale brings back.
#[test]
pub(crate) fn a_scaled_alignment_offset_survives_intermediate_overflow() {
    let scale = |from| Effect::Scale {
        from,
        alignment: Alignment::BOTTOM_RIGHT,
    };
    let effects = [1e200, 1e200, 1e-300]
        .into_iter()
        .fold(linear(100), |effects, from| effects.effect(scale(from)));
    let mut t = mount(Animate::new(effects, child()).trigger(Trigger::Target(0.0)));
    // Σ (1 − sᵢ)·½·Π_{j>i} sⱼ, each term evaluated in a representable order.
    let offset = (1.0 - 1e200) * 0.5 * (1e200 * 1e-300)
        + (1.0 - 1e200) * 0.5 * 1e-300
        + (1.0 - 1e-300) * 0.5;
    let expected = SIDE / 2.0 + SIDE * offset;
    let centre = map(&mut t, (SIDE / 2.0, SIDE / 2.0)).0;
    assert!(
        ((centre - expected) / expected).abs() < 1e-9,
        "the centre moves with the corner-anchored scales: expected {expected}, got {centre}"
    );
}

/// A subnormal alignment is still non-centre: halving it must not underflow
/// before later scales multiply it back into a visible translation.
#[test]
pub(crate) fn a_subnormal_alignment_is_not_treated_as_centre() {
    let corner = Effect::Scale {
        from: -1.0,
        alignment: Alignment::new(f64::from_bits(1), 0.0),
    };
    let grow = |from| Effect::Scale {
        from,
        alignment: Alignment::CENTER,
    };
    // The product of the later scales (1e320) overflows, so the scale itself
    // rests; their offset factor, 5e-324 · 1e320, is a finite 4.9e-4 widths.
    let effects = linear(100)
        .effect(corner)
        .effect(grow(1e160))
        .effect(grow(1e160));
    let mut t = mount(Animate::new(effects, child()).trigger(Trigger::Target(0.0)));
    let expected = SIDE * f64::from_bits(1) * 1e160 * 1e160;
    let shifted = map(&mut t, (0.0, 0.0)).0;
    close(
        shifted,
        expected,
        expected * 1e-6,
        "the subnormal offset survives",
    );
}

#[test]
pub(crate) fn an_empty_transition_drives_no_frames() {
    let mut t = mount(Animate::transition(Transition::none(), child()));
    t.pump_for(ms(20));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "nothing to animate, nothing ticking"
    );
}

/// A caller's animation whose status changes are delivered by hand, without
/// any value change.
struct StatusByHand {
    value: AnimationController,
    status: std::cell::Cell<flui_animation::AnimationStatus>,
    observers: Rc<std::cell::RefCell<Vec<Option<flui_animation::StatusObserver>>>>,
}

impl std::fmt::Debug for StatusByHand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusByHand")
            .field("status", &self.status.get())
            .finish_non_exhaustive()
    }
}

impl StatusByHand {
    fn set_status(&self, status: flui_animation::AnimationStatus) {
        self.status.set(status);
        let observers: Vec<_> = self.observers.borrow().iter().flatten().cloned().collect();
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        for observer in observers {
            observer(status, &mut recovery.scope());
        }
        recovery.finish();
    }
}

impl flui_foundation::Listenable for StatusByHand {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        self.value.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.value.listen_with_recovery(relay)
    }
}

impl Animation<f64> for StatusByHand {
    fn value(&self) -> f64 {
        self.value.value()
    }

    fn status(&self) -> flui_animation::AnimationStatus {
        self.status.get()
    }

    fn is_animating(&self) -> bool {
        false
    }

    fn listen_status_with_recovery(
        &self,
        observer: flui_animation::StatusObserver,
    ) -> flui_foundation::Subscription {
        type Slots = std::cell::RefCell<Vec<Option<flui_animation::StatusObserver>>>;
        fn remove(
            slots: &Slots,
            index: usize,
            _: &mut flui_foundation::panic::RecoveryScope<'_>,
        ) -> Option<flui_animation::StatusObserver> {
            slots.borrow_mut()[index].take()
        }
        let index = {
            let mut slots = self.observers.borrow_mut();
            slots.push(Some(observer));
            slots.len() - 1
        };
        flui_foundation::Subscription::for_source(&self.observers, index, remove)
    }
}

/// A caller's animation that leaves rest in reverse at an unchanged value
/// switches an asymmetric transition to its exit effects on the next frame.
#[test]
pub(crate) fn a_side_switch_at_an_unchanged_value_repaints() {
    use flui_animation::AnimationStatus;

    let caller = Rc::new(StatusByHand {
        value: AnimationController::builder(ms(100)).build(),
        status: std::cell::Cell::new(AnimationStatus::ReverseSettled),
        observers: Rc::default(),
    });
    let transition = Transition::asymmetric(Transition::fade(), Transition::scale_in(0.5));
    let mut t = mount(
        Animate::transition(transition, child()).trigger(Trigger::Controller(
            Rc::clone(&caller) as Rc<dyn Animation<f64>>
        )),
    );
    close(opacity(&mut t), 0.0, 1e-9, "the entry starts transparent");

    caller.set_status(AnimationStatus::Reverse);
    t.pump();
    close(opacity(&mut t), 1.0, 1e-9, "the exit has no fade");
    let (left, right) = (map(&mut t, (0.0, 0.0)), map(&mut t, (SIDE, 0.0)));
    close((right.0 - left.0) / SIDE, 0.5, 1e-9, "the exit scales");
}

#[test]
pub(crate) fn switcher_duration_update_applies_to_current_entry() {
    let build = |dur: Duration, child: BoxedView| shown(AnimatedSwitcher::new(dur).child(child));

    let mut t = Tester::mount(build(ms(100), first()));
    close(
        entry_pose(&mut t, SIDE).0,
        1.0,
        1e-9,
        "first child starts fully opaque",
    );

    // Update duration from 100ms to 400ms while `first()` is still current.
    t.replace_root(build(ms(400), first()));
    t.pump();

    // Now switch to `second()`: `first()` must exit over the updated 400ms
    // duration rather than finishing at 100ms.
    t.replace_root(build(ms(400), second()));
    t.pump();
    t.pump_for(ms(100));
    assert!(
        !entries_of(&mut t, SIDE).is_empty(),
        "outgoing first entry must still be animating at 100ms of a 400ms exit"
    );
    let (alpha, _) = entry_pose(&mut t, SIDE);
    assert!(
        alpha > 0.4,
        "outgoing first entry should still be well above 0 opacity at 25% of 400ms exit, got {alpha}"
    );
}
