//! Criterion benchmarks for flui-animation hot paths.
//!
//! The question: how long the paths that run every frame take (a tween's transform, a curve's
//! evaluation, a spring simulation, the first frame of a retargeted colour spring, a controller
//! tick with its value and status listener fan-out, a curved read, and starting a run), to compare
//! a change to flui-animation before and after it. Run with `cargo bench -p flui-animation`; the
//! numbers in `docs/PERFORMANCE.md` should be sourced from here, not estimated.
//!
//! Every controller benchmark measures a controller that is genuinely mid-run:
//! a time-based run whose duration is far longer than any benchmark can
//! advance, or a simulation that cannot settle in that span. A completed run
//! makes `tick_at` an early return, which prices a lock and a branch rather
//! than a frame.

// Target-level lint relaxations — crate-level allows don't reach this
// target. `unwrap` in bench code: a panic IS the failure report
// (docs/PANIC-POLICY.md).
#![expect(
    clippy::unwrap_used,
    reason = "a panic in a benchmark is the failure report"
)]
// Benchmark harness functions are internal measurement scaffolding, not a
// public API surface, so they are exempt from the crate's missing-docs lint.

use flui_animation::__runtime::AnimationRegistryDriver;
use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};

use flui_animation::{
    Animatable, AnimatedValue, Animation, AnimationController, Curve, CurvedAnimation,
    FrictionSimulation, MotionClock, MotionSpec, Simulation, SpringDescription, SpringSimulation,
    Tolerance, Tween, curves,
};
use flui_foundation::Listenable;
use flui_foundation::geometry::Offset;
use flui_painting::styling::Color;

/// One frame at 60 Hz, in seconds.
const FRAME: f64 = 1.0 / 60.0;

/// A run no benchmark can finish: criterion advances at most a few hundred
/// million frames (a few million seconds at 60 Hz), while this lasts ~136
/// years.
const NEVER_ENDING: Duration = Duration::from_secs(u32::MAX as u64);

fn tween_transform(c: &mut Criterion) {
    let mut group = c.benchmark_group("tween_transform");

    let f = Tween::new(0.0, 100.0);
    group.bench_function("f64", |b| {
        b.iter(|| black_box(f.transform(black_box(0.37))));
    });

    // Premultiplied Oklab: prices the two colour-space conversions (powf/cbrt per
    // channel) each interior frame pays.
    let col = Tween::new(Color::rgba(0, 0, 255, 255), Color::rgba(255, 255, 0, 128));
    group.bench_function("color", |b| {
        b.iter(|| black_box(col.transform(black_box(0.37))));
    });

    let off = Tween::new(Offset::new(0.0, 0.0), Offset::new(100.0, 200.0));
    group.bench_function("offset", |b| {
        b.iter(|| black_box(off.transform(black_box(0.37))));
    });

    group.finish();
}

fn curve_eval(c: &mut Criterion) {
    let mut group = c.benchmark_group("curve_eval");

    group.bench_function("linear", |b| {
        b.iter(|| black_box(curves::LINEAR.transform(black_box(0.37))));
    });
    group.bench_function("ease_in_out", |b| {
        b.iter(|| black_box(curves::EASE_IN_OUT.transform(black_box(0.37))));
    });
    group.bench_function("elastic_out", |b| {
        b.iter(|| black_box(curves::ELASTIC_OUT.transform(black_box(0.37))));
    });
    // Two cubic segments + rescale arithmetic: the M3 emphasized default.
    group.bench_function("three_point_cubic_emphasized", |b| {
        b.iter(|| black_box(curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(black_box(0.37))));
    });

    group.finish();
}

