//! Implicitly animated widgets on a manual clock: a configuration change animates the property
//! over frames instead of snapping, and the frame shows the interpolated value.
//!
//! A row mounts the widget on the scenario tester, replaces the root with the next
//! configuration (which retargets the controller in `did_update_view`) and moves the clock with
//! `pump_for`. A root replacement advances no time; the frame after it is the first tick, which
//! anchors the run. It reads the property from the frame: an opacity or container field by
//! render type, a transform from the presented layers, a place or size from the view a
//! [`probe`] names.

use flui_animation::__runtime::VsyncDriver;
use flui_foundation::testing::child;
use flui_view::LifecycleContext;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::motion_tracks::Untold;
use flui_animation::{Cubic, Curve, MotionOverride, MotionSpec, SharedCurve, Vsync, curves};
use flui_foundation::geometry::{Angle, EdgeInsets, Matrix4, Offset, Rect, Size};
use flui_objects::RenderAnimatedOpacity;
use flui_objects::TranslationFraction;
use flui_objects::{RenderContainer, RenderOpacity, RenderSemanticsAnnotations};
use flui_painting::Alignment;
use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Tester, find};
use flui_view::environment::VsyncScope;
use flui_view::prelude::{BuildContext, StatefulView};
use flui_view::{IntoView, ViewExt, ViewState};
use flui_widgets::{
    Animated, AnimatedAlign, AnimatedContainer, AnimatedCrossFade, AnimatedDefaultTextStyle,
    AnimatedLerp, AnimatedOpacity, AnimatedPadding, AnimatedPositioned, AnimatedRotation,
    AnimatedScale, AnimatedSlide, Center, ColoredBox, CrossFadeState, GestureDetector,
    MotionBuilder, Opacity, RotationPath, Semantics, SizedBox, Stack, Text,
};

/// A 100 ms run pumped in 20 ms frames spans the run in five steps.
const FRAME: Duration = Duration::from_millis(20);
const RUN: Duration = Duration::from_millis(100);

/// Any size up to a square of `side`.
fn loose(side: f64) -> BoxConstraints {
    BoxConstraints::loose(Size::new(side, side))
}

/// Exactly `width` by `height`.
fn tight(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::tight(Size::new(width, height))
}

fn assert_target_and_curve_retarget_preserves_sample<V: flui_view::View, const N: usize>(
    tree: impl Fn(f64, SharedCurve) -> V,
    sample: impl Fn(&mut Tester) -> [f64; N],
    [initial, target, replacement]: [f64; 3],
) {
    let shown = |value, curve| framed(tree(value, curve), loose(200.0));
    let mut t = Tester::mount(shown(initial, SharedCurve::new(curves::LINEAR)));
    let initial_sample = sample(&mut t);
    t.replace_root(shown(target, SharedCurve::new(curves::LINEAR)));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let displayed = sample(&mut t);
    assert!(
        displayed
            .into_iter()
            .zip(initial_sample)
            .any(|(a, b)| (a - b).abs() > 1e-6),
        "the mounted property actually moved: {initial_sample:?} to {displayed:?}",
    );

    t.replace_root(shown(replacement, SharedCurve::new(curves::EASE_IN)));
    let retargeted = sample(&mut t);
    for (before, after) in displayed.into_iter().zip(retargeted) {
        assert!(
            (after - before).abs() < 1e-12,
            "retarget advances no time: displayed {displayed:?}, after changing target and curve {retargeted:?}",
        );
    }
    t.finish();
}

#[test]
pub(crate) fn opacity_retarget_with_a_new_curve_keeps_the_displayed_sample() {
    assert_target_and_curve_retarget_preserves_sample(
        |target, curve| {
            AnimatedOpacity::new(target)
                .child(SizedBox::new(100.0, 50.0))
                .duration(RUN)
                .curve(Untold(curve))
        },
        |t| [opacity(t)],
        [0.0, 1.0, 0.0],
    );
}

#[test]
pub(crate) fn opacity_retarget_preserves_the_painted_velocity() {
    let tree = |target, curve: SharedCurve| {
        AnimatedOpacity::new(target)
            .child(SizedBox::new(100.0, 50.0))
            .duration(Duration::from_secs(1))
            .curve(Untold(curve))
    };
    let mut t = mount(
        tree(0.0, SharedCurve::new(curves::LINEAR)),
        tight(100.0, 50.0),
    );
    t.replace_root(framed(
        tree(1.0, SharedCurve::new(curves::LINEAR)),
        tight(100.0, 50.0),
    ));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    let h = Duration::from_micros(100);
    let previous = opacity(&mut t);
    t.pump_for(h);
    let seam = opacity(&mut t);
    let arriving = (seam - previous) / h.as_secs_f64();
    assert!(
        arriving > 0.1,
        "the rendered opacity was moving before retarget"
    );
    t.replace_root(framed(
        tree(0.0, SharedCurve::new(curves::EASE_IN)),
        tight(100.0, 50.0),
    ));
    assert!((opacity(&mut t) - seam).abs() < 1e-12);
    t.pump_for(h);
    let departing = (opacity(&mut t) - seam) / h.as_secs_f64();
    assert!(
        (departing - arriving).abs() < 0.01,
        "the painted path must inherit its velocity: before {arriving}, after {departing}"
    );
    t.finish();
}

// --- Scenario tester ----------------------------------------------------------------------------

/// The name of the animated view a row reads the size of.
const VIEW: &str = "view";
/// The name of the child a row reads the place of.
const CHILD: &str = "child";

/// `view` laid out under `constraints` at the window's top-left corner.
fn framed(view: impl IntoView, constraints: BoxConstraints) -> Constrain {
    Constrain::new(constraints).child(view)
}

/// Replaces what `t` shows with `view`, named [`VIEW`], under `constraints`.
fn show(t: &mut Tester, constraints: BoxConstraints, view: impl IntoView) {
    t.replace_root(framed(probe(VIEW, view), constraints));
}

fn mount(view: impl IntoView, constraints: BoxConstraints) -> Tester {
    Tester::mount(framed(view, constraints))
}

/// `child`, named `name` so that [`bounds`] finds it.
fn probe(name: &'static str, child: impl IntoView) -> Semantics {
    Semantics::new().identifier(name).child(child)
}

/// The bounds of the view [`probe`] named `name`, in the window: under [`framed`] the animated
/// view stands at the window's origin, so a child's origin is its offset in the view.
fn bounds(t: &mut Tester, name: &str) -> Rect {
    let named = t
        .frame()
        .read_all::<Mounted<RenderSemanticsAnnotations>, Option<String>>(|annotations| {
            annotations
                .configuration()
                .configuration()
                .identifier()
                .map(str::to_owned)
        })
        .into_iter()
        .filter(|(_, identifier)| identifier.as_deref() == Some(name))
        .map(|(geometry, _)| geometry)
        .collect::<Vec<RenderGeometry>>();
    let [geometry] = named.as_slice() else {
        panic!("one {name} expected, found {}", named.len());
    };
    geometry.rect().expect("the probe is laid out")
}

fn size_of(t: &mut Tester, name: &str) -> Size {
    bounds(t, name).size()
}

fn origin_of(t: &mut Tester, name: &str) -> Offset {
    let origin = bounds(t, name).min;
    Offset::new(origin.x, origin.y)
}

/// The value of each animated opacity in the frame, in tree order.
fn opacities(t: &mut Tester) -> Vec<f64> {
    t.frame()
        .read_all::<Mounted<RenderAnimatedOpacity>, f64>(|fade| fade.configuration().opacity())
        .into_iter()
        .map(|(_, opacity)| opacity)
        .collect()
}

/// The opacity of the one animated opacity in the frame.
#[track_caller]
fn opacity(t: &mut Tester) -> f64 {
    let opacities = opacities(t);
    let [opacity] = opacities.as_slice() else {
        panic!("one animated opacity expected, found {opacities:?}");
    };
    *opacity
}

/// The matrix of the one transform layer the window presented.
fn transform(t: &mut Tester) -> Matrix4 {
    let matrices = t.frame().transforms();
    let [matrix] = matrices.as_slice() else {
        panic!("one transform layer expected, got {matrices:?}");
    };
    *matrix
}

/// The rotation of the one transform layer, in turns.
fn turns(t: &mut Tester) -> f64 {
    let matrix = transform(t);
    matrix[(1, 0)].atan2(matrix[(0, 0)]) / std::f64::consts::TAU
}

/// The horizontal scale of the one transform layer.
fn scale(t: &mut Tester) -> f64 {
    transform(t).m[0]
}

#[test]
pub(crate) fn padding_retarget_preserves_the_laid_out_velocity() {
    let tree = |padding, curve: SharedCurve| {
        framed(
            AnimatedPadding::new(padding)
                .child(probe(CHILD, SizedBox::new(20.0, 10.0)))
                .duration(Duration::from_secs(1))
                .curve(curve),
            tight(100.0, 80.0),
        )
    };
    let mut t = Tester::mount(tree(EdgeInsets::ZERO, SharedCurve::new(curves::LINEAR)));
    t.replace_root(tree(
        EdgeInsets::new(10.0, 0.0, 0.0, 20.0),
        SharedCurve::new(curves::LINEAR),
    ));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    let h = Duration::from_micros(100);
    let previous = origin_of(&mut t, CHILD);
    t.pump_for(h);
    let seam = origin_of(&mut t, CHILD);
    let arriving = [
        (seam.dx - previous.dx) / h.as_secs_f64(),
        (seam.dy - previous.dy) / h.as_secs_f64(),
    ];
    assert!(
        arriving.iter().all(|velocity| *velocity > 1.0),
        "both layout components must be moving"
    );
    t.replace_root(tree(
        EdgeInsets::new(30.0, 0.0, 0.0, 5.0),
        SharedCurve::new(curves::EASE_IN),
    ));
    assert_eq!(origin_of(&mut t, CHILD), seam);
    t.pump_for(h);
    let after = origin_of(&mut t, CHILD);
    let departing = [
        (after.dx - seam.dx) / h.as_secs_f64(),
        (after.dy - seam.dy) / h.as_secs_f64(),
    ];
    for (arriving, departing) in arriving.into_iter().zip(departing) {
        assert!(
            (arriving - departing).abs() < 0.05,
            "laid-out velocity was lost: {arriving} -> {departing}"
        );
    }
    t.finish();
}

#[test]
pub(crate) fn padding_retarget_with_a_new_curve_keeps_the_displayed_sample() {
    assert_target_and_curve_retarget_preserves_sample(
        |target, curve| {
            AnimatedPadding::new(EdgeInsets::all(target))
                .child(probe(CHILD, SizedBox::new(20.0, 10.0)))
                .duration(RUN)
                .curve(curve)
        },
        |t| {
            let offset = origin_of(t, CHILD);
            [offset.dx, offset.dy]
        },
        [0.0, 40.0, 5.0],
    );
}

#[test]
pub(crate) fn container_retarget_with_a_new_curve_keeps_the_displayed_sample() {
    assert_target_and_curve_retarget_preserves_sample(
        |target, curve| {
            probe(
                VIEW,
                AnimatedContainer::new()
                    .child(SizedBox::shrink())
                    .width(target)
                    .height(if target == 60.0 { 50.0 } else { target / 2.0 })
                    .duration(RUN)
                    .curve(curve),
            )
        },
        |t| {
            let size = size_of(t, VIEW);
            [size.width, size.height]
        },
        [20.0, 100.0, 60.0],
    );
}

#[test]
pub(crate) fn container_retarget_preserves_the_laid_out_size_velocity() {
    let tree = |width, height, curve: SharedCurve| {
        framed(
            probe(
                VIEW,
                AnimatedContainer::new()
                    .child(SizedBox::shrink())
                    .width(width)
                    .height(height)
                    .duration(Duration::from_secs(1))
                    .curve(curve),
            ),
            loose(200.0),
        )
    };
    let mut t = Tester::mount(tree(20.0, 30.0, SharedCurve::new(curves::LINEAR)));
    t.replace_root(tree(100.0, 90.0, SharedCurve::new(curves::LINEAR)));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    // Layout rounds sizes to hundredths of a logical pixel. A 5 ms interval
    // resolves both moving axes; the tolerance includes that quantization.
    let h = Duration::from_millis(5);
    let previous = size_of(&mut t, VIEW);
    t.pump_for(h);
    let seam = size_of(&mut t, VIEW);
    let arriving = [
        (seam.width - previous.width) / h.as_secs_f64(),
        (seam.height - previous.height) / h.as_secs_f64(),
    ];
    assert!(
        arriving.iter().all(|v| *v > 1.0),
        "size must be moving: previous {previous:?}, seam {seam:?}, velocities {arriving:?}"
    );
    t.replace_root(tree(40.0, 10.0, SharedCurve::new(curves::EASE_IN)));
    assert_eq!(size_of(&mut t, VIEW), seam);
    t.pump_for(h);
    let after = size_of(&mut t, VIEW);
    let departing = [
        (after.width - seam.width) / h.as_secs_f64(),
        (after.height - seam.height) / h.as_secs_f64(),
    ];
    for (arriving, departing) in arriving.into_iter().zip(departing) {
        assert!(
            (arriving - departing).abs() < 5.0,
            "container size velocity was lost: {arriving} -> {departing}"
        );
    }
    t.finish();
}

