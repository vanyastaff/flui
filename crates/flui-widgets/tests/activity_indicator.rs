//! `ActivityIndicator` and the `RefreshIndicator` spinner, on virtual time:
//! the painted arc against the Material 3 indeterminate-indicator constants
//! (6 s cycle, sweep 0.1 → 0.87 → 0.1 of the circle, a linear 1080° turn plus
//! four 90° steps of 300 ms every 1.5 s), the controller's registration over
//! the indicator's life, and the static frame without ticks.
//!
//! A row mounts the indicator on the scenario tester, whose first frame anchors the repeating
//! run at virtual time zero, and reads the arc from the frame's draw list. A day of clock comes from
//! a registry the test ticks itself, since the tester moves the window's clock in frames.

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_view::LifecycleContext;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

use flui_animation::AnimationRegistry;
use flui_foundation::geometry::Size;
use flui_painting::DrawOp;
use flui_platform::{MotionPreference, SystemPreferences};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role as WireRole;
use flui_rendering::layout::Mounted;
use flui_testing::a11y::Role;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_view::environment::AnimationRegistryScope;
use flui_view::{IntoView, SignalWriteExt, ViewExt};
use flui_widgets::{
    ActivityIndicator, Alternative, Center, ControlSpec, GestureAlternatives, RefreshController,
    RefreshIndicator, RefreshIntent, Row, ScrollController, ScrollView, SingleChildScrollView,
    SizedBox, TickerMode,
};

use crate::common::in_window;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// `view` laid out under loose 200 × 200 constraints at the window's top-left corner.
fn shown(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::loose(Size::new(200.0, 200.0)).child(view))
}

/// Shows `view` in place of what the window shows, as [`shown`] does.
fn show(t: &mut Tester, view: impl IntoView) {
    t.replace_root(Constrain::loose(Size::new(200.0, 200.0)).child(view));
}

/// One indicator, its run anchored by the first frame.
fn spinning() -> Tester {
    shown(Center::new().child(ActivityIndicator::new()))
}

/// Ends a test whose indicator still spins: an endless run never settles, so it goes first.
fn take_away(mut t: Tester) {
    show(&mut t, SizedBox::shrink());
    t.finish();
}

/// Every arc the window presented last, as `(start, sweep)` in radians.
fn drawn_arcs(t: &mut Tester) -> Vec<(f64, f64)> {
    t.frame()
        .shown_commands()
        .iter()
        .filter_map(|shown| match shown.command.op {
            DrawOp::Arc {
                start_angle,
                sweep_angle,
                ..
            } => Some((start_angle, sweep_angle)),
            _ => None,
        })
        .collect()
}

fn the_arc(t: &mut Tester) -> (f64, f64) {
    let arcs = drawn_arcs(t);
    let [arc] = arcs.as_slice() else {
        panic!("one indicator paints one arc: {arcs:?}");
    };
    *arc
}

/// The arc's rotation in degrees at `t` into a cycle, from the published
/// constants: 1080° per 6 s, plus 90° for each step already taken. Only
/// times on a step's plateau or end are used.
fn expected_rotation(t: Duration) -> f64 {
    let millis = t.as_millis() as f64;
    let linear = 1080.0 * millis / 6000.0;
    let steps = match t.as_millis() {
        0 => 0.0,
        300..=1500 => 90.0,
        1800..=3000 => 180.0,
        3300..=4500 => 270.0,
        4800..=6000 => 360.0,
        other => panic!("{other} ms is inside a step"),
    };
    linear + steps
}

/// A window shows the tick of its display last due, one every 16.667 ms: the one for a time that
/// 60 Hz meets comes up to 0.12 ms after it, in radians no more than this. The tick before it
/// is five times as far.
const NEAR: f64 = 0.01;

/// Added to the first time asked of a run that a later frame anchors, so that the tick for it is there.
const TICK_DUE: Duration = Duration::from_micros(200);

