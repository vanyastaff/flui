//! What the heap is asked for by owner-routed pointer delivery and by a walk of the focus tree.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Barrier};

use flui_foundation::geometry::Offset;
use flui_foundation::geometry::Point;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{PointerEventExt, PointerKind, make_move_event};
use flui_interaction::focus::{FocusDetachOutcome, FocusManager, FocusNode};
use flui_interaction::pointer::{
    HitTestEntry, HitTestResult, InteractionLane, PointerTarget, RenderId,
};
use flui_platform::input::pointer::{
    DeviceId, PointerEvent, PointerMove, PointerPosition, PointerRole, PointerSample, Pressure,
};
use flui_platform::{EventTime, input::keyboard::Modifiers};

thread_local! {
    /// This thread's allocation count at the last [`reset_allocations`]. The counts are per
    /// thread because the measured code runs on the test's own thread while the harness's
    /// main thread keeps allocating (its bookkeeping for the test it just spawned).
    static MARK: Cell<u64> = const { Cell::new(0) };
}

/// Start counting this thread's allocations from zero.
fn reset_allocations() {
    MARK.set(HeapCounts::now().allocations);
}

/// The allocations this thread made since [`reset_allocations`], a `realloc` counted as one.
fn allocations() -> u64 {
    HeapCounts::now().allocations - MARK.get()
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// What another thread allocates while a measurement runs (the harness's main
/// thread, a sibling test) is not charged to it.
#[test]
fn allocation_count_is_the_measuring_threads_own() {
    let start = Arc::new(Barrier::new(2));
    let done = Arc::new(Barrier::new(2));
    let other = std::thread::spawn({
        let (start, done) = (Arc::clone(&start), Arc::clone(&done));
        move || {
            start.wait();
            drop(std::hint::black_box(vec![0_u8; 64]));
            done.wait();
        }
    });
    reset_allocations();
    start.wait();
    done.wait();
    assert_eq!(
        allocations(),
        0,
        "another thread's allocation is not this thread's"
    );
    other.join().expect("the allocating thread");
}

fn hit_entry(index: usize, target: PointerTarget) -> HitTestEntry {
    HitTestEntry::new(RenderId::new(index + 1)).pointer_target(target)
}

#[test]
fn resolved_route_move_invocation_allocates_no_heap_after_setup() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let deliveries = Rc::new(Cell::new(0));
    let event = make_move_event(Offset::ZERO, PointerKind::Mouse).expect("valid fixture sample");

    lane.enter(|| {
        let targets: Vec<_> = (0..4)
            .map(|_| {
                let deliveries = Rc::clone(&deliveries);
                handle
                    .register_pointer(move |_| deliveries.set(deliveries.get() + 1))
                    .expect("register target")
            })
            .collect();
        let path: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(index, target)| hit_entry(index, target.clone()))
            .collect();
        let route = handle
            .resolve_pointer_route(&path)
            .expect("resolve route")
            .token();

        // Warm borrow machinery before counting the actual common Move
        // invocation. Setup allocations above are expected; the cached route
        // invoke itself should only clone Rc/Weak handles and walk stack values.
        assert!(
            handle
                .invoke_pointer_route(route.clone(), &event)
                .expect("warm invocation")
                .held()
                .is_none()
        );

        reset_allocations();
        assert!(
            handle
                .invoke_pointer_route(route.clone(), &event)
                .expect("measured invocation")
                .held()
                .is_none()
        );
        assert_eq!(
            allocations(),
            0,
            "cached Move route invocation must not allocate after setup"
        );
        assert_eq!(deliveries.get(), 8);

        handle.release_route(route).expect("release route");
    });

    for target_count in [1_usize, 4, 16] {
        for shape in [
            RouteShape::Global,
            RouteShape::Identity,
            RouteShape::Translated,
            RouteShape::NearIdentity,
        ] {
            for history in [false, true] {
                measure_route_shape(target_count, shape, history);
            }
        }
    }
    for stop in [false, true] {
        measure_resampler_delivery(stop);
    }
    resampler_raised_timestamp_keeps_checked_history_policy();
    saturated_resampler_admission_reuses_bounded_history_storage();
    binding_frame_coalescing_moves_bounded_history();
    steady_hover_allocates_nothing();
    empty_hit_test_result_allocates_nothing();
}

/// A contact's moves coalesced into one frame move their history instead of
/// copying it, and keep a bounded tail however many arrive before the frame.
fn binding_frame_coalescing_moves_bounded_history() {
    use flui_interaction::{binding::GestureBinding, ids::InputSurface, pointer::HitTestResult};
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerPress, PointerSource,
    };
    let binding = GestureBinding::new();
    let pointer = PointerSource::new(
        flui_platform::input::pointer::PointerId::new(core::num::NonZeroU64::MIN),
        PointerKind::Touch,
    );
    let buttons = PointerButtons::only(PointerButton::PRIMARY);
    let longest = Rc::new(Cell::new(0));
    let observed = Rc::clone(&longest);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            if let PointerEvent::Move(movement) = event {
                observed.set(observed.get().max(movement.coalesced().len() + 1));
            }
        }));
    let down = PointerEvent::Down(PointerPress::new(
        pointer,
        PointerButton::PRIMARY,
        PointerButtons::NONE,
        route_sample(0, 0.0, 0.0),
    ));
    let moves: Vec<_> = (1..=300_u64)
        .map(|millis| {
            PointerEvent::Move(PointerMove::new(
                pointer,
                buttons,
                route_sample(millis * 1_000_000, millis as f64, 0.0),
            ))
        })
        .collect();
    binding.handle_pointer_event(&down, |_| HitTestResult::new());
    // Warm the coalescer's slot before counting.
    binding.handle_pointer_event(&moves[0], |_| HitTestResult::new());
    binding.flush_pending_moves();
    reset_allocations();
    for movement in &moves[1..] {
        let _ = binding.dispatch_pointer_on(InputSurface::Window, movement, |_| -> HitTestResult {
            panic!("a contact keeps its route")
        });
    }
    let allocations = allocations();
    binding.flush_pending_moves();
    assert!(
        allocations <= 16,
        "folding a stalled frame's moves grows one history, never copies it: {allocations}"
    );
    assert_eq!(
        longest.get(),
        PointerMove::COALESCED_HISTORY_LIMIT + 1,
        "the frame's move keeps the latest bounded history and its own reading"
    );
    binding.handle_lifecycle_pause();
}

