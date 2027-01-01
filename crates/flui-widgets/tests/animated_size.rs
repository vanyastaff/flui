//! [`AnimatedSize`] driven deterministically through the headless binding: a
//! child whose natural size changes animates the container toward it over
//! frames instead of snapping, in `implicit_animations.rs`'s pattern
//! for the sibling implicitly-animated widgets.
//!
//! The second test guards what the box remembers across rebuilds: an unrelated
//! rebuild in the middle of a resize brings a new configuration, and the resize
//! goes on.
use flui_animation::__runtime::AnimationRegistryDriver;
use flui_view::LifecycleContext;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{AnimationRegistry, MotionSpec, SharedCurve, SpringDescription, curves};
use flui_foundation::geometry::Size;
use flui_objects::RenderAnimatedSize;
use flui_painting::Alignment;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::{BuildContext, StatefulView};
use flui_view::{BoxedView, EventContext, IntoView, ViewExt, ViewState};
use flui_widgets::{AnimatedSize, MotionBuilder, SizedBox};
use std::cell::RefCell;

/// A 100 ms run pumped in 20 ms frames spans the run in five steps.
const FRAME: Duration = Duration::from_millis(20);
const RUN: Duration = Duration::from_millis(100);

type EndCallback = Rc<dyn Fn(&mut EventContext<'_>)>;

#[derive(Clone, StatefulView)]
struct SizeProbe {
    side: Rc<RefCell<f64>>,
    alignment: Rc<RefCell<Alignment>>,
    on_end: Option<EndCallback>,
}

struct SizeProbeState {
    side: Rc<RefCell<f64>>,
    alignment: Rc<RefCell<Alignment>>,
    on_end: Option<EndCallback>,
}

impl StatefulView for SizeProbe {
    type State = SizeProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SizeProbeState {
            side: Rc::clone(&self.side),
            alignment: Rc::clone(&self.alignment),
            on_end: self.on_end.clone(),
        }
    }
}

impl ViewState<SizeProbe> for SizeProbeState {
    fn build(&self, _view: &SizeProbe, _ctx: &dyn BuildContext) -> impl IntoView {
        let side = *self.side.borrow();
        let alignment = *self.alignment.borrow();
        let mut animated = AnimatedSize::new()
            .duration(RUN)
            .curve(curves::LINEAR)
            .alignment(alignment)
            .child(SizedBox::new(side, side));
        if let Some(on_end) = self.on_end.clone() {
            animated = animated.on_end(move |ctx| on_end(ctx));
        }
        animated
    }
}

/// The most each view is given, each way.
const SPACE: f64 = 200.0;

/// `view` in a window, given [`SPACE`] each way at most.
fn mount(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::loose(Size::new(SPACE, SPACE)).child(view))
}

/// Shows `view` in place of the last one, its first frame at the same time.
fn show(t: &mut Tester, view: impl IntoView) {
    t.replace_root(Constrain::loose(Size::new(SPACE, SPACE)).child(view));
}

/// The width of the outermost animated box.
fn width(t: &mut Tester) -> f64 {
    let boxes = t.frame().render_all::<Mounted<RenderAnimatedSize>>();
    boxes[0].size.expect("laid out").width
}

#[test]
pub(crate) fn an_active_size_run_migrates_between_registries() {
    let old = AnimationRegistry::new();
    let next = AnimationRegistry::new();
    let tree = |registry, side| {
        AnimationRegistryScope::new(
            registry,
            AnimatedSize::new()
                .duration(RUN)
                .curve(curves::LINEAR)
                .child(SizedBox::new(side, side)),
        )
    };
    let mut t = mount(SizedBox::shrink());
    let window = t.platform().animation_registry();
    for scope in [&old, &next] {
        window.attach_child(scope).expect("a scope of the window");
    }
    show(&mut t, tree(old.clone(), 20.0));
    show(&mut t, tree(old.clone(), 100.0));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let before = width(&mut t);
    assert!(before > 20.0 && before < 100.0);
    assert!(old.has_running());

    show(&mut t, tree(next.clone(), 100.0));
    assert!(old.is_empty(), "size owner withdraws its preceding seat");
    t.pump_for(Duration::ZERO);
    assert!((width(&mut t) - before).abs() < 1e-8);
    t.pump_for(FRAME);
    assert!(width(&mut t) > before && width(&mut t) < 100.0);
    assert!(next.has_running());
    show(&mut t, SizedBox::shrink());
    assert!(next.is_empty(), "unmount withdraws the active size run");
    t.finish();
}