fn assert_angle(actual: f64, expected_degrees: f64, what: &str) {
    let expected = expected_degrees.to_radians() - FRAC_PI_2;
    let difference = (actual - expected).rem_euclid(TAU);
    let difference = difference.min(TAU - difference);
    assert!(
        difference < NEAR,
        "{what}: start {actual} rad, expected {expected_degrees}° ({expected} rad)"
    );
}

#[test]
fn arc_at_published_times() {
    let mut t = spinning();
    let mut now = 0;
    for at in [0, 300, 1500, 1800, 3000, 4800, 6000] {
        t.pump_for(ms(at - now));
        if at > 0 {
            let made = t.frame().report().pipeline.frames_produced;
            assert_eq!(made, 0, "at {at} ms the tree made a frame");
        }
        now = at;
        let (start, sweep) = the_arc(&mut t);
        // 6 s is the next cycle's first frame.
        let expected = if at == 6000 {
            0.0
        } else {
            expected_rotation(ms(at))
        };
        assert_angle(start, expected, &format!("{at} ms"));
        // The sweep's keyframes: 10 % of the circle at a cycle's start, 87 %
        // half way.
        match at {
            0 | 6000 => assert!((sweep - 0.1 * TAU).abs() < NEAR, "{at} ms: {sweep}"),
            3000 => assert!((sweep - 0.87 * TAU).abs() < NEAR, "{at} ms: {sweep}"),
            _ => {}
        }
    }
    take_away(t);
}

#[test]
fn sweep_grows_then_shrinks() {
    let mut t = spinning();
    let mut sweeps = vec![the_arc(&mut t).1];
    for _ in 0..12 {
        t.pump_for(ms(500));
        sweeps.push(the_arc(&mut t).1);
    }
    assert!((sweeps[0] - 0.1 * TAU).abs() < 1e-9, "starts at 10 %");
    assert!(sweeps[..=6].windows(2).all(|w| w[0] < w[1]), "{sweeps:?}");
    assert!(sweeps[6..].windows(2).all(|w| w[0] > w[1]), "{sweeps:?}");
    take_away(t);
}

#[test]
fn registry_migration_preserves_the_painted_phase() {
    let mut t = shown(SizedBox::shrink());
    let animation_registry = t.platform().animation_registry();
    let under = |animation_registry: &AnimationRegistry| {
        AnimationRegistryScope::new(
            animation_registry.clone(),
            Center::new().child(ActivityIndicator::new()),
        )
    };
    show(&mut t, under(&animation_registry));
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(1200) + TICK_DUE);
    let before = the_arc(&mut t);
    let kept = |t: &mut Tester, what| {
        let arc = the_arc(t);
        assert_angle(arc.0, expected_rotation(ms(1200)), what);
        assert!((arc.1 - before.1).abs() < NEAR, "{what}: {arc:?}");
    };
    let driver = AnimationRegistryDriver::new();
    show(&mut t, under(driver.animation_registry()));
    assert!(animation_registry.is_empty());
    kept(&mut t, "under the new registry");
    driver.tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(50.0)),
    );
    t.pump_for(Duration::ZERO);
    kept(&mut t, "after its first tick");
    driver.tick_all(
        &flui_animation::MotionClock::new().frame(std::time::Duration::from_secs_f64(50.6)),
    );
    t.pump_for(Duration::ZERO);
    assert_angle(
        the_arc(&mut t).0,
        expected_rotation(ms(1800)),
        "after migration",
    );
    take_away(t);
}

#[test]
fn frame_without_elapsed_time_keeps_the_arc() {
    let mut t = spinning();
    t.pump_for(ms(700));
    let before = the_arc(&mut t);
    // A root replacement runs a frame on the same clock.
    for _ in 0..2 {
        t.replace_root(
            Constrain::loose(Size::new(200.0, 200.0))
                .child(Center::new().child(ActivityIndicator::new())),
        );
    }
    assert_eq!(the_arc(&mut t), before, "no time, no motion");
    take_away(t);
}