/// A mouse resting over the same regions updates its hover without
/// allocating.
fn steady_hover_allocates_nothing() {
    use flui_interaction::events::PointerButtons;
    use flui_interaction::pointer::{
        MouseRegionCallbacks, MouseTracker, MouseTrackerAnnotation, PointerMotionKind,
    };
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let hover = |millis: u64| {
        let PointerEvent::Move(base) =
            make_move_event(Offset::new(5.0, 5.0), PointerKind::Mouse).expect("hover fixture")
        else {
            panic!("move fixture")
        };
        PointerEvent::Move(PointerMove::new(
            base.pointer
                .with_device(DeviceId::try_from(7_u64).expect("device")),
            PointerButtons::NONE,
            route_sample(millis * 1_000_000, 5.0, 5.0),
        ))
    };
    let moves: Vec<_> = (1..=8).map(hover).collect();
    lane.enter(|| {
        let mut path = flui_interaction::pointer::HitTestResult::new();
        for index in 1..=3 {
            let region = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(|_, _| {})),
                    on_exit: Some(Rc::new(|_, _| {})),
                    ..MouseRegionCallbacks::default()
                })
                .expect("region");
            let id = RenderId::new(index);
            path.add(
                HitTestEntry::new(id).mouse_annotation(MouseTrackerAnnotation::new(id, region)),
            );
        }
        tracker.update_with_motion(&moves[0], PointerMotionKind::Hover, &path);
        tracker.update_with_motion(&moves[1], PointerMotionKind::Hover, &path);
        reset_allocations();
        for movement in &moves[2..] {
            tracker.update_with_motion(movement, PointerMotionKind::Hover, &path);
        }
        assert_eq!(
            allocations(),
            0,
            "an unchanged hover keeps its regions and collections"
        );
    });
}

fn empty_hit_test_result_allocates_nothing() {
    reset_allocations();
    let result = flui_interaction::pointer::HitTestResult::new();
    assert!(result.is_empty());
    drop(result);
    assert_eq!(allocations(), 0, "an empty hit test result owns no storage");
}

fn resampler_packets(down_time: u64) -> [PointerEvent; 3] {
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerPress, PointerRelease, PointerSource,
    };
    let pointer = PointerSource::new(
        flui_platform::input::pointer::PointerId::new(core::num::NonZeroU64::MIN),
        PointerKind::Mouse,
    )
    .with_device(DeviceId::try_from(7_u64).expect("source device"))
    .with_role(PointerRole::Additional);
    let buttons = PointerButtons::only(PointerButton::PRIMARY);
    [
        PointerEvent::Down(PointerPress::new(
            pointer,
            PointerButton::PRIMARY,
            buttons,
            route_sample(down_time, 0.0, 0.0),
        )),
        PointerEvent::Move(
            PointerMove::new(pointer, buttons, route_sample(3_000_000, 30.0, 50.0))
                .with_modifiers(Modifiers::SHIFT)
                .with_coalesced(vec![
                    route_sample(1_000_000, 10.0, 20.0),
                    route_sample(2_000_000, 20.0, 30.0),
                ])
                .with_predicted(vec![route_sample(4_000_000, 40.0, 60.0)]),
        ),
        PointerEvent::Up(PointerRelease::new(
            pointer,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            route_sample(down_time.max(5_000_000), 30.0, 50.0),
        )),
    ]
}

fn measure_resampler_delivery(stop: bool) {
    use flui_interaction::pointer::PointerEventResampler;
    use web_time::{Duration, Instant};
    let packets = resampler_packets(0);
    let resampler = PointerEventResampler::new(packets[0].pointer_id().expect("contact identity"));
    let base = Instant::now();
    for (packet, millis) in packets.iter().zip([0, 3, 5]) {
        resampler.add_event_at(packet.clone(), base + Duration::from_millis(millis));
    }
    let mut deliveries = 0;
    let mut consume = |packet| {
        assert_eq!(
            packet, packets[deliveries],
            "owned delivery preserves every source field"
        );
        deliveries += 1;
    };
    reset_allocations();
    if stop {
        resampler.stop(&mut consume);
    } else {
        resampler.sample(
            base + Duration::from_millis(3),
            base + Duration::from_millis(4),
            &mut consume,
        );
    }
    let allocations = allocations();
    assert_eq!(
        allocations, 0,
        "unchanged-time measured history delivery reuses owned storage: stop={stop}"
    );
    if !stop {
        resampler.stop(&mut consume);
    }
    assert_eq!(
        deliveries, 3,
        "the complete accepted sequence remains deliverable"
    );
    assert!(!resampler.has_pending_events());
}