#[test]
pub(crate) fn animated_size_interpolates_to_a_new_child_size_over_frames() {
    let side = Rc::new(RefCell::new(20.0));
    let probe = SizeProbe {
        side: Rc::clone(&side),
        alignment: Rc::new(RefCell::new(Alignment::CENTER)),
        on_end: None,
    };
    let mut t = mount(probe.clone());

    assert!((width(&mut t) - 20.0).abs() < 1e-3, "starts at 20px");

    // Swap in a bigger child (same `SizedBox` type at the same tree
    // position — reconciled in place, not remounted): the AnimatedSize
    // reconciles, its RenderAnimatedSize sees the child's new natural size
    // next layout, and starts a run from 20 toward 100.
    *side.borrow_mut() = 100.0;
    show(&mut t, probe);

    // The detection frame (first pump_for after the retarget) still holds
    // the run-start value: the controller's first tick anchors its epoch.
    t.pump_for(Duration::ZERO);
    assert!(
        width(&mut t) < 21.0,
        "first frame after retarget holds near the start, got {}",
        width(&mut t),
    );

    // Five 20 ms frames over the 100 ms run climb monotonically toward 100.
    let mut samples = Vec::new();
    for _ in 0..5 {
        t.pump_for(FRAME);
        samples.push(width(&mut t));
    }
    for pair in samples.windows(2) {
        assert!(
            pair[1] >= pair[0] - 1e-3,
            "width must not regress across frames: {samples:?}",
        );
    }
    let intermediate = samples[1];
    assert!(
        intermediate > 21.0 && intermediate < 99.0,
        "an intermediate frame shows a partial width, got {intermediate}",
    );
    assert!(
        (samples[4] - 100.0).abs() < 1.0,
        "the run ends at the new 100px width, got {}",
        samples[4],
    );
    t.finish();
}

/// The box follows a child that animates itself and rests with it, however many frames that takes, so
/// that the next change is animated and not taken at once.
#[test]
pub(crate) fn animated_size_rests_once_a_child_that_animates_itself_does() {
    // Among these runs are ones that end at the ninth and at the eighteenth change in a row, where a
    // node that asks for its own layouts is heard no more.
    for frames in 7..=20_u32 {
        let tree = |inner: BoxedView| {
            AnimatedSize::new()
                .duration(RUN)
                .curve(curves::LINEAR)
                .child(inner)
        };
        let moving = |side: f64| {
            AnimatedSize::new()
                .duration(FRAME * frames)
                .curve(curves::LINEAR)
                .child(SizedBox::new(side, side))
                .boxed()
        };
        let mut t = mount(tree(moving(20.0)));
        show(&mut t, tree(moving(100.0)));
        for _ in 0..frames + 4 {
            t.pump_for(FRAME);
        }
        assert_eq!(width(&mut t), 100.0, "{frames} frames: it has followed");
        assert!(
            !t.platform().animation_registry().has_running(),
            "{frames} frames: both are at rest"
        );

        show(&mut t, tree(SizedBox::new(160.0, 160.0).boxed()));
        t.pump_for(FRAME);
        t.pump_for(FRAME);
        let shown = width(&mut t);
        assert!(
            shown > 100.0 && shown < 160.0,
            "{frames} frames: the next change is animated, got {shown}"
        );
        t.finish();
    }
}