#[test]
fn indicator_ticks_preserve_surrounding_paint_content() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    use flui_widgets::CustomPaint;

    /// Counts how many times what stands beside the indicator is recorded.
    #[derive(Debug)]
    struct Counted(Rc<Cell<usize>>);

    impl CustomPainter for Counted {
        fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {
            self.0.set(self.0.get() + 1);
        }

        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            true
        }
    }

    let recorded = Rc::new(Cell::new(0));
    let mut t = in_window(
        Row::new((
            CustomPaint::new()
                .painter(Counted(Rc::clone(&recorded)))
                .child(SizedBox::new(160.0, 200.0)),
            ActivityIndicator::new(),
        )),
        200,
        200,
    );
    // The tree paints the arc anew at each tick; the raster side would leave the whole scene be.
    slow_down(&mut t);
    t.pump_for(Duration::ZERO);
    let original = recorded.get();
    assert!(original > 0, "the painter beside the indicator ran");
    let mut previous_arc = the_arc(&mut t);
    for elapsed in [ms(300), ms(900), ms(1500)] {
        t.pump_for(elapsed);
        let current_arc = the_arc(&mut t);
        assert_ne!(current_arc, previous_arc, "the indicator actually moves");
        assert_eq!(
            recorded.get(),
            original,
            "an indicator tick records nothing of what stands beside it"
        );
        previous_arc = current_arc;
    }
    take_away(t);
}

#[test]
fn a_day_later() {
    let driver = AnimationRegistryDriver::new();
    let mut t = shown(AnimationRegistryScope::new(
        driver.animation_registry().clone(),
        Center::new().child(ActivityIndicator::new()),
    ));
    let mut clock = flui_animation::MotionClock::new();
    let mut at = |time: Duration| {
        driver.tick_all(&clock.frame(time));
        t.pump();
        the_arc(&mut t)
    };
    at(Duration::ZERO);
    let before = at(ms(1800));
    // More than a day, a whole number of cycles: the same frame, nothing accumulated.
    let (start, sweep) = at(ms(1800) + Duration::from_secs(100_002));
    assert_angle(start, expected_rotation(ms(1800)), "a day later");
    assert!(
        (start - before.0)
            .rem_euclid(TAU)
            .min((before.0 - start).rem_euclid(TAU))
            < 1e-6
    );
    assert!((sweep - before.1).abs() < 1e-6, "{sweep} vs {}", before.1);
    show(&mut t, SizedBox::shrink());
    t.finish();
}

#[test]
fn announced_as_a_loading_spinner() {
    let mut t = spinning();
    let node = t.read(&find::role(WireRole::ProgressIndicator));
    assert_eq!(
        node.name.as_deref(),
        Some("Loading"),
        "the indicator's label"
    );
    take_away(t);
}

mod reduced_motion_keeps_visible_loading_without_continuation {
    use super::*;
    use flui_animation::MotionOverride;

    #[test]
    fn live() {
        policy_case(false);
    }

    #[test]
    fn initial() {
        policy_case(true);
    }

    fn policy_case(initially_reduced: bool) {
        let mut t = shown(SizedBox::shrink());
        let animation_registry = t.platform().animation_registry();
        t.platform().set_motion(if initially_reduced {
            MotionOverride::Reduce
        } else {
            MotionOverride::Full
        });
        t.replace_root(AnimationRegistryScope::new(
            animation_registry.clone(),
            Center::new().child(ActivityIndicator::new()),
        ));
        t.pump_for(Duration::ZERO);
        if !initially_reduced {
            t.pump_for(ms(300));
            t.platform().set_motion(MotionOverride::Reduce);
            t.pump_for(Duration::ZERO);
        }
        let stopped = the_arc(&mut t);
        assert!(stopped.1 > 0.0, "static loading stays visible");
        t.pump_for(ms(350));
        assert_eq!(the_arc(&mut t), stopped, "Reduce stops visible motion");
        assert!(
            !animation_registry.has_running(),
            "a parked indicator needs no continuation"
        );
        t.pump_for(Duration::ZERO);
        let tree = t.platform().accessibility_tree();
        let node = tree
            .find_by_label("Loading")
            .expect("loading label retained");
        assert_eq!(node.role(), Role::ProgressIndicator);
        assert_eq!(node.value(), None, "unknown work has no percentage");
        t.platform().set_motion(MotionOverride::Full);
        t.pump_for(Duration::ZERO);
        let resumed = the_arc(&mut t);
        t.pump_for(ms(300));
        assert_ne!(the_arc(&mut t), resumed, "Full resumes visible motion");
        show(&mut t, SizedBox::shrink());
        assert!(
            animation_registry.is_empty(),
            "unmount releases the parked or resumed owner"
        );
        t.finish();
    }
}