fn resampler_raised_timestamp_keeps_checked_history_policy() {
    use flui_interaction::pointer::PointerEventResampler;
    use web_time::{Duration, Instant};
    let mut packets = resampler_packets(10_000_000);
    let resampler = PointerEventResampler::new(packets[0].pointer_id().expect("contact identity"));
    let base = Instant::now();
    for (packet, millis) in packets.iter().zip([0, 1, 2]) {
        resampler.add_event_at(packet.clone(), base + Duration::from_millis(millis));
    }
    let PointerEvent::Move(movement) = &packets[1] else {
        panic!("Move fixture")
    };
    let mut current = *movement.current();
    current.time = EventTime::from_nanos(10_000_000);
    packets[1] = PointerEvent::Move(
        PointerMove::new(movement.pointer, movement.buttons, current)
            .with_modifiers(movement.modifiers)
            .with_coalesced(movement.coalesced().to_vec()),
    );
    let mut deliveries = 0;
    resampler.stop(|packet| {
        assert_eq!(
            packet, packets[deliveries],
            "raised time revalidates predictions while preserving measured history"
        );
        deliveries += 1;
    });
    assert_eq!(deliveries, 3);
}

fn saturated_resampler_admission_reuses_bounded_history_storage() {
    use flui_interaction::pointer::PointerEventResampler;
    use flui_platform::input::pointer::{PointerButton, PointerButtons, PointerRelease};
    use web_time::{Duration, Instant};
    let [down, PointerEvent::Move(base_move), _] = resampler_packets(0) else {
        panic!("measured Move fixture")
    };
    let pointer = base_move.pointer;
    let buttons = base_move.buttons;
    let movement = |millis: u64| {
        PointerEvent::Move(
            PointerMove::new(
                pointer,
                buttons,
                route_sample(millis * 1_000_000, millis as f64, 50.0),
            )
            .with_modifiers(Modifiers::SHIFT)
            .with_predicted(vec![route_sample(
                (millis + 1) * 1_000_000,
                (millis + 1) as f64,
                50.0,
            )]),
        )
    };
    let resampler = PointerEventResampler::new(pointer.id);
    let base = Instant::now();
    resampler.add_event_at(down.clone(), base);
    for millis in 1..=300 {
        resampler.add_event_at(movement(millis), base + Duration::from_millis(millis));
    }
    let last = movement(301);
    reset_allocations();
    resampler.add_event_at(last, base + Duration::from_millis(301));
    let allocations = allocations();
    // The queue retires the older packet, so its checked history storage can
    // transfer to the newer packet. At most one growth allocation is needed.
    assert!(
        allocations <= 1,
        "saturated admission transfers existing history storage: {allocations}"
    );
    let up = PointerEvent::Up(PointerRelease::new(
        pointer,
        PointerButton::PRIMARY,
        PointerButtons::NONE,
        route_sample(302_000_000, 301.0, 50.0),
    ));
    resampler.add_event_at(up.clone(), base + Duration::from_millis(302));
    let (mut downs, mut moves, mut readings, mut ups) = (0, 0, 0, 0);
    let mut previous = 0;
    resampler.stop(|event| match event {
        PointerEvent::Down(_) => {
            assert_eq!(event, down);
            downs += 1;
        }
        PointerEvent::Move(movement) => {
            assert_eq!(movement.pointer, pointer);
            assert_eq!(movement.buttons, buttons);
            assert_eq!(movement.modifiers, Modifiers::SHIFT);
            for sample in movement
                .coalesced()
                .iter()
                .chain(std::iter::once(movement.current()))
            {
                let millis = sample.time.as_nanos() / 1_000_000;
                assert!(
                    millis > previous,
                    "retained measured readings stay chronological"
                );
                assert_eq!(
                    *sample,
                    route_sample(millis * 1_000_000, millis as f64, 50.0)
                );
                previous = millis;
                readings += 1;
            }
            let millis = movement.current().time.as_nanos() / 1_000_000;
            assert_eq!(
                movement.predicted(),
                &[route_sample(
                    (millis + 1) * 1_000_000,
                    (millis + 1) as f64,
                    50.0
                )]
            );
            moves += 1;
        }
        PointerEvent::Up(_) => {
            assert_eq!(event, up);
            ups += 1;
        }
        _ => panic!("unexpected accepted sequence event"),
    });
    assert_eq!((downs, moves, readings, ups), (1, 99, 199, 1));
    assert_eq!(previous, 301, "latest accepted reading remains deliverable");
}

fn route_sample(time: u64, x: f64, y: f64) -> PointerSample {
    PointerSample::new(
        EventTime::from_nanos(time),
        PointerPosition::try_new(Point::new(x, y)).expect("finite fixture sample"),
    )
    .with_pressure(Pressure::try_new(0.65).expect("valid fixture pressure"))
}

#[derive(Clone, Copy, Debug)]
enum RouteShape {
    Global,
    Identity,
    Translated,
    NearIdentity,
}