/// The animation is seen through curves no track can state: a track's run records its rest.
#[test]
pub(crate) fn container_color_retarget_preserves_painted_alpha_progress() {
    let alpha = |t: &mut Tester| {
        t.frame()
            .draw_list()
            .rects()
            .first()
            .map_or(0.0, |(_, color)| f64::from(color.alpha_f32()))
    };
    let tree = |color, curve: SharedCurve| {
        framed(
            AnimatedContainer::new()
                .child(SizedBox::square(20.0))
                .color(color)
                .duration(Duration::from_secs(1))
                .curve(curve),
            loose(200.0),
        )
    };
    let mut t = Tester::mount(tree(
        Color::TRANSPARENT,
        SharedCurve::new(Untold(curves::LINEAR)),
    ));
    t.replace_root(tree(Color::WHITE, SharedCurve::new(Untold(curves::LINEAR))));
    t.pump_for(Duration::from_millis(1));
    for (delta, progress) in [(30, 0.03_f64), (10, 0.04)] {
        t.pump_for(Duration::from_millis(delta));
        let expected = progress * progress * (3.0 - 2.0 * progress);
        assert!(
            (alpha(&mut t) - expected).abs() < 1e-8,
            "implicit container must record fractional alpha: {} vs {expected}",
            alpha(&mut t)
        );
    }
    t.pump_for(Duration::from_millis(210));
    let h = Duration::from_millis(20);
    let previous = alpha(&mut t);
    t.pump_for(h);
    let seam = alpha(&mut t);
    let arriving = seam - previous;
    assert!(
        arriving >= 3.0 / 255.0,
        "painted alpha must be moving: {arriving}"
    );
    t.replace_root(tree(
        Color::BLACK,
        SharedCurve::new(Untold(curves::EASE_IN)),
    ));
    assert_eq!(alpha(&mut t), seam);
    t.pump_for(h);
    let departing = alpha(&mut t) - seam;
    assert!(
        (departing - arriving).abs() <= 2.0 / 255.0,
        "painted alpha progress was lost: {arriving} -> {departing}"
    );
    t.finish();
}

#[test]
pub(crate) fn container_property_motion_settles_and_unmounts_independently() {
    for spring in [false, true] {
        let curve = SharedCurve::new(curves::LINEAR);
        let tree = |size, scale, color| {
            let mut container = AnimatedContainer::new()
                .child(SizedBox::shrink())
                .width(size)
                .height(size)
                .color(color)
                .transform(Matrix4::scaling(scale, scale, 1.0))
                .duration(RUN)
                .curve(curve.clone());
            if spring {
                container = container.spring(
                    flui_animation::SpringDescription::with_damping_ratio(1.0, 100.0, 1.0)
                        .expect("admitted spring"),
                );
            }
            container
        };
        let space = loose(200.0);
        let mut t = mount(SizedBox::shrink(), space);
        let registry = t.platform().vsync();
        show(&mut t, space, tree(20.0, 1.0, Color::BLACK));
        show(&mut t, space, tree(100.0, 2.0, Color::BLACK));
        t.pump_for(Duration::from_millis(1));
        t.pump_for(Duration::from_millis(40));
        let seam = size_of(&mut t, VIEW);
        assert!(seam.width > 20.0 && seam.width < 100.0);
        show(&mut t, space, tree(100.0, 2.0, Color::WHITE));
        assert_eq!(size_of(&mut t, VIEW), seam);
        t.pump_for(if spring {
            Duration::from_secs(3)
        } else {
            Duration::from_millis(60)
        });
        let settled = size_of(&mut t, VIEW);
        assert_eq!(
            (settled.width, settled.height),
            (100.0, 100.0),
            "color replacement cannot delay size settlement"
        );
        assert_eq!(layer_scale(&mut t), 2.0);
        show(&mut t, space, SizedBox::square(10.0));
        assert!(
            registry.is_empty(),
            "all property owners withdraw on unmount"
        );
        t.finish();
    }
}

/// A border a twentieth of `size` wide: as it grows the tree moves it.
fn bordered(size: f64) -> BoxDecoration {
    let side = BorderSide::new(Color::BLACK, size / 20.0, BorderStyle::Solid);
    BoxDecoration::new().set_border(Some(Border::all(side)))
}

/// A linear curve that tells its slope `accepted` times, and no number after that.
struct RefusingCurve {
    calls: Arc<AtomicUsize>,
    accepted: usize,
}

impl Curve for RefusingCurve {
    fn transform(&self, t: f64) -> f64 {
        t
    }

    fn slope(&self, _t: f64) -> f64 {
        if self.calls.fetch_add(1, Ordering::Relaxed) < self.accepted {
            1.0
        } else {
            f64::NAN
        }
    }
}

/// The properties a container is given, each with those before it, in the order it prepares them.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Given {
    SizeAndTransform,
    Color,
    Decoration,
}

/// A container whose every property differs with `size` and `scale`.
fn sent_container(size: f64, scale: f64, given: Given, curve: SharedCurve) -> AnimatedContainer {
    let mut container = AnimatedContainer::new()
        .child(SizedBox::shrink())
        .width(size)
        .height(size)
        .transform(Matrix4::scaling(scale, scale, 1.0))
        .duration(RUN)
        .curve(curve);
    if given >= Given::Color {
        container = container.color(if scale == 3.0 {
            Color::RED
        } else {
            Color::BLUE
        });
    }
    if given >= Given::Decoration {
        container = container.decoration(bordered(size));
    }
    container
}

/// How many slopes the update of a container that is refused none asks its curve for.
fn slopes_of_an_update(given: Given) -> usize {
    let linear = SharedCurve::new(curves::LINEAR);
    let before = sent_container(20.0, 1.0, given, linear);
    let space = loose(300.0);
    let mut t = mount(probe(VIEW, before), space);
    let calls = Arc::new(AtomicUsize::new(0));
    let curve = SharedCurve::new(RefusingCurve {
        calls: Arc::clone(&calls),
        accepted: usize::MAX,
    });
    show(&mut t, space, sent_container(200.0, 3.0, given, curve));
    let asked = calls.load(Ordering::Relaxed);
    t.finish();
    asked
}

fn assert_refused_container_motion_preserves_the_admitted_run(accepted_slopes: usize) {
    let tree = |size, scale, curve| sent_container(size, scale, Given::Decoration, curve);
    let linear = || SharedCurve::new(curves::LINEAR);
    let space = loose(300.0);
    let mut t = mount(SizedBox::shrink(), space);
    let registry = t.platform().vsync();
    show(&mut t, space, tree(20.0, 1.0, linear()));
    show(&mut t, space, tree(100.0, 2.0, linear()));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    let seam = size_of(&mut t, VIEW);
    let scale = layer_scale(&mut t);
    assert!(seam.width > 20.0 && seam.width < 100.0);
    assert!(scale > 1.0 && scale < 2.0);

    let calls = Arc::new(AtomicUsize::new(0));
    show(
        &mut t,
        space,
        tree(
            200.0,
            3.0,
            SharedCurve::new(RefusingCurve {
                calls: Arc::clone(&calls),
                accepted: accepted_slopes,
            }),
        ),
    );
    assert!(
        calls.load(Ordering::Relaxed) > accepted_slopes,
        "the update must encounter refusal"
    );
    assert_eq!(size_of(&mut t, VIEW), seam);
    assert_eq!(layer_scale(&mut t), scale);
    t.pump_for(Duration::from_millis(60));
    let settled = size_of(&mut t, VIEW);
    assert_eq!(
        (settled.width, settled.height),
        (100.0, 100.0),
        "refused motion must preserve both previously admitted goals"
    );
    assert_eq!(
        layer_scale(&mut t),
        2.0,
        "refused progress must preserve the previously admitted matrix run"
    );
    let shown = t
        .frame()
        .read_all::<Mounted<RenderContainer>, _>(|container| {
            let container = container.configuration();
            (container.color(), container.decoration().cloned())
        });
    let [(_, look)] = shown.as_slice() else {
        panic!("one container expected, found {}", shown.len());
    };
    assert_eq!(
        *look,
        (Some(Color::BLUE), Some(bordered(100.0))),
        "a refused property must preserve the admitted look"
    );

    show(&mut t, space, tree(200.0, 4.0, linear()));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(RUN);
    let recovered = size_of(&mut t, VIEW);
    assert_eq!((recovered.width, recovered.height), (200.0, 200.0));
    assert_eq!(layer_scale(&mut t), 4.0);
    show(&mut t, space, SizedBox::shrink());
    assert!(registry.is_empty());
    t.finish();
}

#[test]
pub(crate) fn container_refused_property_motion_preserves_the_admitted_goals() {
    // A scalar segment prepares its start and end slopes. Width prepares
    // successfully; the same curve then refuses height preparation.
    assert_refused_container_motion_preserves_the_admitted_run(2);
}

#[test]
pub(crate) fn container_refused_transform_motion_preserves_the_admitted_matrix() {
    assert_refused_container_motion_preserves_the_admitted_run(0);
    // Both numeric segments prepare before matrix progress refuses its slope.
    assert_refused_container_motion_preserves_the_admitted_run(4);
}

/// Refuses each slope that `last` adds to those of the properties before it.
fn assert_refusing_a_property_preserves_the_admitted_run(before: Given, last: Given) {
    let (before, with_it) = (slopes_of_an_update(before), slopes_of_an_update(last));
    assert!(before < with_it, "the property has a motion of its own");
    for accepted in before..with_it {
        assert_refused_container_motion_preserves_the_admitted_run(accepted);
    }
}

#[test]
pub(crate) fn container_refused_colour_motion_preserves_the_admitted_goals() {
    assert_refusing_a_property_preserves_the_admitted_run(Given::SizeAndTransform, Given::Color);
}

#[test]
pub(crate) fn container_refused_decoration_motion_preserves_the_admitted_goals() {
    assert_refusing_a_property_preserves_the_admitted_run(Given::Color, Given::Decoration);
}

#[test]
pub(crate) fn an_absent_container_transform_owns_no_frame_registration() {
    let tree = |transform: Option<Matrix4>| {
        let mut container = AnimatedContainer::new()
            .child(SizedBox::new(20.0, 20.0))
            .duration(RUN)
            .curve(curves::LINEAR);
        if let Some(transform) = transform {
            container = container.transform(transform);
        }
        container
    };
    let space = loose(200.0);
    let mut t = mount(SizedBox::shrink(), space);
    let registry = t.platform().vsync();
    show(&mut t, space, tree(None));
    assert!(
        registry.is_empty(),
        "absent properties have no motion owner to register"
    );
    show(&mut t, space, tree(Some(Matrix4::scaling(2.0, 2.0, 1.0))));
    assert_eq!(
        layer_scale(&mut t),
        2.0,
        "appearance snaps to its only endpoint"
    );
    assert!(!registry.is_empty());
    show(&mut t, space, tree(Some(Matrix4::scaling(4.0, 4.0, 1.0))));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    assert!(layer_scale(&mut t) > 2.0 && layer_scale(&mut t) < 4.0);
    show(&mut t, space, tree(None));
    assert!(
        registry.is_empty(),
        "disappearance withdraws the moving transform owner"
    );
    assert_eq!(t.frame().transforms(), [] as [Matrix4; 0]);
    show(&mut t, space, tree(Some(Matrix4::scaling(3.0, 3.0, 1.0))));
    assert_eq!(layer_scale(&mut t), 3.0);
    show(&mut t, space, SizedBox::shrink());
    assert!(registry.is_empty());
    t.finish();
}