#[derive(Clone, flui_view::StatefulView)]
struct KeyedIndicator {
    isolated: bool,
    #[view(key)]
    key: flui_view::GlobalKey<KeyedIndicatorState>,
    registry: std::rc::Rc<std::cell::RefCell<Option<AnimationRegistry>>>,
    inits: std::rc::Rc<std::cell::Cell<usize>>,
}

struct KeyedIndicatorState {
    registry: std::rc::Rc<std::cell::RefCell<Option<AnimationRegistry>>>,
    inits: std::rc::Rc<std::cell::Cell<usize>>,
}

impl flui_view::StatefulView for KeyedIndicator {
    type State = KeyedIndicatorState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedIndicatorState {
            registry: self.registry.clone(),
            inits: self.inits.clone(),
        }
    }
}

impl flui_view::ViewState<KeyedIndicator> for KeyedIndicatorState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        self.inits.set(self.inits.get() + 1);
        self.did_change_dependencies(ctx);
    }
    fn did_change_dependencies(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        *self.registry.borrow_mut() = AnimationRegistryScope::maybe_of(ctx);
    }
    fn build(
        &self,
        view: &KeyedIndicator,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        if view.isolated {
            flui_widgets::Semantics::new()
                .child(flui_widgets::RepaintBoundary::new().child(ActivityIndicator::new()))
                .boxed()
        } else {
            ActivityIndicator::new().boxed()
        }
    }
}

#[test]
fn keyed_indicator_moves_between_configured_permissions_without_restarting() {
    keyed_indicator_permission_case(false);
}

#[test]
fn isolated_keyed_indicator_moves_between_configured_permissions_without_restarting() {
    keyed_indicator_permission_case(true);
}

fn keyed_indicator_permission_case(isolated: bool) {
    use flui_animation::MotionOverride;
    let mut t = shown(SizedBox::shrink());
    let root = t.platform().animation_registry();
    let registry = std::rc::Rc::new(std::cell::RefCell::new(None::<AnimationRegistry>));
    let inits = std::rc::Rc::new(std::cell::Cell::new(0));
    let key = flui_view::GlobalKey::new();
    let tree = |moved, enabled| {
        let child = KeyedIndicator {
            isolated,
            key: key.clone(),
            registry: registry.clone(),
            inits: inits.clone(),
        };
        let empty = SizedBox::shrink().boxed();
        let (left, right) = if moved {
            (empty, child.boxed())
        } else {
            (child.boxed(), empty)
        };
        AnimationRegistryScope::new(
            root.clone(),
            Row::new((
                TickerMode::new(left),
                TickerMode::new(right).enabled(enabled),
            )),
        )
    };
    show(&mut t, tree(false, false));
    t.platform().set_motion(MotionOverride::Full);
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(300));
    let shown = the_arc(&mut t);
    let old = registry
        .borrow()
        .clone()
        .expect("old registry captured through lifecycle");
    show(&mut t, tree(true, false));
    let next = registry
        .borrow()
        .clone()
        .expect("new registry captured through lifecycle");
    assert!(!old.is_same(&next));
    assert!(old.is_empty());
    assert_eq!(next.len(), 1);
    assert_eq!(
        inits.get(),
        1,
        "GlobalKey retains the actual indicator subtree"
    );
    let stopped = the_arc(&mut t);
    assert!(stopped.1 > 0.0);
    t.pump_for(ms(500));
    assert_eq!(the_arc(&mut t), stopped);
    show(&mut t, tree(true, true));
    t.pump_for(Duration::ZERO);
    assert_angle(
        the_arc(&mut t).0,
        expected_rotation(ms(300)),
        "migration preserves the old run's phase",
    );
    t.pump_for(ms(300));
    assert_ne!(
        the_arc(&mut t),
        shown,
        "the retained run advances after resumption"
    );
    show(&mut t, SizedBox::shrink());
    assert!(next.is_empty());
    t.finish();
}