fn measure_route_shape(target_count: usize, shape: RouteShape, history: bool) {
    let translated = matches!(shape, RouteShape::Translated | RouteShape::NearIdentity);
    let (dx, dy) = match shape {
        RouteShape::Translated => (10.0, 20.0),
        RouteShape::NearIdentity => (0.000_001, -0.000_002),
        RouteShape::Global | RouteShape::Identity => (0.0, 0.0),
    };
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let deliveries = Rc::new(Cell::new(0));
    let PointerEvent::Move(base) =
        make_move_event(Offset::new(30.0, 50.0), PointerKind::Mouse).expect("valid fixture sample")
    else {
        panic!("move fixture")
    };
    let mut movement = PointerMove::new(
        base.pointer
            .with_device(DeviceId::try_from(7_u64).expect("source device"))
            .with_role(PointerRole::Additional),
        base.buttons,
        route_sample(3_000_000, 30.0, 50.0),
    )
    .with_modifiers(Modifiers::SHIFT);
    if history {
        movement = movement
            .with_coalesced(vec![
                route_sample(1_000_000, 10.0, 20.0),
                route_sample(2_000_000, 20.0, 30.0),
            ])
            .with_predicted(vec![route_sample(4_000_000, 40.0, 60.0)]);
    }
    let event = PointerEvent::Move(movement);
    lane.enter(|| {
        let targets: Vec<_> = (0..target_count).map(|_| {
            let deliveries = Rc::clone(&deliveries);
            handle.register_pointer(move |dispatch| {
                let PointerEvent::Move(local) = dispatch.local else { panic!("local Move") };
                let PointerEvent::Move(global) = dispatch.global else { panic!("global Move") };
                assert_eq!(local.pointer, global.pointer);
                assert_eq!(local.buttons, global.buttons);
                assert_eq!(local.modifiers, global.modifiers);
                for (local, global) in std::iter::once((local.current(), global.current()))
                    .chain(local.coalesced().iter().zip(global.coalesced()))
                    .chain(local.predicted().iter().zip(global.predicted()))
                {
                    let mut original = *local;
                    original.position = global.position;
                    assert_eq!(original, *global, "localization preserves every source sample field except position");
                }
                assert_eq!(global.current().position.get(), Point::new(30.0, 50.0));
                assert_eq!(local.current().position.get(), Point::new(30.0 - dx, 50.0 - dy));
                assert_eq!(local.current().time.as_nanos(), 3_000_000);
                assert_eq!(local.coalesced().len(), if history { 2 } else { 0 });
                assert_eq!(local.predicted().len(), usize::from(history));
                if history {
                    for (sample, (time, point)) in local.coalesced().iter().zip([
                        (1_000_000, Point::new(10.0 - dx, 20.0 - dy)),
                        (2_000_000, Point::new(20.0 - dx, 30.0 - dy)),
                    ]) {
                        assert_eq!(sample.time.as_nanos(), time);
                        assert_eq!(sample.position.get(), point);
                    }
                    assert_eq!(local.predicted()[0].time.as_nanos(), 4_000_000);
                    assert_eq!(local.predicted()[0].position.get(), Point::new(40.0 - dx, 60.0 - dy));
                    assert_eq!(global.coalesced()[0].position.get(), Point::new(10.0, 20.0));
                    assert_eq!(global.coalesced()[1].position.get(), Point::new(20.0, 30.0));
                    assert_eq!(global.predicted()[0].position.get(), Point::new(40.0, 60.0));
                }
                deliveries.set(deliveries.get() + 1);
            }).expect("register target")
        }).collect();
        let mut path: Vec<_> = targets.iter().enumerate()
            .map(|(index, target)| hit_entry(index, target.clone())).collect();
        if !matches!(shape, RouteShape::Global) {
            let mut result = flui_interaction::pointer::HitTestResult::new();
            if translated {
                result.with_paint_offset(Offset::new(dx, dy), |result| {
                    for entry in path.drain(..) { result.add(entry); }
                }).expect("finite offset");
            } else {
                // The real hit-test producer installs the root's composed
                // identity rather than leaving these entries untransformed.
                for entry in path.drain(..) { result.add(entry); }
            }
            path = result.path().to_vec();
        }
        let route = handle.resolve_pointer_route(&path).expect("resolve route").token();
        assert!(handle.invoke_pointer_route(route.clone(), &event).expect("warm invocation").held().is_none());
        reset_allocations();
        let result = handle.invoke_pointer_route(route.clone(), &event).expect("measured invocation");
        let allocations = allocations();
        assert!(result.held().is_none());
        assert_eq!(deliveries.get(), target_count * 2);
        // The warm delivery localized the histories into the route's own
        // buffers, which this one, and every entry of it, reuses.
        assert_eq!(allocations, 0, "a cached Move route allocates nothing after setup: shape={shape:?}, targets={target_count}, history={history}");
        println!("cached Move: targets={target_count}, shape={shape:?}, history={history}, allocations={allocations}");
        handle.release_route(route).expect("release route");
    });
}

/// A member with no behavior: the arena's own decisions are what is measured.
struct QuietMember;

impl flui_interaction::gesture::GestureArenaMember for QuietMember {
    fn accept_gesture(&self, _: flui_interaction::gesture::GestureContest) {}
    fn reject_gesture(&self, _: flui_interaction::gesture::GestureContest) {}
}

#[test]
fn arena_decisions_allocate_nothing_for_observation_without_observers() {
    use flui_interaction::{
        gesture::{GestureArena, GestureDisposition},
        ids::PointerId,
    };

    let arena = GestureArena::new();
    let pointer = PointerId::try_from(1_u64).expect("nonzero pointer id");
    // Four members: the most the arena holds inline, and as many joins as a
    // fresh queue would hold before the close and the verdicts outgrew it.
    let members: [Rc<QuietMember>; 4] = std::array::from_fn(|_| Rc::new(QuietMember));
    let entries = members.each_ref().map(|member| arena.add(pointer, member));
    let entry = &entries[0];

    // Close, claim, win and reject: every decision an observer would hear.
    reset_allocations();
    arena.close(pointer);
    entry.resolve(GestureDisposition::Accepted);
    assert_eq!(
        allocations(),
        0,
        "with no observer registered the arena records nothing"
    );
}