fn assert_registry_migration_survives_a_wake_failure<V: flui_view::View>(
    tree: impl Fn(Vsync, bool) -> V,
) {
    use std::cell::Cell;
    use std::rc::Rc;
    let space = loose(300.0);
    let mut t = mount(SizedBox::shrink(), space);
    let outer = t.platform().vsync();
    let old = Vsync::new();
    let driver = VsyncDriver::new();
    let next = driver.vsync().clone();
    outer.attach_child(&old).expect("old child attaches");
    outer.attach_child(&next).expect("next child attaches");
    show(&mut t, space, tree(old.clone(), false));
    show(&mut t, space, tree(old.clone(), true));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    assert!(old.has_running());
    let woke = Rc::new(Cell::new(false));
    let migrated = Rc::new(Cell::new(false));
    driver.set_frame_requester(Some(Rc::new({
        let woke = Rc::clone(&woke);
        let migrated = Rc::clone(&migrated);
        let old = old.clone();
        move || {
            woke.set(true);
            migrated.set(old.is_empty());
            panic!("migration wake failed");
        }
    })));
    // The owner-call boundary may contain the callback failure. In either
    // case every property belongs to the new scope before it can wake.
    let _outcome = flui_foundation::panic::catch(|| {
        show(&mut t, space, tree(next.clone(), true));
    });
    assert!(
        woke.get(),
        "the new registry must encounter the failing wake hook"
    );
    assert!(
        old.is_empty(),
        "a wake failure must not leave any property on its previous clock"
    );
    assert!(
        migrated.get(),
        "all properties must leave the old registry before the wake callback"
    );
    driver.set_frame_requester(None);
    show(&mut t, space, SizedBox::shrink());
    show(&mut t, space, tree(next.clone(), false));
    show(&mut t, space, tree(next.clone(), true));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_secs(1));
    assert!(!next.has_running());
    show(&mut t, space, SizedBox::shrink());
    assert!(old.is_empty() && next.is_empty());
    t.finish();
}

#[test]
pub(crate) fn container_registry_migration_finishes_before_a_wake_failure() {
    assert_registry_migration_survives_a_wake_failure(|registry, changed| {
        let size = if changed { 100.0 } else { 20.0 };
        let scale = if changed { 2.0 } else { 1.0 };
        let color = if changed { Color::RED } else { Color::BLUE };
        VsyncScope::new(
            registry,
            AnimatedContainer::new()
                .child(SizedBox::shrink())
                .width(size)
                .height(size)
                .color(color)
                .decoration(bordered(size))
                .transform(Matrix4::scaling(scale, scale, 1.0))
                .duration(RUN)
                // Told to no raster side, the colour runs as an animation on the registry.
                .curve(Untold(curves::LINEAR)),
        )
    });
}

#[test]
pub(crate) fn align_registry_migration_finishes_before_a_wake_failure() {
    assert_registry_migration_survives_a_wake_failure(|registry, changed| {
        let (alignment, factor) = if changed {
            (Alignment::BOTTOM_RIGHT, 2.0)
        } else {
            (Alignment::TOP_LEFT, 1.0)
        };
        VsyncScope::new(
            registry,
            AnimatedAlign::new(alignment)
                .child(SizedBox::new(20.0, 20.0))
                .width_factor(factor)
                .height_factor(factor)
                .duration(RUN)
                .curve(curves::LINEAR),
        )
    });
}

#[test]
pub(crate) fn align_retarget_with_a_new_curve_keeps_the_displayed_sample() {
    assert_target_and_curve_retarget_preserves_sample(
        |target, curve| {
            AnimatedAlign::new(if target == 0.0 {
                Alignment::TOP_LEFT
            } else {
                Alignment::BOTTOM_RIGHT
            })
            .child(probe(CHILD, SizedBox::new(20.0, 10.0)))
            .duration(RUN)
            .curve(curve)
        },
        |t| {
            let offset = origin_of(t, CHILD);
            [offset.dx, offset.dy]
        },
        [0.0, 1.0, 0.0],
    );
}

#[test]
pub(crate) fn align_retarget_preserves_the_laid_out_velocity() {
    let tree = |target, curve: SharedCurve| {
        framed(
            AnimatedAlign::new(target)
                .child(probe(CHILD, SizedBox::new(20.0, 10.0)))
                .duration(Duration::from_secs(1))
                .curve(curve),
            tight(100.0, 80.0),
        )
    };
    let mut t = Tester::mount(tree(Alignment::TOP_LEFT, SharedCurve::new(curves::LINEAR)));
    let position = |t: &mut Tester| origin_of(t, CHILD);
    t.replace_root(tree(
        Alignment::BOTTOM_RIGHT,
        SharedCurve::new(curves::LINEAR),
    ));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    // One-sided second-order differences, `(3x(0) − 4x(∓h) + x(∓2h)) / 2h`:
    // the departing segment accelerates, and a first-order difference would
    // read half a step of that acceleration as lost velocity.
    let h = Duration::from_micros(100);
    let earlier = position(&mut t);
    t.pump_for(h);
    let previous = position(&mut t);
    t.pump_for(h);
    let seam = position(&mut t);
    let rate = |near: f64, middle: f64, far: f64| {
        (3.0 * near - 4.0 * middle + far) / (2.0 * h.as_secs_f64())
    };
    let arriving = [
        rate(seam.dx, previous.dx, earlier.dx),
        rate(seam.dy, previous.dy, earlier.dy),
    ];
    assert!(arriving.iter().all(|velocity| *velocity > 1.0));
    t.replace_root(tree(Alignment::TOP_LEFT, SharedCurve::new(curves::EASE_IN)));
    assert_eq!(position(&mut t), seam, "the layout seam must be continuous");
    t.pump_for(h);
    let after = position(&mut t);
    t.pump_for(h);
    let later = position(&mut t);
    let departing = [
        -rate(seam.dx, after.dx, later.dx),
        -rate(seam.dy, after.dy, later.dy),
    ];
    for (arriving, departing) in arriving.into_iter().zip(departing) {
        assert!(
            (arriving - departing).abs() < 0.1,
            "laid-out alignment velocity was lost: {arriving} -> {departing}"
        );
    }
    t.finish();
}

#[test]
pub(crate) fn align_changes_leave_an_unchanged_factor_on_its_original_deadline() {
    let curve = SharedCurve::new(curves::LINEAR);
    let tree = |alignment, factor| {
        framed(
            probe(
                VIEW,
                AnimatedAlign::new(alignment)
                    .child(SizedBox::square(10.0))
                    .width_factor(factor)
                    .duration(RUN)
                    .curve(curve.clone()),
            ),
            loose(200.0),
        )
    };
    let mut t = Tester::mount(tree(Alignment::CENTER, 2.0));
    t.replace_root(tree(Alignment::BOTTOM_RIGHT, 5.0));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    let seam = size_of(&mut t, VIEW).width;
    assert!(seam > 20.0 && seam < 50.0, "factor motion is live: {seam}");
    t.replace_root(tree(Alignment::TOP_LEFT, 5.0));
    assert_eq!(size_of(&mut t, VIEW).width, seam);
    t.pump_for(Duration::from_millis(60));
    assert_eq!(
        size_of(&mut t, VIEW).width,
        50.0,
        "changing alignment must not extend the factor's deadline"
    );
    t.finish();
}

#[test]
pub(crate) fn align_spring_settles_and_optional_factors_snap_independently() {
    let tree = |alignment, width: Option<f64>| {
        let mut align = AnimatedAlign::new(alignment)
            .child(probe(CHILD, SizedBox::square(10.0)))
            .spring(
                flui_animation::SpringDescription::with_damping_ratio(1.0, 100.0, 1.0)
                    .expect("admitted spring"),
            );
        if let Some(width) = width {
            align = align.width_factor(width);
        }
        align
    };
    let space = loose(200.0);
    let mut t = mount(SizedBox::shrink(), space);
    let registry = t.platform().vsync();
    show(&mut t, space, tree(Alignment::TOP_LEFT, None));
    assert_eq!(size_of(&mut t, VIEW).width, 200.0);
    show(&mut t, space, tree(Alignment::BOTTOM_RIGHT, Some(3.0)));
    assert_eq!(size_of(&mut t, VIEW).width, 30.0);
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(200));
    let seam = origin_of(&mut t, CHILD).dx;
    assert!(seam > 0.0 && seam < 20.0, "alignment spring moved: {seam}");
    show(&mut t, space, tree(Alignment::BOTTOM_RIGHT, None));
    assert_eq!(size_of(&mut t, VIEW).width, 200.0);
    t.pump_for(Duration::from_secs(3));
    assert_eq!(origin_of(&mut t, CHILD).dx, 190.0);
    assert_eq!(origin_of(&mut t, CHILD).dy, 190.0);
    show(&mut t, space, SizedBox::square(10.0));
    assert!(registry.is_empty(), "unmount withdraws all property motion");
    t.finish();
}

#[test]
pub(crate) fn invalid_align_targets_preserve_all_running_layout_properties() {
    let curve = SharedCurve::new(curves::LINEAR);
    let tree = |alignment, factor| {
        framed(
            probe(
                VIEW,
                AnimatedAlign::new(alignment)
                    .child(probe(CHILD, SizedBox::square(10.0)))
                    .width_factor(factor)
                    .duration(RUN)
                    .curve(curve.clone()),
            ),
            loose(200.0),
        )
    };
    let mut t = Tester::mount(tree(Alignment::TOP_LEFT, 2.0));
    t.replace_root(tree(Alignment::BOTTOM_RIGHT, 5.0));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    let size = size_of(&mut t, VIEW);
    let offset = origin_of(&mut t, CHILD);
    t.replace_root(tree(Alignment::TOP_LEFT, f64::NAN));
    assert_eq!(size_of(&mut t, VIEW), size);
    assert_eq!(origin_of(&mut t, CHILD), offset);
    t.pump_for(Duration::from_millis(60));
    assert_eq!(size_of(&mut t, VIEW).width, 50.0);
    let offset = origin_of(&mut t, CHILD);
    assert_eq!(offset.dx, 40.0);
    assert_eq!(offset.dy, 190.0);
    t.finish();
}

/// Along curves the raster side cannot evaluate, so that each frame shows the value of its own
/// time; `motion_tracks` reads the same seams under a track.
#[test]
pub(crate) fn rotation_retarget_preserves_the_painted_velocity() {
    let straight = || SharedCurve::new(Untold(STRAIGHT));
    let tree = |target, curve: SharedCurve| {
        framed(
            AnimatedRotation::new(Angle::from_turns(target))
                .child(SizedBox::new(20.0, 10.0))
                .path(RotationPath::Numeric)
                .duration(Duration::from_secs(1))
                .curve(curve),
            tight(100.0, 80.0),
        )
    };
    let mut t = Tester::mount(tree(0.0, straight()));
    t.replace_root(tree(0.25, straight()));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    let h = Duration::from_micros(100);
    let previous = turns(&mut t);
    t.pump_for(h);
    let seam = turns(&mut t);
    let arriving = (seam - previous) / h.as_secs_f64();
    assert!(arriving > 0.1, "the painted rotation was moving");
    t.replace_root(tree(0.0, SharedCurve::new(Untold(curves::EASE_IN))));
    assert!((turns(&mut t) - seam).abs() < 1e-12);
    t.pump_for(h);
    let departing = (turns(&mut t) - seam) / h.as_secs_f64();
    assert!(
        (departing - arriving).abs() < 0.01,
        "rotation must inherit velocity: before {arriving}, after {departing}"
    );
    t.finish();
}

#[test]
pub(crate) fn rotation_retarget_with_a_new_curve_keeps_the_displayed_sample() {
    assert_target_and_curve_retarget_preserves_sample(
        |target, curve| {
            AnimatedRotation::new(Angle::from_turns(target))
                .child(SizedBox::new(20.0, 10.0))
                .path(RotationPath::Numeric)
                .duration(RUN)
                .curve(Untold(curve))
        },
        |t| [turns(t)],
        [0.125, 0.375, 0.125],
    );
}

#[test]
pub(crate) fn changing_only_the_curve_keeps_the_existing_deadline() {
    let tree = |target, curve: SharedCurve| {
        AnimatedOpacity::new(target)
            .child(SizedBox::new(100.0, 50.0))
            .duration(RUN)
            .curve(Untold(curve))
    };
    let space = tight(100.0, 50.0);
    let mut t = mount(SizedBox::shrink(), space);
    let registry = t.platform().vsync();
    show(&mut t, space, tree(0.0, SharedCurve::new(curves::LINEAR)));
    show(&mut t, space, tree(1.0, SharedCurve::new(curves::LINEAR)));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let linear = opacity(&mut t);
    assert!(linear > 0.1 && linear < 0.3);
    show(&mut t, space, tree(1.0, SharedCurve::new(curves::EASE_IN)));
    t.pump_for(RUN.checked_sub(FRAME).expect("run exceeds one frame"));
    assert_eq!(
        opacity(&mut t),
        1.0,
        "a curve-only update does not restart time"
    );
    show(&mut t, space, SizedBox::shrink());
    assert!(
        registry.is_empty(),
        "unmount releases the owning controller"
    );
    t.finish();
}

