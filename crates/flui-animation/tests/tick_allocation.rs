//! Running frames and retirement of idle registry owners must not allocate.
//!
//! One `AnimationRegistry::tick_all` advances a live scalar controller, four-component
//! insets and a seven-component nested geometry/color value, each with four
//! value listeners, and a seven-component spring whose rest a device pixel
//! ratio change re-plans. Observer conversion and scalar keyframe evaluation are
//! included in the measured window with the counting `#[global_allocator]`. That
//! allocator is process-wide, which is why this file is a test target of its
//! own rather than a module of `tests/main.rs`.
//!
//! Each measured claim includes a positive allocation control. Counters are
//! per-thread, so concurrent lifecycle cases and libtest's harness thread cannot
//! add allocations to another case's measured window. The retirement case has
//! no active run or user callbacks; admission remains outside its window.

use flui_animation::__runtime::AnimationRegistryDriver;
use std::cell::Cell;
use std::hint::black_box;

use std::time::Duration;

use flui_animation::{
    AnimatedValue, Animation, AnimationController, AnimationRegistry, Keyframes, LinearStop,
    MotionClock, MotionSpec, MotionValue, PiecewiseLinear, ReverseAnimation, SharedCurve,
    SpringCurve, SpringDescription, Tolerance, curves,
};
use flui_foundation::Listenable;
use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Offset};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_painting::styling::Color;

#[derive(Clone, MotionValue)]
struct Appearance {
    position: Offset<f64>,
    color: Color,
}