fn spring_step(c: &mut Criterion) {
    let mut group = c.benchmark_group("spring");

    let spring =
        SpringDescription::with_response_and_damping(Duration::from_millis(300), 0.8).unwrap();
    let sim = SpringSimulation::try_new(spring, 0.0, 100.0, 0.0, Tolerance::DEFAULT).unwrap();
    group.bench_function("simulation_x_dx", |b| {
        b.iter(|| {
            let t = black_box(0.1_f64);
            black_box((sim.x(t), sim.dx(t)))
        });
    });

    // Construction includes the rest-time search.
    group.bench_function("simulation_new", |b| {
        b.iter(|| {
            black_box(
                SpringSimulation::try_new(
                    black_box(spring),
                    black_box(0.0),
                    black_box(100.0),
                    black_box(250.0),
                    Tolerance::DEFAULT,
                )
                .unwrap(),
            )
        });
    });

    // Per-component color spring: the first frame after a retarget. Each
    // iteration starts from a freshly retargeted value, so the spring is
    // always in motion; advancing one shared value forever would price a
    // settled spring at an ever-growing elapsed time.
    let smooth =
        SpringDescription::with_duration_and_bounce(Duration::from_millis(500), 0.0).unwrap();
    group.bench_function("animated_value_color_frame", |b| {
        b.iter_batched(
            || {
                let driver = AnimationRegistryDriver::new();
                let mut clock = MotionClock::new();
                let mut value = AnimatedValue::try_new(
                    Color::rgba(0, 0, 0, 255),
                    MotionSpec::Spring(smooth),
                    Some(driver.animation_registry()),
                )
                .unwrap();
                value.animate_to(Color::rgba(255, 128, 0, 255)).unwrap();
                driver.tick_all(&clock.frame(Duration::ZERO));
                (value, driver, clock)
            },
            |(value, driver, mut clock)| {
                driver.tick_all(&clock.frame(black_box(Duration::from_secs_f64(FRAME))));
                black_box(value.value());
                value
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Register `value_listeners` no-op value listeners and `status_listeners`
/// no-op status listeners on `controller`. The registrations stay for good, as
/// the id form's abandoned registrations did: the subscriptions are forgotten
/// on purpose (a deliberate leak; the bench's controller is per-group state
/// whose own teardown retires them).
fn add_listeners(
    controller: &AnimationController,
    value_listeners: usize,
    status_listeners: usize,
) {
    for _ in 0..value_listeners {
        #[expect(
            clippy::mem_forget,
            reason = "a deliberate leak: the bench's listeners outlive the helper the way the id form's abandoned registrations did; the controller's own teardown retires them"
        )]
        std::mem::forget(controller.listen(std::rc::Rc::new(|| {
            black_box(());
        })));
    }
    for _ in 0..status_listeners {
        controller
            .listen_status(std::rc::Rc::new(|status| {
                black_box(status);
            }))
            .forget();
    }
}

/// Advance `controller` one 60 Hz frame per iteration, starting from `t = 0`.
fn bench_live_tick(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    variant: &str,
    controller: &AnimationController,
) {
    assert!(
        controller.is_animating(),
        "the {variant} run must be installed"
    );
    let mut t = 0.0_f64;
    group.bench_function(BenchmarkId::new("tick_at", variant), |b| {
        b.iter(|| {
            t += FRAME;
            controller.tick_at(std::time::Duration::from_secs_f64(black_box(t)));
        });
    });
    assert!(
        controller.is_animating(),
        "the {variant} run must still be live after the benchmark, or it priced a finished run"
    );
    let previous = controller.value();
    controller.tick_at(Duration::from_secs_f64(t + FRAME));
    let next = controller.value();
    assert!(
        previous.is_finite() && next.is_finite() && next != previous,
        "the {variant} run must advance with finite values on the next frame"
    );
}

fn controller_tick(c: &mut Criterion) {
    let mut group = c.benchmark_group("controller");

    // Linear time-based run, no listeners.
    let linear = AnimationController::builder(NEVER_ENDING).build();
    linear.forward().unwrap();
    bench_live_tick(&mut group, "linear", &linear);
    drop(linear);

    // The same run eased through a cubic Bézier.
    let eased = AnimationController::builder(NEVER_ENDING).build();
    eased
        .animate_to_curved(1.0, None, curves::EASE_IN_OUT)
        .unwrap();
    bench_live_tick(&mut group, "ease_in_out", &eased);
    drop(eased);

    // Value fan-out: every tick notifies the value listeners; the status
    // listener is registered but no tick changes the status.
    for value_listeners in [1, 4] {
        let controller = AnimationController::builder(NEVER_ENDING).build();
        add_listeners(&controller, value_listeners, 1);
        controller.forward().unwrap();
        bench_live_tick(
            &mut group,
            &format!("{value_listeners}_value_1_status_listeners"),
            &controller,
        );
        drop(controller);
    }

    // Simulation runs: a near-unit drag that takes ~2e10 s to slow below the
    // default velocity tolerance, and a barely damped spring that rests only
    // after millions of seconds.
    let friction = AnimationController::builder(NEVER_ENDING)
        .unbounded()
        .build();
    friction
        .animate_with(
            FrictionSimulation::try_new(1.0 - 1e-9, 0.0, 1000.0, Tolerance::DEFAULT).unwrap(),
        )
        .unwrap();
    bench_live_tick(&mut group, "simulation_friction", &friction);
    drop(friction);

    let spring = AnimationController::builder(NEVER_ENDING)
        .unbounded()
        .build();
    spring
        .animate_with(
            SpringSimulation::try_new(
                SpringDescription::try_new(1.0, 100.0, 1e-6).unwrap(),
                0.0,
                1000.0,
                0.0,
                Tolerance::DEFAULT,
            )
            .unwrap(),
        )
        .unwrap();
    bench_live_tick(&mut group, "simulation_spring", &spring);
    drop(spring);

    // Reading a curved combinator's value goes through one Arc<dyn> hop and
    // the curve; the parent sits mid-run so the curve is actually evaluated.
    let parent_controller = AnimationController::builder(Duration::from_secs(1)).build();
    parent_controller.forward().unwrap();
    parent_controller.tick_at(std::time::Duration::from_secs_f64(0.37));
    assert!(parent_controller.value() > 0.0 && parent_controller.value() < 1.0);
    let parent: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(parent_controller.clone());
    let curved = CurvedAnimation::new(parent, curves::EASE_IN_OUT);
    group.bench_function("curved_value", |b| {
        b.iter(|| black_box(curved.value()));
    });
    assert!(parent_controller.is_animating());
    drop(curved);
    drop(parent_controller);

    group.finish();
}

fn controller_status(c: &mut Criterion) {
    let mut group = c.benchmark_group("controller");

    // One iteration is two status transitions, each fanned out to every
    // listener: `forward_from(0)` (ForwardSettled -> Forward) and a tick past the
    // end (Forward -> ForwardSettled).
    for status_listeners in [1, 4, 8] {
        let controller = AnimationController::builder(Duration::from_secs(1)).build();
        add_listeners(&controller, 0, status_listeners);
        group.bench_function(BenchmarkId::new("status_fan_out", status_listeners), |b| {
            b.iter(|| {
                black_box(controller.forward_from(0.0).unwrap());
                controller.tick_at(std::time::Duration::from_secs_f64(black_box(2.0)));
            });
        });
        drop(controller);
    }

    // Starting a run from rest on a fresh, unbound controller. Construction
    // and the returned future's drop sit outside the timed region.
    group.bench_function("forward", |b| {
        b.iter_batched(
            || AnimationController::builder(NEVER_ENDING).build(),
            |controller| {
                let run = controller.forward().unwrap();
                (controller, run)
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

criterion_group!(
    benches,
    tween_transform,
    curve_eval,
    spring_step,
    controller_tick,
    controller_status
);
criterion_main!(benches);