#[test]
pub(crate) fn changing_only_the_duration_preserves_motion_and_sets_a_new_deadline() {
    for duration in [Duration::from_millis(400), Duration::from_secs(2)] {
        let tree = |target, duration| {
            AnimatedOpacity::new(target)
                .child(SizedBox::new(100.0, 50.0))
                .duration(duration)
                .curve(Untold(curves::LINEAR))
        };
        let space = tight(100.0, 50.0);
        let mut t = mount(SizedBox::shrink(), space);
        let registry = t.platform().vsync();
        show(&mut t, space, tree(0.0, Duration::from_secs(1)));
        show(&mut t, space, tree(1.0, Duration::from_secs(1)));
        t.pump_for(Duration::from_millis(1));
        t.pump_for(Duration::from_millis(250));
        let h = Duration::from_micros(10);
        let earlier = opacity(&mut t);
        t.pump_for(h);
        let previous = opacity(&mut t);
        t.pump_for(h);
        let seam = opacity(&mut t);
        let arriving = (3.0 * seam - 4.0 * previous + earlier) / (2.0 * h.as_secs_f64());
        assert!(seam > 0.0 && seam < 1.0 && arriving > 0.1);

        show(&mut t, space, tree(1.0, duration));
        assert_eq!(
            opacity(&mut t),
            seam,
            "duration update holds the painted position"
        );
        t.pump_for(h);
        let departing = (opacity(&mut t) - seam) / h.as_secs_f64();
        assert!(
            (departing - arriving).abs() < 0.001,
            "{duration:?}: painted velocity {arriving} became {departing}"
        );

        // The unique cubic matching position and velocity at both ends has
        // midpoint (start + target)/2 + duration * start_velocity/8.
        // This oracle observes paint only, never the motion kernel's samples.
        t.pump_for(
            (duration / 2)
                .checked_sub(h)
                .expect("half duration exceeds the probe"),
        );
        let expected = seam.midpoint(1.0) + duration.as_secs_f64() * arriving / 8.0;
        assert!(
            (opacity(&mut t) - expected).abs() < 1e-6,
            "{duration:?}: the configured duration must shape the painted trajectory"
        );
        assert!(registry.has_running(), "the new deadline has not arrived");
        t.pump_for(duration / 2);
        assert_eq!(opacity(&mut t), 1.0);
        assert!(
            !registry.has_running(),
            "the run ends at the configured deadline"
        );
        t.pump_for(Duration::from_millis(100));
        assert_eq!(
            t.frame().report().pipeline.frames_produced,
            0,
            "the settled owner requests no paint"
        );
        show(&mut t, space, SizedBox::shrink());
        assert!(registry.is_empty(), "unmount releases the owner");
        t.finish();
    }
}

#[test]
pub(crate) fn swapping_the_scope_registry_preserves_an_implicit_run() {
    let old = Vsync::new();
    let new = Vsync::new();
    let tree = |registry: Vsync, target| {
        VsyncScope::new(
            registry,
            AnimatedOpacity::new(target)
                .child(SizedBox::new(100.0, 50.0))
                .duration(RUN)
                .curve(Untold(curves::EASE_IN_OUT)),
        )
    };
    let space = tight(100.0, 50.0);
    let mut t = mount(SizedBox::shrink(), space);
    let window = t.platform().vsync();
    for scope in [&old, &new] {
        window.attach_child(scope).expect("a scope of the window");
    }
    show(&mut t, space, tree(old.clone(), 0.0));
    show(&mut t, space, tree(old.clone(), 1.0));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let displayed = opacity(&mut t);
    assert!(displayed > 0.0 && displayed < 1.0);

    show(&mut t, space, tree(new.clone(), 1.0));
    assert!(
        old.is_empty(),
        "the retained widget releases its old registry"
    );
    assert_eq!(new.len(), 1);
    t.pump_for(Duration::ZERO);
    assert!((opacity(&mut t) - displayed).abs() < 1e-9);
    t.pump_for(FRAME);
    assert!(opacity(&mut t) > displayed);

    show(&mut t, space, SizedBox::shrink());
    assert!(new.is_empty(), "unmount releases the owning handle");
    t.finish();
}

#[test]
pub(crate) fn switching_entries_migrate_their_incoming_and_outgoing_runs() {
    exercise_switching_registry(false);
}

#[test]
pub(crate) fn switching_entries_finish_migration_before_a_wake_failure() {
    exercise_switching_registry(true);
}

#[test]
pub(crate) fn outgoing_switcher_retirement_preserves_independent_captures() {
    child::of_this_test().run(|| {
        use flui_view::{BoxedView, StatelessView, ValueKey};
        use flui_widgets::AnimatedSwitcher;
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        #[derive(Clone, StatelessView)]
        struct ObservedView {
            #[view(key)]
            key: ValueKey<u64>,
            role: &'static str,
            child: BoxedView,
            armed: Rc<Cell<bool>>,
            fail_once: Rc<Cell<bool>>,
            drops: Rc<RefCell<Vec<(&'static str, bool)>>>,
        }
        impl StatelessView for ObservedView {
            fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
                self.child.clone()
            }
        }
        impl Drop for ObservedView {
            fn drop(&mut self) {
                if !self.armed.get() {
                    return;
                }
                let panicking = std::thread::panicking();
                self.drops.borrow_mut().push((self.role, panicking));
                assert!(
                    !(self.role == "outgoing child" && self.fail_once.replace(false)),
                    "outgoing switcher capture failed"
                );
            }
        }

        let armed = Rc::new(Cell::new(false));
        let fail_once = Rc::new(Cell::new(true));
        let drops = Rc::new(RefCell::new(Vec::new()));
        let template = AnimatedSwitcher::new(RUN).transition_builder({
            let (armed, fail_once, drops) = (armed.clone(), fail_once.clone(), drops.clone());
            move |child, animation| {
                ObservedView {
                    key: ValueKey::new(99),
                    role: "transition",
                    child: AnimatedSwitcher::default_transition_builder(child, animation),
                    armed: armed.clone(),
                    fail_once: fail_once.clone(),
                    drops: drops.clone(),
                }
                .boxed()
            }
        });
        let tree = |replacement| {
            template.clone().child(ObservedView {
                key: ValueKey::new(u64::from(replacement)),
                role: if replacement {
                    "incoming child"
                } else {
                    "outgoing child"
                },
                child: SizedBox::new(100.0, 100.0).boxed(),
                armed: armed.clone(),
                fail_once: fail_once.clone(),
                drops: drops.clone(),
            })
        };
        let space = tight(100.0, 100.0);
        let mut t = mount(SizedBox::shrink(), space);
        let registry = t.platform().vsync();
        show(&mut t, space, tree(false));
        show(&mut t, space, tree(true));
        for _ in 0..4 {
            t.pump_for(FRAME);
        }
        assert_eq!(opacities(&mut t).len(), 2);
        armed.set(true);
        for _ in 0..4 {
            t.pump_for(FRAME);
            if !fail_once.get() {
                break;
            }
        }
        armed.set(false);
        assert!(!fail_once.get(), "the actual outgoing capture must retire");
        // The last owner of the shared view is its element, freed once the frame is out: the frame is
        // shown and the failure is told of by the view (ADR-0541 §4).
        let late = t.take_destructor_panics();
        let [panic] = late.as_slice() else {
            panic!("one failure, got {late:?}");
        };
        assert!(panic.destroyed.ends_with("ObservedView"), "{panic}");
        assert_eq!(panic.message, "outgoing switcher capture failed");
        assert!(
            !drops
                .borrow()
                .iter()
                .any(|(role, panicking)| *role == "transition" && *panicking),
            "an independent transition cannot retire during the outgoing child failure: {:?}",
            drops.borrow()
        );
        show(&mut t, space, SizedBox::new(100.0, 100.0));
        assert!(registry.is_empty(), "faulted switcher owners are withdrawn");
        show(&mut t, space, tree(false));
        show(&mut t, space, tree(true));
        for _ in 0..6 {
            t.pump_for(FRAME);
        }
        assert_eq!(opacities(&mut t).len(), 1);
        t.finish();
    });
}

fn exercise_switching_registry(fail_wake: bool) {
    use flui_widgets::{AnimatedSwitcher, ColoredBox};

    let old = Vsync::new();
    let driver = VsyncDriver::new();
    let next = driver.vsync().clone();
    let tree = |registry, replacement| {
        let child = if replacement {
            ColoredBox::new(Color::rgb(10, 20, 30)).boxed()
        } else {
            SizedBox::new(100.0, 100.0).boxed()
        };
        VsyncScope::new(registry, AnimatedSwitcher::new(RUN).child(child))
    };
    let space = tight(100.0, 100.0);
    let mut t = mount(SizedBox::shrink(), space);
    let window = t.platform().vsync();
    for scope in [&old, &next] {
        window.attach_child(scope).expect("a scope of the window");
    }
    show(&mut t, space, tree(old.clone(), false));
    show(&mut t, space, tree(old.clone(), true));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let mut samples = opacities(&mut t);
    assert_eq!(samples.len(), 2, "both cross-fade participants are present");
    assert!(samples.iter().all(|value| *value > 0.0 && *value < 1.0));
    assert!(old.has_running());

    let woke = std::rc::Rc::new(std::cell::Cell::new(false));
    let committed = std::rc::Rc::new(std::cell::Cell::new(true));
    if fail_wake {
        driver.set_frame_requester(Some(std::rc::Rc::new({
            let (woke, committed, old) = (woke.clone(), committed.clone(), old.clone());
            move || {
                woke.set(true);
                committed.set(committed.get() && old.is_empty());
                panic!("switcher migration wake failed");
            }
        })));
    }
    let outcome = flui_foundation::panic::catch(|| {
        show(&mut t, space, tree(next.clone(), true));
    });
    if let Err(payload) = outcome {
        assert!(fail_wake);
        assert_eq!(payload.text(), Some("switcher migration wake failed"));
    }
    driver.set_frame_requester(None);
    assert!(old.is_empty(), "incoming and outgoing owners both migrate");
    if fail_wake {
        assert!(woke.get(), "migration reaches the failing hook");
        assert!(
            committed.get(),
            "all seats transfer before the first callout"
        );
        assert!(
            next.is_empty(),
            "the failed lifecycle actor retires all its owners"
        );
        show(&mut t, space, SizedBox::shrink());
        show(&mut t, space, tree(next.clone(), false));
        show(&mut t, space, tree(next.clone(), true));
        t.pump_for(FRAME);
        t.pump_for(FRAME);
        samples = opacities(&mut t);
        assert_eq!(
            samples.len(),
            2,
            "a fresh actor starts both cross-fade participants"
        );
        assert!(samples.iter().all(|value| *value > 0.0 && *value < 1.0));
    }
    t.pump_for(Duration::ZERO);
    for (now, before) in opacities(&mut t).into_iter().zip(&samples) {
        assert!((now - before).abs() < 1e-8);
    }
    t.pump_for(FRAME);
    for (now, before) in opacities(&mut t).into_iter().zip(&samples) {
        let advanced = now;
        assert!(advanced > 0.0 && advanced < 1.0);
        assert!(
            (advanced - before).abs() > 0.01,
            "each cross-fade run advances"
        );
    }
    t.pump_for(RUN);
    let remaining = opacities(&mut t);
    assert_eq!(
        remaining.len(),
        1,
        "the outgoing child retires after completion"
    );
    assert_eq!(remaining[0], 1.0);
    assert!(!next.has_running());
    show(&mut t, space, SizedBox::shrink());
    assert!(next.is_empty());
    t.finish();
}

#[test]
pub(crate) fn a_detached_ticker_mode_lands_an_implicit_run() {
    for closed_parent in [false, true] {
        let driver = VsyncDriver::new();
        let parent = driver.vsync().clone();
        if closed_parent {
            driver.prepare_close().finish();
        }
        let tree = |target| {
            let mode = flui_widgets::TickerMode::new(
                AnimatedOpacity::new(target)
                    .child(SizedBox::new(100.0, 50.0))
                    .duration(RUN),
            );
            if closed_parent {
                VsyncScope::new(parent.clone(), mode)
            } else {
                VsyncScope::detached(mode)
            }
        };
        let mut t = mount(tree(0.0), tight(100.0, 50.0));
        t.replace_root(framed(tree(1.0), tight(100.0, 50.0)));
        assert_eq!(
            opacity(&mut t),
            1.0,
            "absent or refused parent clocks must settle the implicit run"
        );
        t.finish();
    }
}