/// The record of a contact's regions is built at its down; a move of the contact reads one
/// latch of it and allocates nothing more than the same move with no region mounted.
#[test]
fn a_move_allocates_nothing_for_the_regions_of_its_contact() {
    use flui_interaction::{
        binding::GestureBinding, pointer::HitTestResult, testing::ScriptedTapRegion,
    };
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerPress, PointerSource,
    };
    let measure = |regions: usize| {
        let binding = GestureBinding::new();
        let mounted: Vec<_> = (0..regions)
            .map(|index| {
                let region = ScriptedTapRegion::register(binding.tap_regions());
                region.set_consumes_outside(index == 0);
                region
            })
            .collect();
        let mut route = HitTestResult::new();
        if let Some(region) = mounted.last() {
            route.add(region.entry(RenderId::new(1)));
        }
        let pointer = PointerSource::new(
            flui_platform::input::pointer::PointerId::new(core::num::NonZeroU64::MIN),
            PointerKind::Touch,
        );
        let buttons = PointerButtons::only(PointerButton::PRIMARY);
        let moved = |millis: u64| {
            PointerEvent::Move(PointerMove::new(
                pointer,
                buttons,
                route_sample(millis * 1_000_000, millis as f64 * 40.0, 0.0),
            ))
        };
        binding.handle_pointer_event(
            &PointerEvent::Down(PointerPress::new(
                pointer,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                route_sample(0, 0.0, 0.0),
            )),
            |_| route.clone(),
        );
        // Warm the coalescer and latch the slop before counting.
        binding.handle_pointer_event(&moved(1), |_| HitTestResult::new());
        binding.flush_pending_moves();
        reset_allocations();
        binding.handle_pointer_event(&moved(2), |_| HitTestResult::new());
        binding.flush_pending_moves();
        let counted = allocations();
        if let Some(region) = mounted.first() {
            assert_eq!(region.phases().len(), 1, "the region heard the down only");
        }
        binding.handle_lifecycle_pause();
        counted
    };
    let bare = measure(0);
    for regions in [1, 8] {
        assert_eq!(
            measure(regions),
            bare,
            "a move of a contact {regions} regions listed allocates as one with none"
        );
    }
}

#[test]
fn pointer_router_add_route_and_dispatch_avoid_identity_allocations() {
    use flui_interaction::pointer::PointerRouter;

    let router = PointerRouter::new();
    let event = make_move_event(Offset::ZERO, PointerKind::Mouse).expect("move event");
    let pointer = event.pointer_id().expect("pointer id");
    let handler: flui_interaction::pointer::PointerRouteHandler = Rc::new(|_| {});

    // Warm the router's internal per-pointer and global handler buffers, then remove the
    // temporary entries so vector capacity remains warm without active handlers.
    for _ in 0..4 {
        router.add_route(pointer, Rc::clone(&handler));
        router.add_global_handler(Rc::clone(&handler));
    }
    router.remove_route(pointer, &handler);
    assert!(router.remove_global_handler(&handler));
    // Re-seed one per-pointer entry so the FxHashMap bucket and inner Vec stay allocated,
    // plus three more to warm the inner Vec capacity to 4, then remove the three extras.
    let anchor: flui_interaction::pointer::PointerRouteHandler = Rc::new(|_| {});
    router.add_route(pointer, Rc::clone(&anchor));
    for _ in 0..3 {
        router.add_route(pointer, Rc::clone(&handler));
    }
    router.remove_route(pointer, &handler);

    reset_allocations();
    for _ in 0..3 {
        router.add_route(pointer, Rc::clone(&handler));
    }
    for _ in 0..4 {
        router.add_global_handler(Rc::clone(&handler));
    }
    router.route(&event);
    assert_eq!(
        allocations(),
        0,
        "registering into warm capacity and dispatching <=4 per-pointer and global handlers must allocate 0 heap blocks"
    );

    // A re-entrant `clear()` during dispatch must invalidate the `removals` fast path so
    // remaining snapshotted handlers do not fire after `clear()`.
    let clear_router = Rc::new(PointerRouter::new());
    let calls = Rc::new(Cell::new(0_usize));
    let router_in_first = Rc::clone(&clear_router);
    let calls_in_first = Rc::clone(&calls);
    clear_router.add_global_handler(Rc::new(move |_| {
        calls_in_first.set(calls_in_first.get() + 1);
        router_in_first.clear();
    }));
    let calls_in_second = Rc::clone(&calls);
    clear_router.add_global_handler(Rc::new(move |_| {
        calls_in_second.set(calls_in_second.get() + 100);
    }));
    clear_router.route(&event);
    assert_eq!(
        calls.get(),
        1,
        "re-entrant PointerRouter::clear must stop later snapshotted handlers from firing"
    );
}

#[test]
fn focus_move_and_global_key_dispatch_allocate_no_heap() {
    use flui_interaction::focus::{FocusManager, FocusNode, FocusScopeNode, KeyEventResult};
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyState, NamedKey};

    let manager = FocusManager::new();
    let scope_a = FocusScopeNode::new();
    let scope_b = FocusScopeNode::new();
    manager
        .root_scope()
        .attach_node(scope_a.as_focus_node())
        .expect("scope a");
    scope_a
        .attach_node(scope_b.as_focus_node())
        .expect("scope b");

    let first = FocusNode::new();
    let second = FocusNode::new();
    scope_b.attach_node(&first).expect("first");
    scope_b.attach_node(&second).expect("second");

    for _ in 0..4 {
        manager.add_global_key_handler(Rc::new(|_| KeyEventResult::Ignored));
    }
    let key = KeyEvent::new(
        KeyState::Up,
        Key::Named(NamedKey::F1),
        Code::F1,
        EventTime::from_nanos(1),
    );

    // Warm focus move and key dispatch once.
    let _ = first.request_focus();
    let _ = second.request_focus();
    let _ = manager.dispatch_key_event(&key);

    reset_allocations();
    let _ = first.request_focus();
    let _ = second.request_focus();
    let _ = manager.dispatch_key_event(&key);
    assert_eq!(
        allocations(),
        0,
        "focus transitions at depth <= 16 and key dispatch with <= 8 global handlers must allocate 0 heap blocks"
    );
}