#[test]
fn indicator_paused_paints_static_frame() {
    let first_frame = |(start, sweep): (f64, f64)| {
        assert_angle(start, 0.0, "first frame");
        assert!((sweep - 0.1 * TAU).abs() < 1e-9);
    };
    // A detached AnimationRegistryScope: there is no registry.
    let detached = AnimationRegistryScope::detached(Center::new().child(ActivityIndicator::new()));
    let mut t = shown(detached);
    for _ in 0..2 {
        t.pump_for(ms(450));
        first_frame(the_arc(&mut t));
    }
    t.finish();
    // A disabled TickerMode mutes the registry the indicator joined.
    let mut t =
        shown(TickerMode::new(Center::new().child(ActivityIndicator::new())).enabled(false));
    t.pump_for(ms(900));
    first_frame(the_arc(&mut t));
    t.finish();
}

/// Has the tree move the indicators, at half the speed: the raster side moves none under a host that
/// scales durations.
fn slow_down(t: &mut Tester) {
    let slowed = MotionPreference::from_duration_scale(2.0).expect("a valid scale");
    t.platform()
        .set_system_preferences(SystemPreferences::default().with_motion(slowed));
}

fn two_indicators(count: usize) -> Row {
    Row::new(
        (0..count)
            .map(|_| ActivityIndicator::new().boxed())
            .collect(),
    )
}

#[test]
fn two_indicators_share_one_registry() {
    let mut t = shown(two_indicators(2));
    let animation_registry = t.platform().animation_registry();
    assert_eq!(
        animation_registry.len(),
        2,
        "one registration per indicator"
    );
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(300));
    let both = drawn_arcs(&mut t);
    assert_eq!(both.len(), 2);
    for &(start, _) in &both {
        assert_angle(start, expected_rotation(ms(300)), "each indicator ticks");
    }
    take_away(t);
}

mod indicator_unmount_mid_frame_releases_controller {
    use super::*;

    #[test]
    fn first_source_requests_removal() {
        indicator_callback_requests_removal(0);
    }

    #[test]
    fn second_source_requests_removal() {
        indicator_callback_requests_removal(1);
    }
}

#[derive(Clone)]
struct VisibleIndicators(flui_view::Signal<usize>);