#[derive(Clone, StatefulView)]
struct KeyedOpacity {
    #[view(key)]
    key: flui_view::GlobalKey<KeyedOpacityState>,
    target: f64,
    registry: std::rc::Rc<std::cell::RefCell<Option<Vsync>>>,
    inits: std::rc::Rc<std::cell::Cell<usize>>,
}

struct KeyedOpacityState {
    registry: std::rc::Rc<std::cell::RefCell<Option<Vsync>>>,
    inits: std::rc::Rc<std::cell::Cell<usize>>,
}

impl StatefulView for KeyedOpacity {
    type State = KeyedOpacityState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedOpacityState {
            registry: self.registry.clone(),
            inits: self.inits.clone(),
        }
    }
}

impl ViewState<KeyedOpacity> for KeyedOpacityState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        self.inits.set(self.inits.get() + 1);
        *self.registry.borrow_mut() = VsyncScope::maybe_of(ctx);
    }
    fn did_change_dependencies(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        *self.registry.borrow_mut() = VsyncScope::maybe_of(ctx);
    }
    fn build(&self, view: &KeyedOpacity, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedOpacity::new(view.target)
            .child(SizedBox::new(40.0, 30.0))
            .duration(RUN)
            .curve(Untold(curves::EASE_IN_OUT))
    }
}

#[test]
pub(crate) fn reparenting_across_ticker_mode_moves_the_registration() {
    use flui_view::ViewExt;
    let registry = std::rc::Rc::new(std::cell::RefCell::new(None));
    let inits = std::rc::Rc::new(std::cell::Cell::new(0));
    let key = flui_view::GlobalKey::new();
    let tree = |moved, target, enabled| {
        let child = KeyedOpacity {
            key: key.clone(),
            target,
            registry: registry.clone(),
            inits: inits.clone(),
        };
        let empty = SizedBox::shrink().boxed();
        let (left, right) = if moved {
            (empty, child.boxed())
        } else {
            (child.boxed(), empty)
        };
        flui_widgets::Row::new((
            flui_widgets::TickerMode::new(left),
            flui_widgets::TickerMode::new(right).enabled(enabled),
        ))
    };
    let space = tight(200.0, 60.0);
    let mut t = mount(SizedBox::shrink(), space);
    show(&mut t, space, tree(false, 0.0, false));
    show(&mut t, space, tree(false, 1.0, false));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let shown = opacity(&mut t);
    assert!(shown > 0.0 && shown < 1.0);
    let old = registry.borrow().clone().expect("old scope recorded");

    show(&mut t, space, tree(true, 1.0, false));
    let new = registry.borrow().clone().expect("new scope recorded");
    assert!(!old.is_same(&new));
    assert!(old.is_empty());
    assert_eq!(new.len(), 1);
    assert_eq!(
        inits.get(),
        1,
        "the GlobalKey retains the animation subtree"
    );
    t.pump_for(FRAME);
    assert_eq!(
        opacity(&mut t),
        shown,
        "the new muted scope holds the sample"
    );
    show(&mut t, space, tree(true, 1.0, true));
    t.pump_for(Duration::ZERO);
    assert_eq!(
        opacity(&mut t),
        shown,
        "the first eligible tick anchors the preserved elapsed time"
    );
    t.pump_for(FRAME);
    assert!(
        opacity(&mut t) > shown,
        "the new enabled scope advances the same run"
    );
    show(&mut t, space, SizedBox::shrink());
    assert!(new.is_empty());
    t.finish();
}

// ----------------------------------------------------------------------------
// AnimatedOpacity
// ----------------------------------------------------------------------------

#[test]
pub(crate) fn animated_opacity_retargets_from_the_current_value_midflight() {
    let tree = |target| {
        framed(
            AnimatedOpacity::new(target)
                .child(SizedBox::new(100.0, 50.0))
                .duration(RUN)
                .curve(Untold(curves::EASE_IN_OUT)),
            tight(100.0, 50.0),
        )
    };
    let mut t = Tester::mount(tree(0.0));

    // Start a 0 → 1 run and advance partway.
    t.replace_root(tree(1.0));
    t.pump_for(FRAME); // detection (~0.0)
    t.pump_for(FRAME);
    t.pump_for(FRAME); // ~0.4 along the linear-ish curve
    let midflight = opacity(&mut t);
    assert!(
        midflight > 0.1 && midflight < 0.9,
        "should be partway through the first run, got {midflight}",
    );

    // Retarget back toward 0.0 mid-flight: the new run must begin from the
    // CURRENT displayed value, not snap to 1.0 first.
    t.replace_root(tree(0.0));
    t.pump_for(FRAME); // detection frame of the reverse run holds ~midflight
    let after_retarget = opacity(&mut t);
    assert!(
        (after_retarget - midflight).abs() < 0.2,
        "retarget holds near the current value {midflight}, not a snap to 1.0 \
         or 0.0; got {after_retarget}",
    );

    // Then it descends toward the new target.
    for _ in 0..5 {
        t.pump_for(FRAME);
    }
    let settled = opacity(&mut t);
    assert!(
        settled < 0.1,
        "the reverse run settles near 0.0, got {settled}",
    );
    t.finish();
}

// ----------------------------------------------------------------------------
// AnimatedContainer
// ----------------------------------------------------------------------------

#[test]
pub(crate) fn animated_container_interpolates_size_over_frames() {
    let tree = |side| {
        framed(
            probe(
                VIEW,
                AnimatedContainer::new()
                    .child(SizedBox::new(10.0, 10.0))
                    .width(side)
                    .height(side)
                    .duration(RUN),
            ),
            loose(200.0),
        )
    };
    let mut t = Tester::mount(tree(20.0));
    let width = |t: &mut Tester| -> f64 { size_of(t, VIEW).width };

    let initial = width(&mut t);
    assert!(
        (initial - 20.0).abs() < 1e-3,
        "container starts at the initial 20px width, got {initial}",
    );

    t.replace_root(tree(100.0));
    t.pump_for(FRAME); // detection (~20)

    let mut samples = Vec::new();
    for _ in 0..5 {
        t.pump_for(FRAME);
        samples.push(width(&mut t));
    }
    for pair in samples.windows(2) {
        assert!(
            pair[1] >= pair[0] - 1e-3,
            "the container width must grow monotonically: {samples:?}",
        );
    }
    assert!(
        (samples[4] - 100.0).abs() < 1.0,
        "the run ends at the new 100px width, got {}",
        samples[4],
    );
    assert!(
        samples[1] > 21.0 && samples[1] < 99.0,
        "an intermediate frame shows a partial width, got {}",
        samples[1],
    );
    t.finish();
}

// ----------------------------------------------------------------------------
// Curve-only retarget — a rebuild that changes ONLY `curve` (not the target)
// must re-ease the run already in flight, not keep coasting on the curve
// captured at construction.
//
// A curve change swaps in a fresh curved animation over the SAME controller,
// without restarting it (a restart is strictly gated on a genuine target
// change). Both probes below
// start a genuine 0->target run under `curves::LINEAR`, advance it to raw
// progress `0.4`, then swap ONLY the curve to a step at `0.5` (target held
// fixed) — a run-restart would also produce a value change, so the "target
// unchanged" half of each probe's second `pump()` is what isolates a curve
// swap from a retarget. Under Linear at `0.4` the eased value tracks the raw
// progress; the instant a step at `0.5` applies at that SAME raw progress
// (still `< 0.5`), the value must snap back to the run's `begin`.
// ----------------------------------------------------------------------------

// ----------------------------------------------------------------------------
// Non-cubic curve — compile-and-run gate
// ----------------------------------------------------------------------------

// ----------------------------------------------------------------------------
// Overshoot stays inside the property's domain
// ----------------------------------------------------------------------------

/// Animate the property `configure` sets on a container from `from` to `0` along
/// `curves::EASE_OUT_BACK`, which overshoots past the target, checking `check` on every 10 ms
/// frame of the run.
fn overshoot_to_zero(
    configure: fn(AnimatedContainer, f64) -> AnimatedContainer,
    from: f64,
    check: fn(&mut Tester),
) {
    let tree = |value| {
        let container = AnimatedContainer::new()
            .child(probe(CHILD, SizedBox::new(10.0, 10.0)))
            .duration(RUN)
            .curve(curves::EASE_OUT_BACK);
        framed(configure(container, value), loose(200.0))
    };
    let mut t = Tester::mount(tree(from));
    t.replace_root(tree(0.0));
    for _ in 0..12 {
        t.pump_for(Duration::from_millis(10));
        check(&mut t);
    }
    t.finish();
}

/// The one container's committed size and the size of its decorated area inside the margin.
fn container_sizes(t: &mut Tester) -> (Size, Size) {
    let [(geometry, margin)] = <[_; 1]>::try_from(
        t.frame()
            .read_all::<Mounted<RenderContainer>, EdgeInsets>(|node| node.configuration().margin()),
    )
    .expect("one container");
    let size = geometry.size.expect("the container is laid out");
    let decorated = Size::new(
        size.width - margin.horizontal_total(),
        size.height - margin.vertical_total(),
    );
    (size, decorated)
}

/// An overshooting padding (16 → 0 along a back-out curve) never pushes the
/// child outside the container.
#[test]
pub(crate) fn overshooting_padding_stays_non_negative() {
    overshoot_to_zero(
        |container, value| container.padding(EdgeInsets::all(value)),
        16.0,
        |t| {
            let offset = origin_of(t, CHILD);
            assert!(
                offset.dx >= 0.0 && offset.dy >= 0.0,
                "padding pushed the child to {offset:?}"
            );
        },
    );
}

/// An overshooting margin never makes the box smaller than its decorated area.
#[test]
pub(crate) fn overshooting_margin_stays_non_negative() {
    overshoot_to_zero(
        |container, value| container.margin(EdgeInsets::all(value)),
        16.0,
        |t| {
            let (outer, inner) = container_sizes(t);
            assert!(
                outer.width >= inner.width && outer.height >= inner.height,
                "margin shrank the box: outer {outer:?}, inner {inner:?}"
            );
        },
    );
}

/// An overshooting width and height never go negative.
#[test]
pub(crate) fn overshooting_size_stays_non_negative() {
    overshoot_to_zero(
        |container, value| container.width(value).height(value),
        10.0,
        |t| {
            let (size, _) = container_sizes(t);
            assert!(
                size.width >= 0.0 && size.height >= 0.0,
                "negative size {size:?}"
            );
        },
    );
}

/// Owning motion refuses non-finite components before changing live goals.
#[test]
pub(crate) fn non_finite_container_targets_preserve_the_last_admitted_layout() {
    let mut t = mount(
        probe(
            VIEW,
            AnimatedContainer::new()
                .child(SizedBox::new(10.0, 10.0))
                .width(f64::NAN)
                .height(f64::NAN),
        ),
        loose(200.0),
    );
    assert_eq!(size_of(&mut t, VIEW).width, 10.0);
    let tree = |width, height| {
        framed(
            probe(
                VIEW,
                AnimatedContainer::new()
                    .child(SizedBox::square(10.0))
                    .width(width)
                    .height(height)
                    .duration(RUN)
                    .curve(curves::LINEAR),
            ),
            loose(200.0),
        )
    };
    t.replace_root(tree(20.0, 30.0));
    t.replace_root(tree(100.0, 90.0));
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(40));
    let seam = size_of(&mut t, VIEW);
    assert!(seam.width > 20.0 && seam.width < 100.0);
    t.replace_root(tree(40.0, f64::INFINITY));
    assert_eq!(size_of(&mut t, VIEW), seam);
    t.pump_for(Duration::from_millis(60));
    let settled = size_of(&mut t, VIEW);
    assert_eq!((settled.width, settled.height), (100.0, 90.0));
    t.finish();
}

// ----------------------------------------------------------------------------
// AnimatedContainer transform
// ----------------------------------------------------------------------------

/// A linear container of `transform` and `color`, laid out under `loose(200)`.
fn transformed(transform: Matrix4, color: Color) -> Constrain {
    framed(
        AnimatedContainer::new()
            .child(SizedBox::new(10.0, 10.0))
            .transform(transform)
            .color(color)
            .duration(RUN)
            .curve(curves::LINEAR),
        loose(200.0),
    )
}