#[test]
fn directional_focus_step_avoids_cloning_candidates_outside_stopped_scope() {
    use flui_foundation::geometry::Rect;
    use flui_interaction::focus::{
        FocusDirection, FocusManager, FocusNode, FocusScopeNode, TraversalEdgeBehavior,
    };

    let manager = FocusManager::new();
    let local_scope = FocusScopeNode::new();
    local_scope.set_traversal_edge_behavior(TraversalEdgeBehavior::Stop);
    manager
        .root_scope()
        .attach_node(local_scope.as_focus_node())
        .expect("local scope");

    let left = FocusNode::new();
    left.set_rect(Rect::from_ltwh(0.0, 0.0, 20.0, 20.0));
    let right = FocusNode::new();
    right.set_rect(Rect::from_ltwh(40.0, 0.0, 20.0, 20.0));
    local_scope.attach_node(&left).expect("left");
    local_scope.attach_node(&right).expect("right");

    // Mount 500 unrelated focus nodes under a sibling scope. A stopped local scope must never
    // materialize or scan those 500 nodes into `Vec<SpatialCandidate>`.
    let other_scope = FocusScopeNode::new();
    manager
        .root_scope()
        .attach_node(other_scope.as_focus_node())
        .expect("other scope");
    let mut outside = Vec::with_capacity(500);
    for idx in 0..500 {
        let node = FocusNode::new();
        node.set_rect(Rect::from_ltwh(
            100.0 + f64::from(idx) * 10.0,
            0.0,
            8.0,
            8.0,
        ));
        other_scope.attach_node(&node).expect("outside");
        outside.push(node);
    }

    let _ = left.request_focus();
    let (_, stepped) = HeapCounts::during(|| manager.focus_in_direction(FocusDirection::Right));
    assert!(stepped);
    assert!(right.has_primary_focus());

    // Measure bytes allocated during a directional step inside the 2-node stopped scope: collecting
    // 502 `SpatialCandidate`s would allocate >= 16_000 bytes on 64-bit targets, whereas scoping to
    // reachable boundaries allocates < 512 bytes.
    let _ = left.request_focus();
    let (counts, stepped_again) =
        HeapCounts::during(|| manager.focus_in_direction(FocusDirection::Right));
    assert!(stepped_again);
    assert!(
        counts.allocated_bytes < 1024,
        "directional_step inside a 2-node stopped scope must not collect 500 outside nodes: {counts:?}"
    );
    assert_eq!(outside.len(), 500);
}

/// Walks a path of 48 nested nodes, as deep as a dashboard's row, into `result`.
fn descend(result: &mut HitTestResult, left: usize) {
    if left == 0 {
        return;
    }
    result
        .with_paint_offset(Offset::new(1.0, 2.0), |result| {
            descend(result, left - 1);
            result.add(HitTestEntry::new(RenderId::new(left)));
        })
        .expect("a finite offset is entered");
}

#[test]
fn a_dropped_hit_path_lends_its_storage_to_the_next_two() {
    let binding = GestureBinding::new();
    let walk_twice = || {
        // A queued hover move and the refresh of the frame that delivers it.
        let mut queued = binding.hit_paths().path();
        descend(&mut queued, 48);
        let mut refresh = queued.sibling();
        descend(&mut refresh, 48);
        (queued, refresh)
    };
    drop(walk_twice());

    reset_allocations();
    let (queued, refresh) = walk_twice();
    assert_eq!(allocations(), 0, "both walks fill kept storage");
    assert_eq!((queued.len(), refresh.len()), (48, 48));
    let deepest = queued.path()[0]
        .transform()
        .expect("add sets the transform");
    assert_eq!(
        deepest.transform_point(48.0, 96.0),
        (0.0, 0.0),
        "nothing of the former walk's transforms is left"
    );
}

#[test]
fn a_burst_of_hit_paths_keeps_the_storage_of_three() {
    let binding = GestureBinding::new();
    let burst = || {
        std::array::from_fn::<_, 5, _>(|_| {
            let mut result = binding.hit_paths().path();
            descend(&mut result, 48);
            result
        })
    };
    let before = HeapCounts::now().live_bytes;
    let one = burst().map(|result| {
        let held = HeapCounts::now().live_bytes;
        drop(result);
        held - HeapCounts::now().live_bytes
    });
    assert_eq!(
        one.map(|freed| freed > 0),
        [false, false, false, true, true]
    );
    assert!(HeapCounts::now().live_bytes > before, "three are kept");
}
#[test]
fn a_hit_path_of_unusual_depth_does_not_keep_its_memory() {
    let binding = GestureBinding::new();
    let mut deep = binding.hit_paths().path();
    for index in 0..1_000 {
        deep.add(HitTestEntry::new(RenderId::new(index + 1)));
    }
    let held = HeapCounts::now().live_bytes;
    drop(deep);
    let min_freed =
        u64::try_from(1_000 * std::mem::size_of::<HitTestEntry>()).expect("entry bytes fit u64");
    assert!(
        held - HeapCounts::now().live_bytes >= min_freed,
        "the storage of a thousand entries is freed"
    );
}

/// The children of a node are listed without a block up to four of them, in the order they were
/// attached, and as they stood when they were asked for.
#[test]
fn the_children_of_a_focus_node_are_listed_in_place() {
    for (count, blocks) in [(0, 0), (1, 0), (4, 0), (5, 1)] {
        let manager = FocusManager::new();
        let parent = FocusNode::with_debug_label("parent");
        let _held = manager.root_scope().attach_node(&parent).expect("attach");
        let children: Vec<_> = (0..count)
            .map(|_| FocusNode::with_debug_label("child"))
            .collect();
        let attached: Vec<_> = children
            .iter()
            .map(|child| parent.attach_node(child).expect("attach"))
            .collect();
        reset_allocations();
        let listed = parent.children();
        assert_eq!(allocations(), blocks, "{count} children");
        assert_eq!(listed.len(), count);
        for child in attached {
            assert_eq!(child.detach(), FocusDetachOutcome::Detached);
        }
        assert_eq!(parent.children().len(), 0);
        let listed: Vec<_> = listed.map(|child| child.id()).collect();
        let expected: Vec<_> = children.iter().map(|child| child.id()).collect();
        assert_eq!(listed, expected);
    }
}