#[derive(Clone, MotionValue)]
struct CardMotion(Appearance, #[motion(length)] f64);

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// A run no frame in this test can finish.
const NEVER_ENDING: Duration = Duration::from_secs(u32::MAX as u64);

/// One frame at 60 Hz, in seconds.
const FRAME: f64 = 1.0 / 60.0;

/// Idle owner teardown has no user run or callback to prepare. Admission is
/// measured separately as a positive control; observers keep the allocation
/// alive while actual disposal must withdraw the registry and refuse new runs.
#[test]
fn retiring_idle_registry_owners_allocates_nothing() {
    for count in [1, 1_000, 10_000] {
        let admission_before = HeapCounts::now().allocations;
        let registry = AnimationRegistry::new();
        let mut observers = Vec::with_capacity(count);
        let owners: Vec<_> = (0..count)
            .map(|_| {
                let owner =
                    AnimationController::builder(Duration::from_secs(1)).build_on(Some(&registry));
                observers.push(owner.controller().clone());
                owner
            })
            .collect();
        assert_eq!(registry.len(), count);
        assert!(
            HeapCounts::now().allocations > admission_before,
            "admission must exercise the same counting allocator"
        );
        let before = HeapCounts::now();
        for mut owner in owners {
            black_box(&mut owner).dispose();
        }
        let spent = HeapCounts::now().since(before);
        let (calls, bytes) = (spent.allocations, spent.allocated_bytes);
        assert!(registry.is_empty(), "every retired seat is withdrawn");
        for observer in observers {
            assert!(
                matches!(
                    observer.forward(),
                    Err(flui_animation::AnimationError::Disposed)
                ),
                "an observing clone cannot restart the retired owner"
            );
        }
        assert_eq!(
            calls, 0,
            "retiring {count} idle registry owners allocated {calls} times ({bytes} bytes)"
        );
    }
}

/// 1. **The claim:** after warmup, every `tick_all` that advances a running
///    controller and notifies its four value listeners allocates nothing.
/// 2. **The negative control:** starting a run on the same controller does
///    allocate (its `AnimationRunFuture`), so a counter that counts nothing cannot
///    pass claim 1. It runs after the measured loop, so it cannot taint it.
#[test]
fn a_steady_state_frame_allocates_nothing() {
    let registry_driver = AnimationRegistryDriver::new();
    let animation_registry = registry_driver.registry().clone();
    let owner = AnimationController::builder(NEVER_ENDING).build_on(Some(&animation_registry));
    let controller = owner.controller();
    // Four listeners held for the whole measured frame, as the id form's
    // abandoned registrations did.
    #[expect(
        clippy::collection_is_never_read,
        reason = "the vector only holds the listeners to the scope's end, where the id form abandoned them"
    )]
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(controller.listen(std::rc::Rc::new(|| {
            black_box(());
        })));
    }
    controller
        .listen_status(std::rc::Rc::new(|status| {
            black_box(status);
        }))
        .forget();
    let _run = controller.forward().expect("forward on a live controller");
    let mut vector = AnimatedValue::try_new(
        EdgeInsets::ZERO,
        MotionSpec::Curve {
            duration: Duration::from_secs(3600),
            curve: SharedCurve::new(curves::LINEAR),
        },
        Some(&animation_registry),
    )
    .expect("finite vector with a live registry");
    let stream = vector.animation();
    for _ in 0..4 {
        held.push(stream.listen(std::rc::Rc::new(|| {
            black_box(());
        })));
    }
    let _vector_run = vector
        .animate_to(EdgeInsets::new(10.0, 20.0, 30.0, 40.0))
        .expect("finite vector target");

    // Seven components exceed the component run's inline segment storage.
    // Admission may allocate; sampling and rebuilding this value may not.
    let mut nested = AnimatedValue::try_new(
        CardMotion(
            Appearance {
                position: Offset::ZERO,
                color: Color::rgb(255, 0, 0),
            },
            1.0,
        ),
        MotionSpec::Curve {
            duration: Duration::from_secs(3600),
            curve: SharedCurve::new(curves::LINEAR),
        },
        Some(&animation_registry),
    )
    .expect("finite nested value with a live registry");
    let nested_stream = nested.animation();
    let nested_deliveries = std::rc::Rc::new(Cell::new(0usize));
    for _ in 0..4 {
        let delivered = nested_deliveries.clone();
        held.push(nested_stream.listen(std::rc::Rc::new(move || {
            delivered.set(delivered.get() + 1);
        })));
    }
    let _nested_run = nested
        .animate_to(CardMotion(
            Appearance {
                position: Offset::new(10.0, 20.0),
                color: Color::rgba(255, 0, 0, 0),
            },
            2.0,
        ))
        .expect("finite nested target");
    // A seven-component spring slow enough to move through the whole window
    // (`ω = 0.01`), whose rest a device pixel ratio change re-plans on the
    // frame path.
    let mut sprung = AnimatedValue::try_new(
        CardMotion(
            Appearance {
                position: Offset::ZERO,
                color: Color::rgb(255, 0, 0),
            },
            0.0,
        ),
        MotionSpec::Spring(
            SpringDescription::with_damping_ratio(1.0, 1e-4, 1.0).expect("slow critical spring"),
        ),
        Some(&animation_registry),
    )
    .expect("finite sprung value with a live registry");
    let _sprung_run = sprung
        .animate_to(CardMotion(
            Appearance {
                position: Offset::new(1e4, 1e4),
                color: Color::rgba(0, 0, 255, 0),
            },
            1e4,
        ))
        .expect("finite sprung target");
    let dense = DevicePixelRatio::try_new(3.0).expect("a ratio within MIN..=MAX");
    let track = Keyframes::builder(0.0, Duration::from_secs(3600))
        .cubic(1.0, Duration::from_mins(30))
        .cubic(0.0, Duration::from_mins(30))
        .build()
        .expect("finite scalar keyframe track");
    let eased_tracks = [
        Keyframes::builder(0.0, Duration::from_secs(3600))
            .to(
                1.0,
                Duration::from_secs(3600),
                PiecewiseLinear::try_new(&[
                    LinearStop::new(0.0),
                    LinearStop::new(0.25),
                    LinearStop::new(1.0),
                ])
                .expect("normalized stops"),
            )
            .build()
            .expect("finite piecewise track"),
        Keyframes::builder(0.0, Duration::from_secs(3600))
            .to(
                1.0,
                Duration::from_secs(3600),
                SpringCurve::try_new(
                    SpringDescription::try_new(1.0, 100.0, 20.0).expect("critical spring"),
                    Tolerance::DEFAULT,
                )
                .expect("finite spring duration"),
            )
            .build()
            .expect("finite spring track"),
    ];

    // Warmup: the first frame anchors the run; later ones settle any
    // one-time lazy initialisation outside the measured path.
    let mut now = 0.0_f64;
    let mut clock = MotionClock::new();
    for _ in 0..16 {
        registry_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        now += FRAME;
    }

    const FRAMES: usize = 10_000;
    let mut frames_with_allocation = 0usize;
    let mut total_calls = 0_u64;
    let mut total_bytes = 0_u64;
    let mut worst_frame_bytes = 0_u64;
    let start_value = controller.value();
    let start_insets = vector.value();
    let start_nested = nested_stream.value();
    let start_sprung = sprung.value();
    let deliveries_before = nested_deliveries.get();
    let start_track = track.value_at(Duration::from_secs_f64(now));
    let start_eased = eased_tracks
        .each_ref()
        .map(|track| track.value_at(Duration::from_secs_f64(now)));
    for frame in 0..FRAMES {
        let before = HeapCounts::now();

        // A window moved between monitors: the spring re-plans its rest at
        // the next tick, inside the measured frame.
        if frame % 100 == 50 {
            registry_driver.set_device_pixel_ratio(if frame % 200 == 50 {
                dense
            } else {
                DevicePixelRatio::ONE
            });
        }
        registry_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        now += FRAME;

        black_box(stream.value());
        black_box(nested_stream.value());
        black_box(track.value_at(Duration::from_secs_f64(now)));
        for track in &eased_tracks {
            black_box(track.value_at(Duration::from_secs_f64(now)));
        }
        let spent = HeapCounts::now().since(before);
        let (calls, bytes) = (spent.allocations, spent.allocated_bytes);
        total_calls += calls;
        total_bytes += bytes;
        if calls != 0 {
            frames_with_allocation += 1;
            worst_frame_bytes = worst_frame_bytes.max(bytes);
        }
    }

    for (track, start) in eased_tracks.iter().zip(start_eased) {
        assert!(
            track.value_at(Duration::from_secs_f64(now)) > start,
            "authored easing advances throughout the measured window"
        );
    }
    assert!(
        controller.status().is_directional() && controller.value() > start_value,
        "the measured frames must advance a live run, or they priced an early return"
    );
    let final_insets = vector.value();
    assert!(
        !vector.is_settled()
            && final_insets.top > start_insets.top
            && final_insets.right > start_insets.right
            && final_insets.bottom > start_insets.bottom
            && final_insets.left > start_insets.left,
        "the measured vector must advance every component of its live run"
    );
    let final_nested = nested_stream.value();
    assert!(
        !nested.is_settled()
            && final_nested.0.position.dx > start_nested.0.position.dx
            && final_nested.0.position.dy > start_nested.0.position.dy
            && final_nested.0.color.opacity() < start_nested.0.color.opacity()
            && final_nested.1 > start_nested.1,
        "the nested geometry, color and scalar must advance during measurement"
    );
    let final_sprung = sprung.value();
    assert!(
        !sprung.is_settled()
            && final_sprung.0.position.dx > start_sprung.0.position.dx
            && final_sprung.1 > start_sprung.1,
        "the spring must move through the ratio changes of the window"
    );
    assert_eq!(nested_deliveries.get() - deliveries_before, 4 * FRAMES);
    assert!(track.value_at(Duration::from_secs_f64(now)) > start_track);
    eprintln!(
        "tick_allocation: {FRAMES} frames -- {total_calls} allocating calls, {total_bytes} \
         bytes, {worst_frame_bytes} bytes on the worst frame, {frames_with_allocation} frames \
         allocated at least once"
    );
    assert_eq!(
        frames_with_allocation, 0,
        "{frames_with_allocation} of {FRAMES} steady-state frames allocated (worst: \
         {worst_frame_bytes} bytes); advancing a live run and notifying up to four value \
         listeners must not allocate"
    );

    let calls_before_start = HeapCounts::now().allocations;
    let restarted = controller.forward_from(0.0);
    let calls_after_start = HeapCounts::now().allocations;
    assert!(restarted.is_ok());
    assert!(
        calls_after_start > calls_before_start,
        "starting a run must allocate its future; if it does not, the counter is not \
         counting and the zero-allocation claim above proves nothing"
    );

    // Wrapper composition must preserve the same frame-path contract. Each
    // channel has only one listener, so this measures relay depth rather than
    // a listener snapshot exceeding its inline capacity.
    for depth in [1, 5, 32] {
        let registry_driver = AnimationRegistryDriver::new();
        let animation_registry = registry_driver.registry().clone();
        let owner = AnimationController::builder(NEVER_ENDING).build_on(Some(&animation_registry));
        let controller = owner.controller();
        let mut leaf: std::rc::Rc<dyn Animation<f64>> = std::rc::Rc::new(controller.clone());
        for _ in 0..depth {
            leaf = std::rc::Rc::new(ReverseAnimation::new(leaf));
        }
        let delivered = std::rc::Rc::new(Cell::new(0usize));
        let observed = delivered.clone();
        let _listening = leaf.listen(std::rc::Rc::new(move || observed.set(observed.get() + 1)));
        let _run = controller.forward().expect("forward on a live controller");
        let mut clock = flui_animation::MotionClock::new();
        let mut now = 0.0;
        for _ in 0..16 {
            registry_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
            now += FRAME;
        }
        let start_value = leaf.value();
        let deliveries_before = delivered.get();
        let before = HeapCounts::now();
        for _ in 0..FRAMES {
            registry_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
            now += FRAME;
        }
        let spent = HeapCounts::now().since(before);
        let (calls, bytes) = (spent.allocations, spent.allocated_bytes);
        assert_eq!(delivered.get() - deliveries_before, FRAMES);
        assert!(controller.status().is_directional() && leaf.value() != start_value);
        assert_eq!(
            calls, 0,
            "{depth} animation relays allocated {calls} times ({bytes} bytes)"
        );
    }

    // Real subtree registries must have the same steady-state contract as a
    // flat registry. Keep both seats alive: otherwise this prices detached work.
    let root_driver = AnimationRegistryDriver::new();
    let root = root_driver.registry().clone();
    let child = AnimationRegistry::new();
    let grandchild = AnimationRegistry::new();
    let _child_seat = root.attach_child(&child).expect("fresh child registry");
    let _grandchild_seat = child
        .attach_child(&grandchild)
        .expect("fresh grandchild registry");
    let owner = AnimationController::builder(NEVER_ENDING).build_on(Some(&grandchild));
    let controller = owner.controller();
    let delivered = std::rc::Rc::new(Cell::new(0usize));
    let observed = delivered.clone();
    let _listening = controller.listen(std::rc::Rc::new(move || observed.set(observed.get() + 1)));
    let _run = controller.forward().expect("live nested run");
    let mut clock = MotionClock::new();
    let mut now = 0.0;
    for _ in 0..16 {
        root_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        assert!(root.has_running());
        now += FRAME;
    }
    let start_value = controller.value();
    let deliveries_before = delivered.get();
    let before = HeapCounts::now();
    for _ in 0..FRAMES {
        root_driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        black_box(root.has_running());
        now += FRAME;
    }
    let spent = HeapCounts::now().since(before);
    let (calls, bytes) = (spent.allocations, spent.allocated_bytes);
    assert!(root.has_running() && controller.value() > start_value);
    assert_eq!(delivered.get() - deliveries_before, FRAMES);
    eprintln!(
        "nested registry allocation: {FRAMES} frames -- {calls} allocating calls, {bytes} bytes"
    );
    assert_eq!(
        calls, 0,
        "advancing and querying a live nested registry allocated {calls} times ({bytes} bytes)"
    );
}