/// A scale-in from a collapsed transform: every intermediate layer matrix is the
/// finite uniform scale `scaling(s, s, 1)`, with `s` growing strictly between the
/// ends.
#[test]
pub(crate) fn animated_container_animates_its_transform() {
    let mut t = Tester::mount(transformed(Matrix4::scaling(0.0, 0.0, 1.0), Color::BLACK));
    t.replace_root(transformed(Matrix4::IDENTITY, Color::BLACK));
    t.pump_for(FRAME); // detection
    let mut scales = Vec::new();
    for _ in 0..3 {
        t.pump_for(FRAME);
        let matrix = transform(&mut t);
        let s = matrix.m[0];
        assert!(s > 0.0 && s < 1.0, "intermediate scale {s} in {matrix:?}");
        let expected = Matrix4::scaling(s, s, 1.0);
        for (index, (got, want)) in matrix.m.iter().zip(expected.m.iter()).enumerate() {
            assert!(
                (got - want).abs() < 1e-12,
                "element {index}: {got} vs {want} in {matrix:?}"
            );
        }
        scales.push(s);
    }
    assert!(
        scales.windows(2).all(|pair| pair[1] > pair[0]),
        "the scale grows: {scales:?}"
    );
    t.finish();
}

/// The layer's uniform scale, from the one transform layer.
#[track_caller]
fn layer_scale(t: &mut Tester) -> f64 {
    let matrices = t.frame().transforms();
    let [matrix] = matrices.as_slice() else {
        panic!("one transform layer expected, got {matrices:?}");
    };
    matrix.m[0]
}

/// A change to another property restarts the shared controller; the running
/// transform re-anchors at the scale shown now instead of snapping back to its start.
#[test]
pub(crate) fn animated_container_reanchors_unchanged_properties_on_restart() {
    let mut t = Tester::mount(transformed(Matrix4::scaling(0.0, 0.0, 1.0), Color::BLACK));
    t.replace_root(transformed(Matrix4::IDENTITY, Color::BLACK));
    t.pump_for(FRAME); // detection
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let before = scale(&mut t);
    assert!(before > 0.3 && before < 1.0, "half way: scale {before}");
    t.replace_root(transformed(Matrix4::IDENTITY, Color::WHITE));
    t.pump_for(FRAME); // detection
    t.pump_for(FRAME);
    let after = scale(&mut t);
    assert!(
        after >= before && after < 1.0,
        "the transform continues from {before}: now {after}"
    );
    t.finish();
}

/// A colour change restarts the shared controller; an unchanged collapsed, rotated
/// transform keeps its exact matrix on every frame instead of dropping its rotation.
#[test]
pub(crate) fn animated_container_keeps_an_unchanged_collapsed_transform_on_restart() {
    let collapsed = Matrix4::rotation_z(1.0) * Matrix4::scaling(0.0, 1.0, 1.0);
    let mut t = Tester::mount(transformed(collapsed, Color::BLACK));
    t.replace_root(transformed(collapsed, Color::WHITE));
    t.pump_for(FRAME); // detection
    for frame in 0..3 {
        t.pump_for(FRAME);
        // A collapsed matrix paints no layer, so read the render object.
        let [(_, shown)] = <[_; 1]>::try_from(
            t.frame()
                .read_all::<Mounted<RenderContainer>, Option<Matrix4>>(|node| {
                    node.configuration().transform()
                }),
        )
        .expect("one container");
        assert_eq!(shown.map(|m| m.m), Some(collapsed.m), "frame {frame}");
    }
    t.finish();
}

// ----------------------------------------------------------------------------
// AnimatedRotation
// ----------------------------------------------------------------------------

/// Linear progress, as the cubic it is.
const STRAIGHT: Cubic = Cubic::new(0.0, 0.0, 1.0, 1.0);

/// A linear rotation to `angle` along `path`, laid out under `loose(200)`; along a curve the
/// raster side cannot evaluate, so that each frame shows the value of its own time.
fn rotated(angle: Angle, path: RotationPath) -> Constrain {
    framed(
        AnimatedRotation::new(angle)
            .child(SizedBox::new(10.0, 10.0))
            .path(path)
            .duration(RUN)
            .curve(Untold(STRAIGHT)),
        loose(200.0),
    )
}

/// Rotate 0 → ¾ turn and read the child's rotation, in turns, half way through
/// the run.
fn rotation_at_half_way(path: RotationPath) -> f64 {
    let mut t = Tester::mount(rotated(Angle::ZERO, path));
    t.replace_root(rotated(Angle::from_turns(0.75), path));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let turned = turns(&mut t);
    t.finish();
    turned
}

/// `Shorter` reaches ¾ turn by turning back: half way it shows −⅛ turn.
#[test]
pub(crate) fn animated_rotation_takes_the_shorter_arc() {
    let turns = rotation_at_half_way(RotationPath::Shorter);
    assert!(
        (turns - -0.125).abs() < 1e-9,
        "shorter arc half way: {turns} turns"
    );
}

/// `Numeric` turns forward through the whole ¾: half way it shows ⅜ turn.
#[test]
pub(crate) fn animated_rotation_takes_the_numeric_arc() {
    let turns = rotation_at_half_way(RotationPath::Numeric);
    assert!(
        (turns - 0.375).abs() < 1e-9,
        "numeric half way: {turns} turns"
    );
}

/// Changing only the path mid-run re-anchors from the angle shown now: a
/// `Numeric` 0 → ¾ turn switched to `Shorter` a quarter of the way brakes its
/// incoming velocity before turning back to the nearest equivalent.
#[test]
pub(crate) fn animated_rotation_retargets_on_a_path_change() {
    let three_quarters = Angle::from_turns(0.75);
    let mut t = Tester::mount(rotated(Angle::ZERO, RotationPath::Numeric));
    t.replace_root(rotated(three_quarters, RotationPath::Numeric));
    t.pump_for(FRAME); // detection
    t.pump_for(RUN / 4);
    let before = turns(&mut t);
    assert!(
        before > 0.1 && before < 0.3,
        "a quarter of the way: {before} turns"
    );
    t.replace_root(rotated(three_quarters, RotationPath::Shorter));
    assert!((turns(&mut t) - before).abs() < 1e-12);
    t.pump_for(Duration::from_micros(100));
    assert!(
        turns(&mut t) > before,
        "changing the path preserves the incoming direction at the seam"
    );
    // Kept short so both candidate angles stay inside (-½, ½] turn, where the
    // read-back rotation is unambiguous.
    t.pump_for(RUN / 2);
    let after = turns(&mut t);
    assert!(
        after < before,
        "the shorter arc turns back from {before}: now {after} turns"
    );
    assert!(after > 0.0, "still short of the target: {after} turns");
    t.pump_for(RUN);
    assert!(
        (turns(&mut t) + 0.25).abs() < 1e-12,
        "the shorter path settles at the nearest equivalent"
    );
    t.finish();
}

/// `motion` replaces whatever `duration`, `curve` or `spring` configured
/// before it: a 10 s fade replaced by a 100 ms linear one is half way after
/// 50 ms.
#[test]
pub(crate) fn motion_replaces_the_configured_motion() {
    let tree = |target| {
        framed(
            AnimatedOpacity::new(target)
                .child(SizedBox::new(100.0, 50.0))
                .duration(Duration::from_secs(10))
                .motion(MotionSpec::Curve {
                    duration: RUN,
                    curve: SharedCurve::new(Untold(curves::LINEAR)),
                }),
            tight(100.0, 50.0),
        )
    };
    let mut t = Tester::mount(tree(0.0));
    t.replace_root(tree(1.0));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let opacity = opacity(&mut t);
    assert!(
        (0.4..=0.6).contains(&opacity),
        "half way through the replacing 100 ms run, got {opacity}"
    );
    t.finish();
}

/// Under reduced motion every implicit widget shows its new target on the
/// first frame after the change.
#[test]
pub(crate) fn implicit_widgets_land_on_their_target_under_reduced_motion() {
    fn land<V: flui_view::View>(
        tree: impl Fn(bool) -> V,
        sample: impl Fn(&mut Tester) -> f64,
        expected: f64,
        name: &str,
    ) {
        let mut t = mount(tree(false), tight(100.0, 100.0));
        t.platform().set_motion(MotionOverride::Reduce);
        t.replace_root(framed(tree(true), tight(100.0, 100.0)));
        t.pump();
        let landed = sample(&mut t);
        assert!(
            (landed - expected).abs() < 1e-6,
            "{name} lands on {expected} in the first frame, got {landed}"
        );
        t.finish();
    }
    let slow = Duration::from_secs(10);
    land(
        |on| {
            AnimatedOpacity::new(if on { 1.0 } else { 0.0 })
                .child(SizedBox::new(20.0, 20.0))
                .duration(slow)
        },
        opacity,
        1.0,
        "opacity",
    );
    land(
        |on| {
            AnimatedPadding::new(EdgeInsets::all(if on { 30.0 } else { 0.0 }))
                .child(probe(CHILD, SizedBox::new(20.0, 20.0)))
                .duration(slow)
        },
        |t| origin_of(t, CHILD).dx,
        30.0,
        "padding",
    );
    land(
        |on| {
            AnimatedRotation::new(Angle::from_turns(if on { 0.25 } else { 0.0 }))
                .child(SizedBox::new(20.0, 20.0))
                .duration(slow)
        },
        turns,
        0.25,
        "rotation",
    );
    land(
        |on| {
            AnimatedAlign::new(if on {
                Alignment::BOTTOM_RIGHT
            } else {
                Alignment::TOP_LEFT
            })
            .child(probe(CHILD, SizedBox::new(20.0, 20.0)))
            .duration(slow)
        },
        |t| origin_of(t, CHILD).dx,
        80.0,
        "align",
    );
    land(
        |on| {
            Center::new().child(probe(
                VIEW,
                AnimatedContainer::new()
                    .child(SizedBox::shrink())
                    .width(if on { 80.0 } else { 20.0 })
                    .height(20.0)
                    .duration(slow),
            ))
        },
        |t| size_of(t, VIEW).width,
        80.0,
        "container",
    );
    land(
        |on| {
            AnimatedScale::new(if on { 2.0 } else { 1.0 })
                .child(SizedBox::new(20.0, 20.0))
                .duration(slow)
        },
        scale,
        2.0,
        "scale",
    );
    land(
        |on| {
            AnimatedSlide::new(TranslationFraction::new(if on { 1.0 } else { 0.0 }, 0.0))
                .child(SizedBox::new(20.0, 20.0))
                .duration(slow)
        },
        |t| {
            t.frame()
                .transforms()
                .first()
                .map_or(0.0, |matrix| matrix[(0, 3)])
        },
        100.0,
        "slide",
    );
    land(
        |on| {
            Stack::new(vec![
                AnimatedPositioned::new(probe(CHILD, SizedBox::shrink()))
                    .left(if on { 60.0 } else { 0.0 })
                    .top(0.0)
                    .width(20.0)
                    .height(20.0)
                    .duration(slow)
                    .into_view()
                    .boxed(),
            ])
        },
        |t| origin_of(t, CHILD).dx,
        60.0,
        "positioned",
    );
    land(
        |on| {
            Center::new().child(probe(
                VIEW,
                Animated::new(if on { 80.0 } else { 20.0 }, |width: &f64| {
                    SizedBox::new(*width, 10.0)
                })
                .duration(slow),
            ))
        },
        |t| size_of(t, VIEW).width,
        80.0,
        "Animated",
    );
    land(
        |on| {
            Center::new().child(probe(
                VIEW,
                AnimatedLerp::new(if on { 80.0 } else { 20.0 }, |width: &f64| {
                    SizedBox::new(*width, 10.0)
                })
                .duration(slow),
            ))
        },
        |t| size_of(t, VIEW).width,
        80.0,
        "AnimatedLerp",
    );
    land(
        |on| {
            Center::new().child(probe(
                VIEW,
                AnimatedCrossFade::new(
                    SizedBox::new(100.0, 20.0),
                    SizedBox::new(100.0, 80.0),
                    if on {
                        CrossFadeState::ShowSecond
                    } else {
                        CrossFadeState::ShowFirst
                    },
                )
                .duration(slow),
            ))
        },
        // The second layer is fully shown and the box has its height: the
        // product is 80 only when both the fade and the resize have landed.
        |t| {
            let second = t
                .frame()
                .read_all::<Mounted<RenderOpacity>, f64>(|node| node.configuration().opacity())
                .last()
                .map(|(_, opacity)| *opacity)
                .expect("the second child's layer");
            second * size_of(t, VIEW).height
        },
        80.0,
        "cross-fade",
    );
}

/// Interpolation of finite values stays finite where the naive difference
/// would overflow.
#[test]
pub(crate) fn translation_fractions_interpolate_finitely() {
    use flui_foundation::geometry::Lerp;
    let half = TranslationFraction::new(f64::MAX, -f64::MAX)
        .lerp_to(&TranslationFraction::new(-f64::MAX, f64::MAX), 0.5);
    assert_eq!(half, TranslationFraction::new(0.0, 0.0));
}