#[test]
pub(crate) fn animated_size_completion_writes_a_signal_after_build() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_view::SignalWriteExt;
    use std::cell::Cell;

    let side = Rc::new(Cell::new(20.0));
    let probe = {
        let side = Rc::clone(&side);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            AnimatedSize::new()
                .duration(RUN)
                .curve(curves::LINEAR)
                .on_end(move |ctx| count.update(ctx, |value| *value += 1))
                .child(SizedBox::square(side.get()))
        })
    };
    // A new root view is how the scope hands its probe to build again.
    let root = || probe.view();
    let mut t = mount(root());
    assert_eq!(probe.value(), Ok(0), "mount does not complete a run");

    for (target, completions) in [(100.0, 1), (40.0, 2)] {
        side.set(target);
        show(&mut t, root());
        assert_eq!(probe.value(), Ok(completions - 1));
        let ((), log) = flui_testing::log_capture::capture(|| {
            for _ in 0..8 {
                t.pump_for(FRAME);
            }
        });
        assert_eq!(probe.value(), Ok(completions), "each run completes once");
        assert!(
            !log.contains("refused"),
            "completion write was refused: {log}"
        );
        assert!((width(&mut t) - target).abs() < 1.0);
        t.pump();
        t.pump_for(RUN);
        assert_eq!(probe.value(), Ok(completions), "no completion replay");
    }
    t.finish();
}

#[test]
pub(crate) fn size_completion_keeps_owner_event_order_and_lifetime() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_animation::MotionClock;
    use flui_view::{SignalWriteExt, ViewExt};
    use std::cell::{Cell, RefCell};

    for delivery in ["ordered", "replaced", "late", "unmounted", "panicking"] {
        let side = Rc::new(Cell::new(20.0));
        let generation = Rc::new(Cell::new(1));
        let mounted = Rc::new(Cell::new(true));
        let panic_pending = Rc::new(Cell::new(delivery == "panicking"));
        let events = Rc::new(RefCell::new(Vec::new()));
        let probe = {
            let side = Rc::clone(&side);
            let generation = Rc::clone(&generation);
            let mounted = Rc::clone(&mounted);
            let panic_pending = Rc::clone(&panic_pending);
            let events = Rc::clone(&events);
            SignalProbe::new(move |ProbeSignals { count, .. }| {
                if !mounted.get() {
                    return SizedBox::shrink().boxed();
                }
                let generation = generation.get();
                let events = Rc::clone(&events);
                let panic_pending = Rc::clone(&panic_pending);
                let size = AnimatedSize::new()
                    .duration(RUN)
                    .curve(curves::LINEAR)
                    .child(SizedBox::square(side.get()));
                if delivery == "late" && generation == 1 {
                    return size.boxed();
                }
                size.on_end(move |ctx| {
                    events.borrow_mut().push((generation, "completion"));
                    assert!(!panic_pending.replace(false), "size completion failure");
                    count.update(ctx, |value| *value += 1)
                })
                .boxed()
            })
        };
        let driver = AnimationRegistryDriver::new();
        let registry = driver.animation_registry().clone();
        // A new root view is how the scope hands its probe to build again.
        let root = || AnimationRegistryScope::new(registry.clone(), probe.view());
        let mut t = mount(SizedBox::shrink());
        show(&mut t, root());
        side.set(100.0);
        show(&mut t, root());
        let mut clock = MotionClock::new();
        for millis in [20, 120] {
            driver.tick_all(&clock.frame(Duration::from_millis(millis)));
        }
        assert!(!registry.has_running(), "the real resize run completed");
        assert!(
            events.borrow().is_empty(),
            "effects wait for the owner frame"
        );
        let peer_events = Rc::clone(&events);
        t.platform()
            .post_frame_handle()
            .schedule(move |_| peer_events.borrow_mut().push((0, "peer")))
            .expect("admit the event after completion");
        let result = flui_foundation::panic::catch(|| {
            match delivery {
                "replaced" | "late" => generation.set(2),
                "unmounted" => mounted.set(false),
                _ => {}
            }
            show(&mut t, root());
        });
        assert_eq!(result.is_err(), delivery == "panicking");
        if let Err(payload) = result {
            assert_eq!(
                payload.payload().downcast_ref::<&str>(),
                Some(&"size completion failure")
            );
            assert_eq!(*events.borrow(), [(1, "completion")]);
            t.pump();
        }
        let expected = if delivery == "unmounted" {
            vec![(0, "peer")]
        } else {
            vec![(generation.get(), "completion"), (0, "peer")]
        };
        assert_eq!(*events.borrow(), expected, "delivery={delivery}");
        if delivery == "unmounted" {
            assert!(registry.is_empty());
            t.pump_for(RUN);
            assert_eq!(*events.borrow(), expected, "no removed-owner completion");
        } else {
            assert!((width(&mut t) - 100.0).abs() < 1.0);
            let before = probe.value().expect("mounted signal");
            side.set(40.0);
            show(&mut t, root());
            for millis in [140, 240] {
                driver.tick_all(&clock.frame(Duration::from_millis(millis)));
            }
            t.pump();
            assert_eq!(
                probe.value(),
                Ok(before + 1),
                "next completion after recovery"
            );
            assert!((width(&mut t) - 40.0).abs() < 1.0);
            let completed_events = events.borrow().clone();
            t.pump();
            assert_eq!(*events.borrow(), completed_events, "no replay");
        }
        if delivery == "panicking" {
            t.finish_unchecked("the completion callback panicked in one of its steps");
        } else {
            t.finish();
        }
    }
}