#[test]
fn eased_animated_values_and_idle_controllers_allocate_nothing_per_frame() {
    let driver = AnimationRegistryDriver::new();
    let animation_registry = driver.registry().clone();

    // 200 idle controllers sharing the same registry as two running curved
    // `AnimatedValue`s (`EASE_IN_OUT` and `ThreePointCubic`).
    let _idle: Vec<_> = (0..200)
        .map(|_| AnimationController::builder(NEVER_ENDING).build_on(Some(&animation_registry)))
        .collect();

    let mut cubic_val = AnimatedValue::builder(
        0.0_f64,
        MotionSpec::default()
            .duration(NEVER_ENDING)
            .curve(curves::EASE_IN_OUT),
    )
    .build_on(Some(&animation_registry))
    .unwrap();
    let mut three_pt_val = AnimatedValue::builder(
        0.0_f64,
        MotionSpec::default()
            .duration(NEVER_ENDING)
            .curve(curves::EASE_IN_OUT_CUBIC_EMPHASIZED),
    )
    .build_on(Some(&animation_registry))
    .unwrap();

    let _r1 = cubic_val.animate_to(100.0).unwrap();
    let _r2 = three_pt_val.animate_to(100.0).unwrap();

    let mut clock = MotionClock::new();
    let mut now = 0.0;
    for _ in 0..8 {
        driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        now += FRAME;
    }

    let before = HeapCounts::now();
    for _ in 0..120 {
        driver.tick_all(&clock.frame(Duration::from_secs_f64(now)));
        black_box((cubic_val.value(), three_pt_val.value()));
        now += FRAME;
    }
    // Muting/unmuting with no pace listeners must also allocate nothing.
    animation_registry.set_muted(true);
    animation_registry.set_muted(false);
    let spent = HeapCounts::now().since(before);
    assert_eq!(
        spent.allocations, 0,
        "120 frames with 200 idle controllers + Cubic/ThreePointCubic AnimatedValues allocated {} times ({} bytes)",
        spent.allocations, spent.allocated_bytes
    );
}