/// `AnimatedLerp` passes overshoot through to the interpolation, and a
/// motion change alone applies to the run in progress.
#[test]
pub(crate) fn animated_lerp_keeps_overshoot_and_applies_motion_changes() {
    let width = |t: &mut Tester| size_of(t, VIEW).width;
    let tree = |target: f64, motion: MotionSpec| {
        framed(
            Center::new().child(probe(
                VIEW,
                AnimatedLerp::new(target, |width: &f64| SizedBox::new(width.max(0.0), 10.0))
                    .motion(motion),
            )),
            loose(400.0),
        )
    };
    // An underdamped spring carries the progress past 1.
    let back = MotionSpec::Spring(
        flui_animation::SpringDescription::with_damping_ratio(1.0, 400.0, 0.3)
            .expect("an underdamped spring"),
    );
    let mut t = Tester::mount(tree(0.0, back.clone()));
    t.replace_root(tree(100.0, back));
    let mut widest = 0.0_f64;
    for _ in 0..20 {
        t.pump_for(RUN / 5);
        widest = widest.max(width(&mut t));
    }
    assert!(
        widest > 100.0,
        "an underdamped spring overshoots, got {widest}"
    );
    t.pump_for(RUN * 40);
    let settled = width(&mut t);
    assert!(
        (settled - 100.0).abs() < 1e-6,
        "and settles on the target, got {settled}"
    );

    let slow = MotionSpec::Curve {
        duration: Duration::from_secs(10),
        curve: SharedCurve::new(curves::LINEAR),
    };
    let fast = MotionSpec::Curve {
        duration: RUN,
        curve: SharedCurve::new(curves::LINEAR),
    };
    t.replace_root(tree(0.0, slow));
    t.pump_for(Duration::from_secs(1));
    assert!(width(&mut t) > 80.0, "a 10 s run is barely under way");
    t.replace_root(tree(0.0, fast));
    t.pump_for(RUN * 2);
    let finished = width(&mut t);
    assert!(
        finished.abs() < 1e-6,
        "the shorter motion finishes the same run, got {finished}"
    );
    t.finish();
}

/// A linear cross-fade between `first` and `second`, centred in a 200 square.
fn cross_fade(
    first: impl IntoView,
    second: impl IntoView,
    shown: CrossFadeState,
    motion: MotionSpec,
) -> Constrain {
    framed(
        Center::new().child(probe(
            VIEW,
            AnimatedCrossFade::new(first, second, shown).motion(motion),
        )),
        tight(200.0, 200.0),
    )
}

fn linear_run() -> MotionSpec {
    MotionSpec::Curve {
        duration: RUN,
        curve: SharedCurve::new(curves::LINEAR),
    }
}

/// Only the shown child is in the semantics tree, before, during and after a
/// cross-fade.
#[test]
pub(crate) fn cross_fade_announces_only_the_shown_child() {
    let tree = |shown| {
        cross_fade(
            Semantics::new()
                .label("first")
                .child(SizedBox::new(100.0, 20.0)),
            Semantics::new()
                .label("second")
                .child(SizedBox::new(100.0, 80.0)),
            shown,
            linear_run(),
        )
    };
    let announced = |t: &mut Tester, label: &str| !t.find_all(&find::text(label).all()).is_empty();
    let mut t = Tester::mount(tree(CrossFadeState::ShowFirst));
    assert!(
        announced(&mut t, "first") && !announced(&mut t, "second"),
        "at rest"
    );
    t.replace_root(tree(CrossFadeState::ShowSecond));
    t.pump_for(RUN / 2);
    assert!(
        announced(&mut t, "second") && !announced(&mut t, "first"),
        "mid-fade"
    );
    t.pump_for(RUN * 2);
    assert!(
        announced(&mut t, "second") && !announced(&mut t, "first"),
        "settled"
    );
    t.finish();
}

/// Only the shown cross-fade child can take focus: the one fading out or
/// waiting is excluded, so keys and text cannot reach an invisible child.
#[test]
pub(crate) fn cross_fade_focuses_only_the_shown_child() {
    use flui_interaction::focus::FocusNode;
    use flui_widgets::Focus;

    let (first, second) = (FocusNode::new(), FocusNode::new());
    let tree = |shown| {
        cross_fade(
            Focus::new(SizedBox::new(100.0, 20.0)).focus_node(std::rc::Rc::clone(&first)),
            Focus::new(SizedBox::new(100.0, 80.0)).focus_node(std::rc::Rc::clone(&second)),
            shown,
            linear_run(),
        )
    };
    let mut t = Tester::mount(tree(CrossFadeState::ShowFirst));
    let _ = second.request_focus();
    assert!(
        !second.has_primary_focus(),
        "the hidden second child takes no focus"
    );
    let _ = first.request_focus();
    assert!(first.has_primary_focus(), "the shown first child does");

    t.replace_root(tree(CrossFadeState::ShowSecond));
    t.pump();
    assert!(
        !first.has_primary_focus(),
        "a child that stops being shown gives up focus"
    );
    let _ = first.request_focus();
    assert!(!first.has_primary_focus(), "and cannot take it back");
    let _ = second.request_focus();
    assert!(second.has_primary_focus(), "the newly shown child can");
    t.finish();
}

/// A retarget the motion refuses leaves the fade where it is, so layout and
/// pointer routing stay with the child actually shown.
#[test]
pub(crate) fn cross_fade_keeps_its_selection_when_a_retarget_is_refused() {
    #[derive(Debug)]
    struct NonFiniteSlope;
    impl flui_animation::Curve for NonFiniteSlope {
        fn transform(&self, t: f64) -> f64 {
            t
        }
        fn slope(&self, _: f64) -> f64 {
            f64::NAN
        }
    }
    let taps = [Rc::new(Cell::new(0_u32)), Rc::new(Cell::new(0_u32))];
    let tree = |shown, motion: MotionSpec| {
        cross_fade(
            tappable(&taps[0], Color::rgb(255, 0, 0), 20.0),
            tappable(&taps[1], Color::rgb(0, 0, 255), 80.0),
            shown,
            motion,
        )
    };
    let refused = MotionSpec::Curve {
        duration: RUN,
        curve: SharedCurve::new(NonFiniteSlope),
    };
    let mut t = Tester::mount(tree(CrossFadeState::ShowFirst, linear_run()));
    t.replace_root(tree(CrossFadeState::ShowSecond, refused));
    t.pump_for(RUN * 2);
    assert_eq!(
        faded(&mut t),
        [1.0, 0.0],
        "the first child is still fully shown"
    );
    let height = size_of(&mut t, VIEW).height;
    assert!(
        (height - 20.0).abs() < 1e-6,
        "the box keeps the first child's size, got {height}"
    );
    t.perform(&tap_at(LogicalPoint::new(100.0, 100.0)));
    assert_eq!(
        [taps[0].get(), taps[1].get()],
        [1, 0],
        "pointers still reach the child shown"
    );
    t.finish();
}

/// Half way through a 100 ms linear run, each new single-value implicit
/// widget shows the half-way value: scale and slide paint it, `Animated`
/// builds its subtree from it.
#[test]
pub(crate) fn single_value_implicit_widgets_show_the_half_way_value() {
    fn half_way<V: flui_view::View>(
        tree: impl Fn(bool) -> V,
        sample: impl Fn(&mut Tester) -> f64,
        expected: f64,
        name: &str,
    ) {
        let mut t = mount(tree(false), tight(100.0, 100.0));
        t.replace_root(framed(tree(true), tight(100.0, 100.0)));
        t.pump(); // the first tick anchors the run
        t.pump_for(RUN / 2);
        let shown = sample(&mut t);
        assert!(
            // A track starts with the build, a microsecond before the tick above.
            (shown - expected).abs() < 1e-4 * expected,
            "{name} is half way at {expected}, got {shown}"
        );
        t.finish();
    }
    half_way(
        |on| {
            AnimatedScale::new(if on { 2.0 } else { 1.0 })
                .child(SizedBox::new(20.0, 20.0))
                .motion(linear_run())
        },
        scale,
        1.5,
        "scale",
    );
    half_way(
        |on| {
            AnimatedSlide::new(TranslationFraction::new(if on { 1.0 } else { 0.0 }, 0.0))
                .child(SizedBox::new(20.0, 20.0))
                .motion(linear_run())
        },
        |t| transform(t)[(0, 3)],
        50.0,
        "slide",
    );
    half_way(
        |on| {
            Center::new().child(probe(
                VIEW,
                Animated::new(if on { 80.0 } else { 20.0 }, |width: &f64| {
                    SizedBox::new(*width, 10.0)
                })
                .motion(linear_run()),
            ))
        },
        |t| size_of(t, VIEW).width,
        50.0,
        "Animated",
    );
}

/// Inside a `Stack`, a changed edge moves from the value shown and a changed
/// size grows with it: half way through a 100 ms linear run the child sits
/// half way and is half grown.
#[test]
pub(crate) fn positioned_edges_and_size_move_half_way() {
    let tree = |on: bool| {
        framed(
            Stack::new(vec![
                AnimatedPositioned::new(probe(CHILD, SizedBox::shrink()))
                    .left(if on { 80.0 } else { 0.0 })
                    .top(10.0)
                    .width(if on { 40.0 } else { 20.0 })
                    .height(20.0)
                    .motion(linear_run())
                    .into_view()
                    .boxed(),
            ]),
            tight(200.0, 200.0),
        )
    };
    let mut t = Tester::mount(tree(false));
    t.replace_root(tree(true));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let bounds = bounds(&mut t, CHILD);
    let (offset, size) = (Offset::new(bounds.left(), bounds.top()), bounds.size());
    assert!(
        (offset.dx - 40.0).abs() < 1e-6 && (offset.dy - 10.0).abs() < 1e-6,
        "half way to left 80 at top 10, got {offset:?}"
    );
    assert!(
        (size.width - 30.0).abs() < 1e-6 && (size.height - 20.0).abs() < 1e-6,
        "half way to width 40, got {size:?}"
    );
    t.finish();
}

/// A cross-fade child of `color` and `height` that counts the taps it takes in `taps`.
fn tappable(taps: &Rc<Cell<u32>>, color: Color, height: f64) -> GestureDetector {
    let taps = Rc::clone(taps);
    GestureDetector::new()
        .on_tap(move |_| taps.set(taps.get() + 1))
        .child(ColoredBox::new(color).child(SizedBox::new(100.0, height)))
}

/// The opacity of each child of the one cross-fade, first then second.
fn faded(t: &mut Tester) -> Vec<f64> {
    t.frame()
        .read_all::<Mounted<RenderAnimatedOpacity>, f64>(|node| node.configuration().opacity())
        .into_iter()
        .map(|(_, opacity)| opacity)
        .collect()
}

/// A cross-fade moves both opacities and its size half way at half time,
/// lands on the shown child's size, and routes pointers to the shown child
/// even when the faded-out one lies over it.
#[test]
pub(crate) fn cross_fade_fades_resizes_and_routes_pointers_to_the_shown_child() {
    let taps = [Rc::new(Cell::new(0_u32)), Rc::new(Cell::new(0_u32))];
    let tree = |shown| {
        cross_fade(
            tappable(&taps[0], Color::rgb(255, 0, 0), 20.0),
            tappable(&taps[1], Color::rgb(0, 0, 255), 80.0),
            shown,
            linear_run(),
        )
    };
    let height = |t: &mut Tester| size_of(t, VIEW).height;
    let mut t = Tester::mount(tree(CrossFadeState::ShowFirst));
    assert!((height(&mut t) - 20.0).abs() < 1e-6);

    t.replace_root(tree(CrossFadeState::ShowSecond));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let half = faded(&mut t);
    assert_eq!(half.len(), 2, "both children are painted mid-fade");
    assert!(
        half.iter().all(|opacity| (opacity - 0.5).abs() < 1e-6),
        "both children are half faded, got {half:?}"
    );
    let resizing = height(&mut t);
    assert!(
        resizing > 20.0 && resizing < 80.0,
        "the size is between the children's, got {resizing}"
    );
    t.pump_for(RUN * 2);
    assert!(
        (height(&mut t) - 80.0).abs() < 1e-6,
        "lands on the second child's size"
    );

    // Back to the first: the faded-out second child now lies over it.
    t.replace_root(tree(CrossFadeState::ShowFirst));
    t.pump_for(RUN * 2);
    assert_eq!(faded(&mut t), [1.0, 0.0], "the first child is shown again");
    t.perform(&tap_at(LogicalPoint::new(100.0, 100.0)));
    assert_eq!(
        [taps[0].get(), taps[1].get()],
        [1, 0],
        "only the shown child is hit"
    );
    t.finish();
}