/// By default a resize follows a critically damped spring: it never
/// overshoots, is still short of the target where a 200 ms curve would have
/// arrived, settles exactly, and a retarget mid-flight starts from the size
/// shown.
#[test]
pub(crate) fn animated_size_defaults_to_a_critically_damped_spring() {
    let tree = |side: f64| AnimatedSize::new().child(SizedBox::new(side, side));
    let mut t = mount(tree(20.0));
    show(&mut t, tree(100.0));
    let mut previous = width(&mut t);
    let mut samples = Vec::new();
    for _ in 0..11 {
        t.pump_for(FRAME);
        let shown = width(&mut t);
        assert!(
            shown >= previous - 1e-9 && shown <= 100.0 + 1e-9,
            "monotonic, no overshoot: {shown}"
        );
        previous = shown;
        samples.push(shown);
    }
    assert!(
        previous < 99.0,
        "a spring is still short of the target after 220 ms, got {samples:?}"
    );
    show(&mut t, tree(60.0));
    assert!(
        (width(&mut t) - previous).abs() < 1e-6,
        "a retarget starts from the size shown"
    );
    for _ in 0..40 {
        t.pump_for(FRAME);
    }
    assert!(
        (width(&mut t) - 60.0).abs() < 1e-6,
        "settles on the new size"
    );
    t.finish();
}

fn spring(stiffness: f64, ratio: f64) -> SpringDescription {
    SpringDescription::with_damping_ratio(1.0, stiffness, ratio).expect("a valid spring")
}

/// A resize retargeted mid-flight carries the laid-out size's velocity into
/// the new run instead of restarting from rest.
#[test]
pub(crate) fn size_retarget_preserves_the_laid_out_velocity() {
    let tree = |side: f64| AnimatedSize::new().child(SizedBox::new(side, side));
    let mut t = mount(tree(20.0));
    show(&mut t, tree(180.0));
    for _ in 0..4 {
        t.pump_for(FRAME);
    }
    let h = Duration::from_micros(100);
    let previous = width(&mut t);
    t.pump_for(h);
    let seam = width(&mut t);
    let arriving = (seam - previous) / h.as_secs_f64();
    assert!(arriving > 100.0, "the size was growing: {arriving}");
    show(&mut t, tree(60.0));
    assert!(
        (width(&mut t) - seam).abs() < 1e-9,
        "no jump at the retarget"
    );
    t.pump_for(h);
    let departing = (width(&mut t) - seam) / h.as_secs_f64();
    assert!(
        (departing - arriving).abs() < arriving * 0.02,
        "the size velocity was lost: {arriving} -> {departing}"
    );
    t.finish();
}