impl flui_view::View for VisibleIndicators {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl flui_view::StatelessView for VisibleIndicators {
    fn build(&self, ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        two_indicators(self.0.get(ctx))
    }
}

fn indicator_callback_requests_removal(source: usize) {
    use std::cell::Cell;
    use std::rc::Rc;

    let mut t = shown(SizedBox::shrink());
    let animation_registry = t.platform().animation_registry();
    slow_down(&mut t);
    let reactive = t.platform().signals();
    let count = reactive.signal(2usize);
    show(&mut t, VisibleIndicators(count));
    t.pump_for(Duration::ZERO);
    // The mounted painter's public repaint source is the indicator's real
    // animation. Copy the handles before invoking any callbacks or pumping.
    let animations = t
        .frame()
        .read_all::<Mounted<flui_objects::RenderCustomPaint>, _>(|paint| {
            paint
                .configuration()
                .painter()
                .and_then(|painter| painter.repaint())
        })
        .into_iter()
        .filter_map(|(placed, animation)| Some((placed.render, animation?)))
        .collect::<Vec<_>>();
    assert_eq!(animations.len(), 2);
    let deliveries = Rc::new([Cell::new(0usize), Cell::new(0usize)]);
    let monitors = animations
        .iter()
        .enumerate()
        .map(|(index, (_, animation))| {
            animation.listen(Rc::new({
                let deliveries = deliveries.clone();
                move || deliveries[index].set(deliveries[index].get() + 1)
            }))
        })
        .collect::<Vec<_>>();
    let requested = Rc::new(Cell::new(false));
    let writer = t.platform().writer();
    let callback = animations[source].1.listen(Rc::new({
        let requested = requested.clone();
        move || {
            if !requested.replace(true) {
                writer
                    .write(|ctx| count.set(ctx, 1))
                    .expect("callback may update visibility");
            }
        }
    }));
    t.pump_for(ms(16));
    assert!(
        requested.get(),
        "removal originates in the indicator callback"
    );
    assert_eq!(
        animation_registry.len(),
        1,
        "same-frame reconciliation retires the owner"
    );
    let retained = t
        .frame()
        .render_all::<Mounted<flui_objects::RenderCustomPaint>>()
        .into_iter()
        .map(|placed| placed.render)
        .collect::<Vec<_>>();
    assert_eq!(retained.len(), 1);
    let survivor = animations
        .iter()
        .position(|(id, _)| *id == retained[0])
        .expect("reconciliation retains one original indicator");
    let departed = 1 - survivor;
    assert_eq!(deliveries[survivor].get(), 1, "survivor receives this tick");
    assert_eq!(deliveries[departed].get(), 1, "departure follows this tick");
    t.pump_for(ms(584));
    let (start, _) = the_arc(&mut t);
    assert_angle(
        start,
        expected_rotation(ms(300)),
        "survivor paints its ticks",
    );
    assert!(
        deliveries[survivor].get() > 1,
        "survivor receives the next ticks"
    );
    assert_eq!(
        deliveries[departed].get(),
        1,
        "disposed source delivers nothing more"
    );
    t.pump_for(ms(600));
    let (start, _) = the_arc(&mut t);
    assert_angle(
        start,
        expected_rotation(ms(600)),
        "survivor advances next frame",
    );
    show(&mut t, SizedBox::shrink());
    assert!(
        animation_registry.is_empty(),
        "retained repaint handles do not retain registrations"
    );
    let after_teardown = deliveries.each_ref().map(Cell::get);
    t.pump_for(ms(600));
    assert_eq!(deliveries.each_ref().map(Cell::get), after_teardown);
    assert!(
        drawn_arcs(&mut t).is_empty(),
        "disposed indicators paint no further arcs"
    );
    drop(callback);
    drop(monitors);
    t.finish();
}

#[test]
fn indicator_rebind_after_unmount() {
    let mut t = shown(SizedBox::shrink());
    let animation_registry = t.platform().animation_registry();
    show(
        &mut t,
        AnimationRegistryScope::new(animation_registry.clone(), two_indicators(2)),
    );
    t.pump_for(Duration::ZERO);
    t.pump_for(ms(300) + TICK_DUE);
    show(
        &mut t,
        AnimationRegistryScope::new(animation_registry.clone(), two_indicators(1)),
    );
    assert_eq!(
        animation_registry.len(),
        1,
        "the unmounted indicator unregistered"
    );
    let replacement = AnimationRegistry::new();
    show(
        &mut t,
        AnimationRegistryScope::new(replacement.clone(), two_indicators(1)),
    );
    assert!(
        animation_registry.is_empty(),
        "the old inherited registry no longer owns the survivor"
    );
    assert_eq!(
        replacement.len(),
        1,
        "a retained state joins its new inherited registry"
    );
    show(
        &mut t,
        AnimationRegistryScope::new(animation_registry, two_indicators(1)),
    );
    assert!(replacement.is_empty());
    t.pump_for(ms(1500) + TICK_DUE);
    let (start, _) = the_arc(&mut t);
    assert_angle(
        start,
        expected_rotation(ms(1800)),
        "the survivor keeps ticking",
    );
    take_away(t);
}

#[test]
fn indicator_ui_runtime_stop_mid_repeat() {
    let mut t = spinning();
    let animation_registry = t.platform().animation_registry();
    t.pump_for(ms(450));
    assert_eq!(animation_registry.len(), 1);
    t.platform().end_session();
    assert_eq!(
        animation_registry.len(),
        0,
        "teardown releases the endless run"
    );
    t.finish();
}

mod refresh_indicator_spins_while_refreshing {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::task::{Poll, Waker};