#[test]
fn controller_build_and_active_slot_cycles_avoid_heap_churn() {
    // Settle one-time thread-local / tracing callsite initialization on fresh Linux test threads.
    drop(black_box(
        AnimationController::builder(Duration::from_millis(100)).build(),
    ));

    // 1. Building an unlistened manual AnimationController allocates one shared Rc block
    // (plus one ControllerDiagnostics record when the `diagnostics` feature is enabled).
    let expected_build_allocs = 1 + u64::from(cfg!(feature = "diagnostics"));
    let before = HeapCounts::now();
    let standalone = black_box(AnimationController::builder(Duration::from_millis(100)).build());
    let build_spent = HeapCounts::now().since(before);
    assert_eq!(
        build_spent.allocations, expected_build_allocs,
        "AnimationController::build must allocate a single Rc<ControllerShared> (+ diagnostics when enabled), got {build_spent:?}"
    );
    drop(standalone);

    // 2. Repeated 0 -> 1 -> 0 active_slots transitions reuse ActiveSlots capacity with zero
    // registry allocations (only the 1 completion-future cell per forward/reverse run).
    let driver = AnimationRegistryDriver::new();
    let registry = driver.registry().clone();
    let driven = AnimationController::builder(Duration::from_millis(100)).build_on(Some(&registry));
    let mut clock = MotionClock::new();
    let mut now = Duration::ZERO;

    // Warm up ActiveSlots capacity with one forward + settle + prune cycle.
    let _warm = driven.controller().forward().unwrap();
    driver.tick_all(&clock.frame(now));
    now += Duration::from_millis(150);
    driver.tick_all(&clock.frame(now));
    now += Duration::from_millis(16);
    driver.tick_all(&clock.frame(now));

    let before = HeapCounts::now();
    for cycle in 0..20 {
        let run = if cycle % 2 == 0 {
            driven.controller().reverse().unwrap()
        } else {
            driven.controller().forward().unwrap()
        };
        now += Duration::from_millis(16);
        driver.tick_all(&clock.frame(now));
        now += Duration::from_millis(150);
        driver.tick_all(&clock.frame(now));
        assert!(run.is_complete());
        // Prune the settled controller back to 0 active slots.
        now += Duration::from_millis(16);
        driver.tick_all(&clock.frame(now));
    }
    let spent = HeapCounts::now().since(before);
    // Exactly 1 allocation per run (`CompletionCell` for `AnimationRunFuture`) * 20 runs = 20,
    // with 0 BTreeSet root node churn on 0 -> 1 transitions.
    assert_eq!(
        spent.allocations, 20,
        "20 start/settle/prune cycles must allocate only 1 future cell per run (0 registry churn), got {spent:?}"
    );
}