/// An underdamped spring overshoots the new size, then settles exactly on it.
#[test]
pub(crate) fn an_underdamped_spring_overshoots_the_new_size_and_settles() {
    let tree = |side: f64| {
        AnimatedSize::new()
            .spring(spring(400.0, 0.3))
            .child(SizedBox::new(side, side))
    };
    let mut t = mount(tree(20.0));
    show(&mut t, tree(100.0));
    let mut widest = 0.0_f64;
    for _ in 0..100 {
        t.pump_for(FRAME);
        widest = widest.max(width(&mut t));
    }
    assert!(
        widest > 110.0,
        "the spring overshoots 100, peaked at {widest}"
    );
    assert!(
        (width(&mut t) - 100.0).abs() < 1e-9,
        "settles on the new size"
    );
    assert!(
        !t.platform().animation_registry().has_running(),
        "and stops"
    );
    t.finish();
}

/// Under reduced motion even a spring far too slow to settle within any
/// probe lands on the new size in the first frame.
#[test]
pub(crate) fn a_slow_spring_lands_on_the_new_size_under_reduced_motion() {
    use flui_animation::MotionOverride;

    let tree = |side: f64| {
        AnimatedSize::new()
            .spring(spring(0.001, 1.0))
            .child(SizedBox::new(side, side))
    };
    let mut t = mount(tree(20.0));
    t.platform().set_motion(MotionOverride::Reduce);
    show(&mut t, tree(100.0));
    t.pump_for(Duration::ZERO);
    assert!(
        (width(&mut t) - 100.0).abs() < 1e-9,
        "lands on 100 in the first frame, got {}",
        width(&mut t)
    );
    t.finish();
}

/// A rebuild that changes only the motion while a resize is in flight keeps
/// the size shown, and the run still lands on the target.
#[test]
pub(crate) fn a_motion_change_mid_resize_keeps_the_size_shown() {
    let tree = |motion: MotionSpec, side: f64| {
        AnimatedSize::new()
            .motion(motion)
            .child(SizedBox::new(side, side))
    };
    let spring = MotionSpec::Spring(spring(400.0, 1.0));
    let curve = MotionSpec::Curve {
        duration: Duration::from_millis(300),
        curve: SharedCurve::new(curves::EASE_IN),
    };
    let mut t = mount(tree(spring.clone(), 20.0));
    show(&mut t, tree(spring, 100.0));
    for _ in 0..4 {
        t.pump_for(FRAME);
    }
    let shown = width(&mut t);
    assert!(shown > 30.0 && shown < 90.0, "mid-flight, got {shown}");
    show(&mut t, tree(curve, 100.0));
    assert!(
        (width(&mut t) - shown).abs() < 1e-9,
        "the motion change kept {shown}, got {}",
        width(&mut t)
    );
    t.pump_for(Duration::from_millis(1));
    assert!(
        (width(&mut t) - shown).abs() < 1.0,
        "no jump on the next frame either: {shown} -> {}",
        width(&mut t)
    );
    for _ in 0..20 {
        t.pump_for(FRAME);
    }
    assert!((width(&mut t) - 100.0).abs() < 1e-9, "lands on the target");
    t.finish();
}

/// A spring that finishes before the next layout completes the resize once:
/// the size at its target is not run again.
#[test]
pub(crate) fn a_spring_finishing_before_layout_completes_once() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_animation::MotionClock;
    use flui_view::SignalWriteExt;
    use std::cell::Cell;

    let side = Rc::new(Cell::new(20.0));
    let probe = {
        let side = Rc::clone(&side);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            AnimatedSize::new()
                .on_end(move |ctx| count.update(ctx, |value| *value += 1))
                .child(SizedBox::square(side.get()))
        })
    };
    let driver = AnimationRegistryDriver::new();
    let registry = driver.animation_registry().clone();
    // A new root view is how the scope hands its probe to build again.
    let root = || AnimationRegistryScope::new(registry.clone(), probe.view());
    let mut t = mount(SizedBox::shrink());
    t.platform()
        .animation_registry()
        .attach_child(&registry)
        .expect("a scope of the window");
    show(&mut t, root());
    side.set(100.0);
    show(&mut t, root());
    // The registry runs the spring to rest without an intervening layout.
    let mut clock = MotionClock::new();
    let mut millis = 20;
    while registry.has_running() || millis == 20 {
        driver.tick_all(&clock.frame(Duration::from_millis(millis)));
        millis += 16;
    }
    assert!(!registry.has_running(), "the spring finished");
    for _ in 0..6 {
        t.pump_for(FRAME);
    }
    assert!((width(&mut t) - 100.0).abs() < 1e-9, "the resize landed");
    assert!(!registry.has_running(), "nothing runs at the target");
    assert_eq!(probe.value(), Ok(1), "one resize completes once");
    t.finish();
}