    use flui_animation::MotionOverride;

    #[test]
    fn full() {
        refreshing_case(MotionOverride::Full);
    }

    #[test]
    fn reduced() {
        refreshing_case(MotionOverride::Reduce);
    }

    fn refreshing_case(preference: MotionOverride) {
        let refresh = RefreshController::new();
        let done = Rc::new(Cell::new(false));
        let waker: Rc<RefCell<Option<Waker>>> = Rc::default();
        let (gate, parked) = (Rc::clone(&done), Rc::clone(&waker));
        let mut t = in_window(
            RefreshIndicator::new(
                GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
                    RefreshIntent::command("Refresh"),
                    SizedBox::new(24.0, 24.0),
                )))
                .expect("one labelled command"),
                SingleChildScrollView::new()
                    .controller(ScrollController::new())
                    .child(SizedBox::new(250.0, 5000.0)),
            )
            .controller(refresh.clone())
            .on_refresh(move |_ctx| {
                let (gate, parked) = (Rc::clone(&gate), Rc::clone(&parked));
                std::future::poll_fn(move |ctx| {
                    if gate.get() {
                        return Poll::Ready(());
                    }
                    *parked.borrow_mut() = Some(ctx.waker().clone());
                    Poll::Pending
                })
            }),
            300,
            300,
        );
        let animation_registry = t.platform().animation_registry();
        let idle = animation_registry.len();
        t.platform().set_motion(preference);
        t.pump_for(Duration::ZERO);
        assert!(drawn_arcs(&mut t).is_empty(), "no spinner while idle");

        let finger = HeldPointer::touch();
        finger.press(&mut t, LogicalPoint::new(100.0, 40.0));
        for y in [60.0, 100.0, 140.0, 180.0, 220.0] {
            finger.move_to(&mut t, LogicalPoint::new(100.0, y));
        }
        t.pump_for(ms(16));
        assert!(
            refresh.pull_distance_px() > 0.0,
            "the finger is still pulling"
        );
        assert_eq!(
            drawn_arcs(&mut t).len(),
            1,
            "without a style the band holds the spinner while pulling (ADR-0235)"
        );
        finger.release(&mut t);
        for _ in 0..30 {
            t.pump_for(ms(16));
        }
        assert!(refresh.is_refreshing());
        assert_eq!(refresh.pull_distance_px(), 0.0, "the pull settled");
        assert_eq!(
            animation_registry.len(),
            idle + 1,
            "the spinner registered its controller"
        );
        let first = the_arc(&mut t);
        t.pump_for(ms(300));
        let later = the_arc(&mut t);
        if preference == MotionOverride::Full {
            assert_ne!(first, later, "the spinner moves");
        } else {
            assert_eq!(
                first, later,
                "refresh stays visible without cosmetic motion"
            );
            assert!(first.1 > 0.0);
        }

        done.set(true);
        if let Some(waker) = waker.take() {
            waker.wake();
        }
        t.pump_for(ms(16));
        t.pump_for(ms(16));
        assert!(!refresh.is_refreshing());
        assert!(
            drawn_arcs(&mut t).is_empty(),
            "no spinner after the refresh"
        );
        assert_eq!(
            animation_registry.len(),
            idle,
            "the spinner's controller is released"
        );
        t.finish();
    }
}