#[test]
pub(crate) fn cross_fade_does_not_rebuild_children_during_fade_ticks() {
    #[derive(Clone, flui_view::StatelessView)]
    struct CountingChild {
        builds: Rc<Cell<usize>>,
        color: Color,
    }
    impl flui_view::StatelessView for CountingChild {
        fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
            self.builds.set(self.builds.get() + 1);
            flui_widgets::ColoredBox::new(self.color).child(flui_widgets::SizedBox::new(40.0, 40.0))
        }
    }

    let first_builds = Rc::new(Cell::new(0usize));
    let second_builds = Rc::new(Cell::new(0usize));
    let tree = |shown| {
        cross_fade(
            CountingChild {
                builds: Rc::clone(&first_builds),
                color: Color::rgb(255, 0, 0),
            },
            CountingChild {
                builds: Rc::clone(&second_builds),
                color: Color::rgb(0, 0, 255),
            },
            shown,
            linear_run(),
        )
    };

    let mut t = Tester::mount(tree(CrossFadeState::ShowFirst));
    t.replace_root(tree(CrossFadeState::ShowSecond));
    t.pump(); // anchor frame

    let builds_before = (first_builds.get(), second_builds.get());
    for _ in 0..8 {
        t.pump_for(RUN / 10);
    }
    assert_eq!(
        (first_builds.get(), second_builds.get()),
        builds_before,
        "AnimatedCrossFade must drive opacity through FadeTransition without rebuilding children per tick"
    );
    t.pump_for(RUN);
    t.finish();
}

/// Text under an animated default style of `style`, centred under `loose(400)` and named
/// [`VIEW`].
fn styled_text(style: flui_painting::typography::TextStyle) -> Constrain {
    framed(
        Center::new().child(probe(
            VIEW,
            AnimatedDefaultTextStyle::new(style, Text::new("Inbox")).motion(linear_run()),
        )),
        loose(400.0),
    )
}

/// Text under an animated default style grows between the two font sizes,
/// and a change mid-flight starts from the size shown instead of jumping.
#[test]
pub(crate) fn default_text_style_grows_between_sizes_and_restarts_from_the_shown_one() {
    use flui_painting::typography::TextStyle;
    let tree = |size: f64| styled_text(TextStyle::new().with_font_size(size));
    let height = |t: &mut Tester| size_of(t, VIEW).height;
    let mut t = Tester::mount(tree(10.0));
    let small = height(&mut t);
    t.replace_root(tree(40.0));
    t.pump_for(RUN * 2);
    let large = height(&mut t);
    assert!(
        large > small,
        "the larger size lays out taller: {small} to {large}"
    );

    t.replace_root(tree(10.0));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let shrinking = height(&mut t);
    assert!(
        shrinking > small && shrinking < large,
        "half way the text is between the sizes: {small} < {shrinking} < {large}"
    );
    t.replace_root(tree(40.0));
    let restarted = height(&mut t);
    assert!(
        (restarted - shrinking).abs() < 1e-6,
        "a change mid-flight starts from the size shown: {shrinking} then {restarted}"
    );
    t.finish();
}

/// Interrupting a spring mid-flight keeps the velocity shown: the value's
/// rate of change just after the retarget matches the rate just before.
fn assert_spring_retarget_keeps_velocity<V: flui_view::View>(
    tree: impl Fn(f64) -> V,
    sample: impl Fn(&mut Tester) -> f64,
    [initial, target, replacement]: [f64; 3],
    name: &str,
) {
    let mut t = mount(tree(initial), tight(200.0, 200.0));
    t.replace_root(framed(tree(target), tight(200.0, 200.0)));
    t.pump(); // the first tick anchors the run
    t.pump_for(Duration::from_millis(60));
    let h = Duration::from_micros(100);
    let previous = sample(&mut t);
    t.pump_for(h);
    let seam = sample(&mut t);
    let arriving = (seam - previous) / h.as_secs_f64();
    assert!(
        arriving.abs() > 1e-3,
        "{name} was moving before the retarget"
    );
    t.replace_root(framed(tree(replacement), tight(200.0, 200.0)));
    assert!(
        (sample(&mut t) - seam).abs() < 1e-9,
        "{name}: a retarget advances no time"
    );
    t.pump_for(h);
    let departing = (sample(&mut t) - seam) / h.as_secs_f64();
    assert!(
        (departing - arriving).abs() <= 0.01 * arriving.abs().max(1.0),
        "{name} keeps its velocity across the retarget: before {arriving}, after {departing}"
    );
    t.finish();
}

/// Each new single-value implicit widget keeps its velocity when a spring
/// is interrupted mid-flight; the springs of a slide, a scale and a rotation are motion tracks
/// of one owner: `motion_tracks::a_retarget_mid_flight_keeps_the_drawn_place_and_velocity`.
#[test]
pub(crate) fn new_implicit_widgets_keep_velocity_across_a_spring_retarget() {
    let spring = || {
        flui_animation::SpringDescription::with_damping_ratio(1.0, 100.0, 1.0)
            .expect("a critically damped spring")
    };
    assert_spring_retarget_keeps_velocity(
        |left| {
            Stack::new(vec![
                AnimatedPositioned::new(probe(CHILD, SizedBox::shrink()))
                    .left(left)
                    .top(0.0)
                    .width(20.0)
                    .height(20.0)
                    .spring(spring())
                    .into_view()
                    .boxed(),
            ])
        },
        |t| origin_of(t, CHILD).dx,
        [0.0, 100.0, 50.0],
        "positioned",
    );
    assert_spring_retarget_keeps_velocity(
        // Read through an opacity, which publishes the value unrounded; a laid
        // out width snaps to the pixel grid and hides a 100 µs step.
        |alpha| {
            Animated::new(alpha, |alpha: &f64| {
                Opacity::new(*alpha).child(SizedBox::new(20.0, 20.0))
            })
            .spring(spring())
        },
        |t| {
            let [(_, opacity)] =
                <[_; 1]>::try_from(t.frame().read_all::<Mounted<RenderOpacity>, f64>(|node| {
                    node.configuration().opacity()
                }))
                .expect("one opacity");
            opacity
        },
        [0.0, 1.0, 0.5],
        "Animated",
    );
    assert_spring_retarget_keeps_velocity(
        |progress| {
            Center::new().child(
                AnimatedCrossFade::new(
                    SizedBox::new(100.0, 20.0),
                    SizedBox::new(100.0, 20.0),
                    if progress > 0.5 {
                        CrossFadeState::ShowSecond
                    } else {
                        CrossFadeState::ShowFirst
                    },
                )
                .spring(spring()),
            )
        },
        |t| *faded(t).last().expect("the second child's layer"),
        [0.0, 1.0, 0.0],
        "cross-fade",
    );
}

/// A first placement with a non-finite value is refused as a whole, like a
/// later one: no valid field from it is applied on its own.
#[test]
pub(crate) fn an_invalid_first_placement_is_refused_as_a_whole() {
    let mut t = mount(
        Stack::new(vec![
            AnimatedPositioned::new(probe(CHILD, SizedBox::new(20.0, 20.0)))
                .left(f64::NAN)
                .top(10.0)
                .into_view()
                .boxed(),
        ]),
        tight(200.0, 200.0),
    );
    t.pump();
    let offset = origin_of(&mut t, CHILD);
    assert!(
        offset.dy.abs() < 1e-9,
        "the valid top is not applied on its own, got {offset:?}"
    );
    t.finish();
}

/// An unmounted `AnimatedLerp` destroys both anchors: the first anchor's
/// destructor failure reaches the caller, and the second anchor is destroyed
/// by that unwind (ADR-0281).
#[test]
pub(crate) fn animated_lerp_retires_each_anchor_on_unmount() {
    child::of_this_test().run(|| {
        use flui_foundation::geometry::Lerp;
        use std::cell::Cell;
        use std::rc::Rc;

        /// Each drop while charges remain panics, unwinding or not.
        #[derive(Clone)]
        struct Anchor {
            width: f64,
            charges: Rc<Cell<u32>>,
            unwinding: Rc<std::cell::RefCell<Vec<f64>>>,
        }
        impl PartialEq for Anchor {
            fn eq(&self, other: &Self) -> bool {
                self.width == other.width
            }
        }
        impl Lerp for Anchor {
            fn lerp_to(&self, other: &Self, t: f64) -> Self {
                Self {
                    width: self.width.lerp_to(&other.width, t),
                    charges: Rc::clone(&self.charges),
                    unwinding: Rc::clone(&self.unwinding),
                }
            }
        }
        impl Drop for Anchor {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.unwinding.borrow_mut().push(self.width);
                    return;
                }
                // Only the run's start anchor is charged: the view never holds
                // it, so only the state and its built subtree retire it.
                let charges = self.charges.get();
                if charges > 0 && self.width == START {
                    self.charges.set(charges - 1);
                    panic!("anchor retirement failed");
                }
            }
        }

        const START: f64 = 20.0;
        let charges = Rc::new(Cell::new(0));
        let unwinding = Rc::new(std::cell::RefCell::new(Vec::new()));
        let tree = |width: f64| {
            framed(
                Center::new().child(
                    AnimatedLerp::new(
                        Anchor {
                            width,
                            charges: Rc::clone(&charges),
                            unwinding: Rc::clone(&unwinding),
                        },
                        |anchor: &Anchor| SizedBox::new(anchor.width, 10.0),
                    )
                    .duration(RUN),
                ),
                loose(400.0),
            )
        };
        let mut t = Tester::mount(tree(START));
        t.replace_root(tree(80.0));
        t.pump_for(RUN / 2);
        charges.set(1);
        let unmounted = flui_foundation::panic::catch(|| {
            t.replace_root(SizedBox::new(10.0, 10.0));
        });
        charges.set(0);
        let failure = unmounted.expect_err("the first anchor's failure reaches the caller");
        assert!(
            failure
                .text()
                .is_some_and(|text| text.ends_with("anchor retirement failed")),
            "the failure reported is the anchor's"
        );
        assert_eq!(
            *unwinding.borrow(),
            vec![80.0],
            "the end anchor is destroyed by the start anchor's unwind"
        );
        t.finish_unchecked("the step that unmounts the anchor panics on purpose");
    });
}

/// Two shapeable styles that trade a huge size against a huge relative line
/// height still lay out half way between them.
#[test]
pub(crate) fn default_text_style_keeps_a_traded_line_height_shapeable() {
    use flui_painting::typography::TextStyle;
    let tree = |font_size: f64, height: f64| {
        styled_text(
            TextStyle::new()
                .with_font_size(font_size)
                .with_height(height),
        )
    };
    // Each end shapes on its own; half way, the size and the relative
    // height are each about 5e29, whose product overflows f32.
    let huge = 1e30;
    let mut t = Tester::mount(tree(huge, 1.0));
    t.replace_root(tree(1.0, huge));
    t.pump(); // the first tick anchors the run
    t.pump_for(RUN / 2);
    let height = size_of(&mut t, VIEW).height;
    assert!(
        height.is_finite() && height > 0.0,
        "half way the text lays out, got a height of {height}"
    );
    t.expect_finding(
        AuditRule::ContentOverflow,
        "a line taller than any window is the premise",
    );
    t.finish();
}

/// An overshooting blend of two shapeable styles stays shapeable: spacing
/// stays finite in `f32`, and a relative line height resolved against an
/// inherited size is no taller than the taller end's.
#[test]
pub(crate) fn text_style_overshoot_stays_shapeable() {
    use flui_foundation::geometry::Lerp;
    use flui_painting::typography::TextStyle;
    let huge = f64::from(f32::MAX);
    let spaced = |spacing: f64| {
        TextStyle::new()
            .with_letter_spacing(spacing)
            .with_word_spacing(spacing)
    };
    let past = spaced(huge / 2.0).lerp_to(&spaced(huge), 1.2);
    for spacing in [past.letter_spacing(), past.word_spacing()] {
        let spacing = spacing.expect("both ends set the spacing");
        #[expect(clippy::cast_possible_truncation, reason = "shaping narrows to f32")]
        let narrowed = spacing as f32;
        assert!(narrowed.is_finite(), "overshot spacing {spacing}");
    }

    // Shaping resolves an unset size from the paragraph, 14 by default.
    let tall = huge / 14.0 * 0.99;
    let lined = |height: f64| TextStyle::new().with_height(height);
    let past = lined(1.0).lerp_to(&lined(tall), 1.2);
    let height = past.height().expect("both ends set the height");
    assert!(height <= tall, "overshot line height {height} past {tall}");
}