/// A frame that moved tests the pointer's place again: with nothing new under it the tracker asks
/// for no block, and neither does a mark that is a constant.
#[test]
fn a_refresh_of_an_unmoved_pointer_allocates_nothing() {
    use flui_interaction::pointer::{
        HitMetadata, MouseTracker, PointerMotionKind, TapRegionScopeMark,
    };

    let lane = InteractionLane::try_new().expect("lane");
    let tracker = MouseTracker::new();
    let mut event = make_move_event(Offset::ZERO, PointerKind::Mouse).expect("valid sample");
    if let PointerEvent::Move(update) = &mut event {
        update.buttons = flui_platform::input::pointer::PointerButtons::NONE;
    }
    let tested = Cell::new(0);
    lane.enter(|| {
        tracker.update_with_motion(&event, PointerMotionKind::Hover, &HitTestResult::new());
        let refresh = || {
            tracker.refresh_devices(None, |_, _, _| {
                let mark = HitMetadata::constant(&TapRegionScopeMark);
                assert!(mark.downcast_ref::<TapRegionScopeMark>().is_some());
                tested.set(tested.get() + 1);
                HitTestResult::new()
            });
        };
        refresh();
        reset_allocations();
        refresh();
        assert_eq!(allocations(), 0);
    });
    assert_eq!(tested.get(), 2, "each refresh tested the pointer's place");
}

/// A clone and the same constant are one value; another type, another constant and another
/// value of the same type are not.
#[test]
fn metadata_is_one_value_with_its_clones() {
    use flui_interaction::pointer::HitMetadata;

    #[derive(Clone, Copy)]
    struct First;
    struct Second;
    static LEFT: u8 = 1;
    static RIGHT: u8 = 1;

    let shared = HitMetadata::new(7_u8);
    assert!(shared.ptr_eq(&shared.clone()));
    assert!(!shared.ptr_eq(&HitMetadata::new(7_u8)));
    assert_eq!(shared.downcast_ref::<u8>(), Some(&7));
    let constant = HitMetadata::constant(&LEFT);
    assert!(constant.ptr_eq(&HitMetadata::constant(&LEFT)));
    assert!(!constant.ptr_eq(&HitMetadata::constant(&RIGHT)));
    assert!(!HitMetadata::constant(&First).ptr_eq(&HitMetadata::constant(&Second)));
}

#[test]
fn ephemeral_hit_test_dispatch_allocates_no_heap_after_setup() {
    use flui_interaction::pointer::HitTestResult;

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let deliveries = Rc::new(Cell::new(0_u32));
    let event = make_move_event(Offset::ZERO, PointerKind::Mouse).expect("valid sample");

    lane.enter(|| {
        let mut result = HitTestResult::new();
        for index in 0..4 {
            let deliveries = Rc::clone(&deliveries);
            let target = handle
                .register_pointer(move |_| deliveries.set(deliveries.get() + 1))
                .expect("register target");
            result.add(HitTestEntry::new(RenderId::new(index + 1)).pointer_target(target));
        }

        // Warm once.
        result.dispatch(&event);
        assert_eq!(deliveries.get(), 4);

        reset_allocations();
        result.dispatch(&event);
        assert_eq!(
            allocations(),
            0,
            "ephemeral HitTestResult::dispatch with <= 8 pointer targets must allocate 0 heap blocks"
        );
        assert_eq!(deliveries.get(), 8);
    });
}

#[test]
fn hover_interleaved_flush_allocates_no_heap_after_setup() {
    use flui_interaction::binding::GestureBinding;
    use flui_interaction::ids::RegionId;
    use flui_interaction::pointer::{HitTestResult, MouseRegionCallbacks, MouseTrackerAnnotation};

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let pointer_hits = Rc::new(Cell::new(0_u32));
    let hover_hits = Rc::new(Cell::new(0_u32));

    let mut path = HitTestResult::new();
    lane.enter(|| {
        let p_cb = Rc::clone(&pointer_hits);
        let p_target = handle
            .register_pointer(move |_| p_cb.set(p_cb.get() + 1))
            .expect("pointer target");
        let h_cb = Rc::clone(&hover_hits);
        let m_target = handle
            .register_mouse_region(MouseRegionCallbacks {
                on_hover: Some(Rc::new(move |_, _| h_cb.set(h_cb.get() + 1))),
                ..MouseRegionCallbacks::default()
            })
            .expect("mouse target");
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(p_target));
        path.add(
            HitTestEntry::new(RenderId::new(2))
                .mouse_annotation(MouseTrackerAnnotation::new(RegionId::new(1), m_target)),
        );
    });

    let mut hover = make_move_event(Offset::new(10.0, 10.0), PointerKind::Mouse).expect("sample");
    if let PointerEvent::Move(update) = &mut hover {
        update.buttons = flui_platform::input::pointer::PointerButtons::NONE;
    }

    lane.enter(|| {
        // Warm once (also enters the mouse region and warms MoveCoalescer map).
        binding.handle_pointer_event(&hover, |_| path.clone());
        binding.flush_pending_moves();
        assert_eq!(pointer_hits.get(), 1);
        assert_eq!(hover_hits.get(), 1);

        // Queue a second hover move and measure ONLY flush_pending_moves (which runs
        // dispatch_hover_interleaved).
        binding.handle_pointer_event(&hover, |_| path.clone());
        reset_allocations();
        binding.flush_pending_moves();
        assert_eq!(
            allocations(),
            0,
            "dispatch_hover_interleaved via flush_pending_moves with <= 8 targets must allocate 0 heap blocks"
        );
        assert_eq!(pointer_hits.get(), 2);
        assert_eq!(hover_hits.get(), 2);
    });
}