/// A `RefreshIndicatorStyle` builds the indicator from the phase: the pull's share of the
/// threshold while pulling (capped at one), and its own refreshing indicator in place of the
/// default spinner. A threshold that is not finite and positive is refused where it is set, so
/// the default stands.
mod refresh_style_builds_the_indicator_from_the_phase {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_painting::styling::Color;
    use flui_widgets::{RefreshIndicatorPhase, RefreshIndicatorStyle};

    const STYLED: Color = Color::rgb(1, 2, 3);

    #[test]
    fn pull_past_80_refreshes() {
        style_case(80.0, |pull| pull / 80.0, true);
    }

    #[test]
    fn zero_threshold_falls_back_to_80() {
        style_case(0.0, |pull| pull / 80.0, true);
    }

    #[test]
    fn non_number_threshold_falls_back_to_80() {
        style_case(f64::NAN, |pull| pull / 80.0, true);
    }

    fn style_case(threshold: f64, progress: fn(f64) -> f64, refreshes: bool) {
        let refresh = RefreshController::new();
        let phases = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&phases);
        let mut t = Tester::mount(
            Constrain::tight(Size::new(300.0, 300.0)).child(RefreshIndicatorStyle::new(
                move |phase| {
                    seen.borrow_mut().push(phase);
                    match phase {
                        RefreshIndicatorPhase::Refreshing => {
                            Some(ActivityIndicator::new().color(STYLED).boxed())
                        }
                        _ => None,
                    }
                },
                RefreshIndicator::new(
                    GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
                        RefreshIntent::command("Refresh"),
                        SizedBox::new(24.0, 24.0),
                    )))
                    .expect("one labelled command"),
                    SingleChildScrollView::new()
                        .controller(ScrollController::new())
                        .child(SizedBox::new(300.0, 5000.0)),
                )
                .controller(refresh.clone())
                .threshold_px(threshold)
                .on_refresh(|_ctx| std::future::pending::<()>()),
            )),
        );
        assert!(phases.borrow().is_empty(), "no phase while idle");

        let finger = HeldPointer::touch();
        finger.press(&mut t, LogicalPoint::new(150.0, 40.0));
        let mut pulls = Vec::new();
        for y in [80.0, 110.0] {
            finger.move_to(&mut t, LogicalPoint::new(150.0, y));
            pulls.push(refresh.pull_distance_px());
        }
        let pulled: Vec<RefreshIndicatorPhase> = pulls
            .iter()
            .filter(|&&pull| pull > 0.0)
            .map(|&pull| RefreshIndicatorPhase::Pulling {
                progress: progress(pull).min(1.0),
            })
            .collect();
        assert!(!pulled.is_empty(), "the drag pulled: {pulls:?}");
        assert_eq!(
            *phases.borrow(),
            pulled,
            "the builder sees each pull's share"
        );

        finger.move_to(&mut t, LogicalPoint::new(150.0, 200.0));
        finger.release(&mut t);
        assert_eq!(refresh.is_refreshing(), refreshes);
        t.pump();
        if refreshes {
            assert_eq!(
                phases.borrow().last(),
                Some(&RefreshIndicatorPhase::Refreshing)
            );
            assert_eq!(
                drawn_arcs(&mut t).len(),
                1,
                "the style's spinner, not the default"
            );
            let styled = t.frame().draw_list().iter().any(
                |command| matches!(&command.op, DrawOp::Arc { paint, .. } if paint.color == STYLED),
            );
            assert!(styled, "the style's spinner is drawn");
        } else {
            assert_eq!(
                drawn_arcs(&mut t),
                Vec::<(f64, f64)>::new(),
                "nothing refreshes"
            );
        }
        take_away(t);
    }
}