/// A resize thousands of pixels long comes to rest in geometry units: its
/// last moving frame is already within a hundredth of a pixel or so of the
/// target, so landing does not jump.
#[test]
pub(crate) fn a_long_spring_resize_lands_without_a_jump() {
    let tree = |side: f64| AnimatedSize::new().child(SizedBox::new(side, 10.0));
    let long = Size::new(100_000.0, 100_000.0);
    let space = |side| Constrain::loose(long).child(tree(side));
    let mut t = Tester::mount(space(20.0));
    t.replace_root(space(50_000.0));
    let mut previous = width(&mut t);
    for _ in 0..250 {
        // One frame at a time: the jump of the last one is what is held.
        t.pump();
        let shown = width(&mut t);
        if shown == 50_000.0 {
            assert!(
                (shown - previous).abs() < 0.05,
                "landing jumped from {previous} to {shown}"
            );
            t.finish();
            return;
        }
        previous = shown;
    }
    panic!("the resize never landed, last shown {previous}");
}

/// A curve resize follows the same motion segment as every implicit value,
/// starting and arriving at rest: a linear 100 ms run at a quarter of its
/// duration shows `3t² − 2t³ = 0.15625` of the span, not the raw 0.25.
#[test]
pub(crate) fn a_curve_resize_follows_the_motion_segment() {
    let tree = |side: f64| {
        AnimatedSize::new()
            .duration(RUN)
            .curve(curves::LINEAR)
            .child(SizedBox::new(side, side))
    };
    let mut t = mount(tree(20.0));
    show(&mut t, tree(100.0));
    t.pump_for(Duration::ZERO);
    assert!(
        (width(&mut t) - 20.0).abs() < 1e-9,
        "the first tick anchors"
    );
    t.pump_for(RUN / 4);
    let shown = width(&mut t);
    assert!(
        (shown - (20.0 + 80.0 * 0.15625)).abs() < 1e-6,
        "a quarter of the way shows the segment value 32.5, got {shown}"
    );
    t.finish();
}

/// One rebuild that changes both the child size and the motion (here to an
/// instant one) retargets the run in flight once: the run it displaced never
/// reached its old target, so only the last resize completes.
#[test]
pub(crate) fn a_size_and_motion_change_together_complete_one_resize() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_view::SignalWriteExt;
    use std::cell::{Cell, RefCell};

    let side = Rc::new(Cell::new(20.0));
    let motion = Rc::new(RefCell::new(MotionSpec::Spring(spring(400.0, 1.0))));
    let probe = {
        let side = Rc::clone(&side);
        let motion = Rc::clone(&motion);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            AnimatedSize::new()
                .motion(motion.borrow().clone())
                .on_end(move |ctx| count.update(ctx, |value| *value += 1))
                .child(SizedBox::square(side.get()))
        })
    };
    // A new root view is how the scope hands its probe to build again.
    let root = || probe.view();
    let mut t = mount(root());
    side.set(100.0);
    show(&mut t, root());
    for _ in 0..3 {
        t.pump_for(FRAME);
    }
    assert!(width(&mut t) > 20.0 && width(&mut t) < 100.0, "mid-flight");
    assert_eq!(probe.value(), Ok(0));

    side.set(60.0);
    *motion.borrow_mut() = MotionSpec::Curve {
        duration: Duration::from_micros(100),
        curve: SharedCurve::new(curves::LINEAR),
    };
    show(&mut t, root());
    for _ in 0..6 {
        t.pump_for(FRAME);
    }
    assert!(
        (width(&mut t) - 60.0).abs() < 1e-9,
        "landed on the new size"
    );
    assert_eq!(
        probe.value(),
        Ok(1),
        "one completion for one displayed resize"
    );
    t.finish();
}