#[test]
fn resampler_steady_enqueue_and_sample_allocates_no_heap() {
    use flui_interaction::pointer::PointerEventResampler;
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerPress, PointerSource,
    };
    use web_time::{Duration, Instant};

    let pointer = PointerSource::new(
        flui_platform::input::pointer::PointerId::new(core::num::NonZeroU64::MIN),
        PointerKind::Mouse,
    )
    .with_device(DeviceId::try_from(9_u64).expect("device"));
    let buttons = PointerButtons::only(PointerButton::PRIMARY);
    let resampler = PointerEventResampler::new(pointer.id);
    let base = Instant::now();

    let down = PointerEvent::Down(PointerPress::new(
        pointer,
        PointerButton::PRIMARY,
        buttons,
        route_sample(0, 0.0, 0.0),
    ));
    let mv = |ms: u64| {
        PointerEvent::Move(PointerMove::new(
            pointer,
            buttons,
            route_sample(ms * 1_000_000, ms as f64, 0.0),
        ))
    };

    // Warm queue and output pool.
    resampler.add_event_at(down, base);
    resampler.add_event_at(mv(1), base + Duration::from_millis(1));
    resampler.add_event_at(mv(2), base + Duration::from_millis(2));
    resampler.sample(
        base + Duration::from_millis(2),
        base + Duration::from_millis(4),
        |_| {},
    );

    let batch: Vec<_> = (3..=10).map(mv).collect();
    let mut delivered = 0_usize;
    reset_allocations();
    for (idx, packet) in batch.into_iter().enumerate() {
        let ms = (idx as u64) + 3;
        resampler.add_event_at(packet, base + Duration::from_millis(ms));
        resampler.sample(
            base + Duration::from_millis(ms),
            base + Duration::from_millis(ms + 2),
            |_| delivered += 1,
        );
    }
    assert_eq!(
        allocations(),
        0,
        "steady-state resampler enqueue and sample must not allocate after warm-up"
    );
    assert!(delivered > 0);
}

#[test]
fn move_coalescer_in_place_coalesce_and_queued_state_consistency() {
    use flui_interaction::binding::GestureBinding;
    use flui_interaction::pointer::HitTestResult;
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerPress, PointerSource,
    };

    let binding = GestureBinding::new();
    let pointer = PointerSource::new(
        flui_platform::input::pointer::PointerId::new(core::num::NonZeroU64::MIN),
        PointerKind::Mouse,
    )
    .with_device(DeviceId::try_from(11_u64).expect("device"));
    let buttons = PointerButtons::only(PointerButton::PRIMARY);
    let delivered = Rc::new(Cell::new(0_usize));
    let delivered_cb = Rc::clone(&delivered);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            if matches!(event, PointerEvent::Move(_)) {
                delivered_cb.set(delivered_cb.get() + 1);
            }
        }));

    let down = PointerEvent::Down(PointerPress::new(
        pointer,
        PointerButton::PRIMARY,
        buttons,
        route_sample(0, 0.0, 0.0),
    ));
    binding.handle_pointer_event(&down, |_| HitTestResult::new());
    assert!(!binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 0);

    // Two matching contact moves coalesce in-place into a single queued slot.
    let m1 = PointerEvent::Move(PointerMove::new(
        pointer,
        buttons,
        route_sample(1_000_000, 1.0, 0.0),
    ));
    let m2 = PointerEvent::Move(PointerMove::new(
        pointer,
        buttons,
        route_sample(2_000_000, 2.0, 0.0),
    ));
    binding.handle_pointer_event(&m1, |_| HitTestResult::new());
    assert!(binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 1);
    binding.handle_pointer_event(&m2, |_| HitTestResult::new());
    assert!(binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 1);
    assert_eq!(delivered.get(), 0);

    // Flushing clears queued state and delivers the coalesced move.
    binding.flush_pending_moves();
    assert!(!binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 0);
    assert_eq!(delivered.get(), 1);

    // Pausing clears any queued move cleanly.
    let m4 = PointerEvent::Move(PointerMove::new(
        pointer,
        buttons,
        route_sample(3_000_000, 3.0, 0.0),
    ));
    binding.handle_pointer_event(&m4, |_| HitTestResult::new());
    assert!(binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 1);
    binding.handle_lifecycle_pause();
    assert!(!binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 0);

    // PointerSource mismatch on queued hover moves (different device on the
    // same pointer id) dispatches the prior hover move immediately and keeps
    // the newer hover move queued.
    let h1 = PointerEvent::Move(PointerMove::new(
        pointer,
        PointerButtons::NONE,
        route_sample(4_000_000, 4.0, 0.0),
    ));
    let other_device = pointer.with_device(DeviceId::try_from(12_u64).expect("device"));
    let h2 = PointerEvent::Move(PointerMove::new(
        other_device,
        PointerButtons::NONE,
        route_sample(5_000_000, 5.0, 0.0),
    ));
    binding.handle_pointer_event(&h1, |_| HitTestResult::new());
    assert!(binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 1);
    binding.handle_pointer_event(&h2, |_| HitTestResult::new());
    assert_eq!(delivered.get(), 2);
    assert!(binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 1);
    binding.flush_pending_moves();
    assert!(!binding.has_pending_motion());
    assert_eq!(binding.pending_move_count(), 0);
    assert_eq!(delivered.get(), 3);
}
