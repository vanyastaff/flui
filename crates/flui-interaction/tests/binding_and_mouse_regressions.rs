//! Regression tests for pointer routing, touchpad swipes, hover freeze,
//! scroll-fed resampling, resampler monotonicity, and dispatched sequence scoping.

use std::cell::{Cell, RefCell};
use std::num::{NonZeroU8, NonZeroU64};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{InputSequenceId, ManualClock};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{
    Cursor, CursorIcon, PointerButton, PointerCancel, PointerEvent, PointerKind, PointerMove,
    PointerSample, make_down_event_for_id, make_down_event_for_id_with_button,
    make_move_event_for_id, make_scroll_event, make_up_event_for_id,
};
use flui_interaction::gesture::{
    DragAxis, DragGestureRecognizer, GestureArenaMember, GestureContest, RecognizerSet,
};
use flui_interaction::ids::{DeviceId, PointerId};
use flui_interaction::pointer::{
    EventPropagation, HitTestEntry, HitTestResult, InteractionLane, MouseRegionCallbacks,
    MouseTrackerAnnotation, PointerEventResampler, RenderId,
};
use flui_platform::EventTime;
use flui_platform::input::pointer::{
    CancelReason, PointerButtons, PointerDeviceChange, PointerPosition, PointerSignal,
    PointerSource, ScrollPhase, ScrollPrecision, SwipeOffset, TouchpadSwipeEvent,
    TouchpadSwipePhase,
};

fn pid(raw: u64) -> PointerId {
    PointerId::new(NonZeroU64::new(raw).expect("nonzero pointer"))
}

fn dev(raw: u64) -> DeviceId {
    DeviceId::try_from(raw).expect("nonzero device")
}

fn pos(x: f64, y: f64) -> PointerPosition {
    PointerPosition::try_new(Point::new(x, y)).expect("finite position")
}

fn event_time_nanos(event: &PointerEvent) -> Option<u64> {
    match event {
        PointerEvent::Down(e) => Some(e.sample.time.as_nanos()),
        PointerEvent::Up(e) => Some(e.sample.time.as_nanos()),
        PointerEvent::Move(e) => Some(e.current().time.as_nanos()),
        PointerEvent::Cancel(e) => Some(e.time.as_nanos()),
        PointerEvent::Enter(e) | PointerEvent::Leave(e) => Some(e.time.as_nanos()),
        PointerEvent::ButtonChange(e) => Some(match e {
            flui_platform::input::pointer::ButtonChange::Pressed(p) => p.sample.time.as_nanos(),
            flui_platform::input::pointer::ButtonChange::Released(r) => r.sample.time.as_nanos(),
        }),
        _ => None,
    }
}

fn swipe(id: u64, phase: TouchpadSwipePhase, ms: u64) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Trackpad).with_device(dev(7));
    PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
        source,
        EventTime::from_nanos(ms * 1_000_000),
        pos(10.0, 10.0),
        NonZeroU8::new(3).expect("three fingers"),
        phase,
    ))
}

fn mouse_hover(id: u64, x: f64, y: f64, ms: u64, device: Option<DeviceId>) -> PointerEvent {
    let mut source = PointerSource::new(pid(id), PointerKind::Mouse);
    if let Some(device) = device {
        source = source.with_device(device);
    }
    PointerEvent::Move(PointerMove::new(
        source,
        PointerButtons::NONE,
        PointerSample::new(EventTime::from_nanos(ms * 1_000_000), pos(x, y)),
    ))
}

fn mouse_leave(id: u64, ms: u64, device: Option<DeviceId>) -> PointerEvent {
    let mut source = PointerSource::new(pid(id), PointerKind::Mouse);
    if let Some(device) = device {
        source = source.with_device(device);
    }
    PointerEvent::Leave(PointerSignal::new(
        source,
        EventTime::from_nanos(ms * 1_000_000),
    ))
}

fn cancel_event(id: u64, kind: PointerKind, ms: u64, device: Option<DeviceId>) -> PointerEvent {
    let mut source = PointerSource::new(pid(id), kind);
    if let Some(device) = device {
        source = source.with_device(device);
    }
    PointerEvent::Cancel(PointerCancel::new(
        source,
        EventTime::from_nanos(ms * 1_000_000),
        CancelReason::Platform,
    ))
}

struct ArenaProbe {
    accepted: Cell<usize>,
    rejected: Cell<usize>,
}

impl ArenaProbe {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            accepted: Cell::new(0),
            rejected: Cell::new(0),
        })
    }
}

impl GestureArenaMember for ArenaProbe {
    fn accept_gesture(&self, _: GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
    }

    fn reject_gesture(&self, _: GestureContest) {
        self.rejected.set(self.rejected.get() + 1);
    }
}

#[test]
fn touchpad_swipe_and_contact_do_not_collide_on_shared_pointer_id() {
    // Subcase A: Down(P1) over an open TouchpadSwipe(P1) must clear OpenSwipe so
    // a subsequent TouchpadSwipe(End, P1) does not detach/sweep the live Down contact's arena.
    {
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let lane = InteractionLane::try_new().expect("lane");
        let probe_a = ArenaProbe::new();
        let probe_b = ArenaProbe::new();
        let arena_for_down = binding.arena().clone();
        let p_a = Rc::clone(&probe_a);
        let p_b = Rc::clone(&probe_b);
        let route = lane.enter(|| {
            let target = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if let PointerEvent::Down(down) = dispatch.local {
                        let _ = arena_for_down.add(down.pointer.id, &p_a);
                        let _ = arena_for_down.add(down.pointer.id, &p_b);
                    }
                })
                .expect("target");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            route
        });

        lane.enter(|| {
            binding
                .handle_pointer_event(&swipe(1, TouchpadSwipePhase::Start, 10), |_| route.clone());
            let down = make_down_event_for_id(pid(1), Offset::new(10.0, 10.0), PointerKind::Touch)
                .expect("down");
            binding.handle_pointer_event(&down, |_| route.clone());
            binding.handle_pointer_event(&swipe(1, TouchpadSwipePhase::End, 20), |_| route.clone());
        });

        assert_eq!(
            probe_a.accepted.get() + probe_a.rejected.get(),
            0,
            "TouchpadSwipe(End) must not sweep the live Down contact's arena"
        );
    }

    // Subcase B: PointerEvent::Cancel withdraws an open TouchpadSwipe so later Update delivers nothing.
    {
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let lane = InteractionLane::try_new().expect("lane");
        let updates = Rc::new(Cell::new(0usize));
        let updates_cb = Rc::clone(&updates);
        let route = lane.enter(|| {
            let target = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if let PointerEvent::TouchpadSwipe(ev) = dispatch.local
                        && matches!(ev.phase, TouchpadSwipePhase::Update(_))
                    {
                        updates_cb.set(updates_cb.get() + 1);
                    }
                })
                .expect("target");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            route
        });

        lane.enter(|| {
            binding
                .handle_pointer_event(&swipe(1, TouchpadSwipePhase::Start, 10), |_| route.clone());
            binding.handle_pointer_event(
                &cancel_event(1, PointerKind::Trackpad, 20, Some(dev(7))),
                |_| HitTestResult::new(),
            );
            binding.handle_pointer_event(
                &swipe(
                    1,
                    TouchpadSwipePhase::Update(
                        SwipeOffset::try_new(Offset::new(10.0, 0.0)).expect("offset"),
                    ),
                    30,
                ),
                |_| route.clone(),
            );
        });

        assert_eq!(
            updates.get(),
            0,
            "PointerEvent::Cancel must withdraw an open TouchpadSwipe"
        );
    }

    // Subcase C: TouchpadSwipe(Start) over an active Down(P1) supersedes the active contact.
    {
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let lane = InteractionLane::try_new().expect("lane");
        let cancels = Rc::new(Cell::new(0usize));
        let cancels_cb = Rc::clone(&cancels);
        let route = lane.enter(|| {
            let target = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Cancel(_)) {
                        cancels_cb.set(cancels_cb.get() + 1);
                    }
                })
                .expect("target");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            route
        });

        lane.enter(|| {
            let down = make_down_event_for_id(pid(1), Offset::new(10.0, 10.0), PointerKind::Touch)
                .expect("down");
            binding.handle_pointer_event(&down, |_| route.clone());
            binding
                .handle_pointer_event(&swipe(1, TouchpadSwipePhase::Start, 20), |_| route.clone());
        });

        assert_eq!(
            cancels.get(),
            1,
            "TouchpadSwipe(Start) on a pointer with an active Down contact must supersede it"
        );
    }
}

#[test]
fn mouse_tracker_follow_frozen_updates_cursor_owner_for_unfreeze_refresh() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let lane = InteractionLane::try_new().expect("lane");
    let cursors = Rc::new(RefCell::new(Vec::new()));
    let cursors_cb = Rc::clone(&cursors);
    binding
        .mouse_tracker()
        .set_cursor_change_callback(Rc::new(move |_, cursor| {
            if let Cursor::Icon(icon) = cursor {
                cursors_cb.borrow_mut().push(*icon);
            }
        }));

    let region = lane.enter(|| {
        lane.dispatch_handle()
            .register_mouse_region(MouseRegionCallbacks::default())
            .expect("region")
    });
    let region_route = move || {
        let mut route = HitTestResult::new();
        route.add(
            HitTestEntry::new(RenderId::new(1))
                .mouse_annotation(MouseTrackerAnnotation::new(
                    RenderId::new(1),
                    region.clone(),
                ))
                .cursor(CursorIcon::Text),
        );
        route
    };

    let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
        .on_start(|_| {})
        .build();
    let drag_route = lane.enter(|| {
        let mut set = RecognizerSet::default();
        set.attach(&drag);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target));
        route
    });

    lane.enter(|| {
        // Mouse enters then leaves window so cursor_owner becomes Removed.
        binding.handle_pointer_event(&mouse_hover(1, 10.0, 10.0, 10, None), |_| region_route());
        binding.handle_pointer_event(&mouse_leave(1, 20, None), |_| HitTestResult::new());
        cursors.borrow_mut().clear();

        // Freeze hover via a claimed drag on pointer 2.
        let down2 = make_down_event_for_id(pid(2), Offset::new(80.0, 80.0), PointerKind::Touch)
            .expect("down2");
        let move2 = make_move_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("move2");
        binding.handle_pointer_event(&down2, |_| drag_route.clone());
        binding.handle_pointer_event(&move2, |_| drag_route.clone());
        binding.flush_pending_moves();
        assert!(binding.is_hover_frozen(), "precondition: hover is frozen");

        // Mouse moves back into the window while hover is frozen -> calls follow_frozen_on.
        binding.handle_pointer_event(&mouse_hover(1, 10.0, 10.0, 30, None), |_| region_route());

        // Unfreeze hover by lifting pointer 2, then refresh mouse devices.
        let up2 = make_up_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("up2");
        binding.handle_pointer_event(&up2, |_| drag_route.clone());
        assert!(!binding.is_hover_frozen(), "precondition: hover unfrozen");

        binding
            .mouse_tracker()
            .refresh_devices(None, |_, _, _| region_route());
    });

    assert!(
        cursors.borrow().contains(&CursorIcon::Text),
        "cursor_change_callback must receive CursorIcon::Text after hover unfreezes, got {:?}",
        cursors.borrow()
    );
}

#[test]
fn gesture_binding_suppresses_mouse_region_on_hover_while_hover_is_frozen() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let lane = InteractionLane::try_new().expect("lane");
    let enters = Rc::new(Cell::new(0usize));
    let hovers = Rc::new(Cell::new(0usize));
    let e_cb = Rc::clone(&enters);
    let h_cb = Rc::clone(&hovers);

    let region = lane.enter(|| {
        lane.dispatch_handle()
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| e_cb.set(e_cb.get() + 1))),
                on_hover: Some(Rc::new(move |_, _| h_cb.set(h_cb.get() + 1))),
                ..MouseRegionCallbacks::default()
            })
            .expect("region")
    });
    let region_route = move || {
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).mouse_annotation(
            MouseTrackerAnnotation::new(RenderId::new(1), region.clone()),
        ));
        route
    };

    let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
        .on_start(|_| {})
        .build();
    let drag_route = lane.enter(|| {
        let mut set = RecognizerSet::default();
        set.attach(&drag);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target));
        route
    });

    lane.enter(|| {
        // Freeze hover with a claimed drag on pointer 2.
        let down2 = make_down_event_for_id(pid(2), Offset::new(80.0, 80.0), PointerKind::Touch)
            .expect("down2");
        let move2 = make_move_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("move2");
        binding.handle_pointer_event(&down2, |_| drag_route.clone());
        binding.handle_pointer_event(&move2, |_| drag_route.clone());
        binding.flush_pending_moves();
        assert!(binding.is_hover_frozen(), "precondition: hover is frozen");

        // Move mouse over the MouseRegion, then send a second hover move with
        // different modifiers (triggering the coalescing-mismatch flush in
        // `queue_pending_move`), then flush remaining pending moves while still frozen.
        binding.handle_pointer_event(&mouse_hover(1, 10.0, 10.0, 10, None), |_| region_route());
        let mut shifted_hover = mouse_hover(1, 12.0, 10.0, 15, None);
        if let PointerEvent::Move(ref mut m) = shifted_hover {
            m.modifiers = flui_platform::input::keyboard::Modifiers::SHIFT;
        }
        binding.handle_pointer_event(&shifted_hover, |_| region_route());
        binding.flush_pending_moves();
    });

    assert_eq!(enters.get(), 0, "on_enter is suppressed while frozen");
    assert_eq!(
        hovers.get(),
        0,
        "MouseRegion::on_hover must not fire while hover is frozen"
    );
}

#[test]
fn scroll_fed_contact_ended_flushes_resampler_before_verdict_preventing_double_handling() {
    let clock = ManualClock::new();
    let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
    binding
        .set_resampling_enabled(true)
        .expect("no active pointers");
    let lane = InteractionLane::try_new().expect("lane");

    let drag_starts = Rc::new(Cell::new(0usize));
    let scroll_events = Rc::new(Cell::new(0usize));
    let drag = {
        let drag_starts = Rc::clone(&drag_starts);
        DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Vertical)
            .on_start(move |_| drag_starts.set(drag_starts.get() + 1))
            .build()
    };

    let route = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let mut set = RecognizerSet::default();
        set.attach(&drag);
        let drag_target = handle
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        handle
            .declare_scroll_contact_feed(drag_target.clone())
            .expect("declare scroll contact feed");
        let scroll_cb = Rc::clone(&scroll_events);
        let scroll_target = handle
            .register_scroll(move |_| {
                scroll_cb.set(scroll_cb.get() + 1);
                EventPropagation::Stop
            })
            .expect("scroll target");
        handle
            .declare_scroll_target_axis(
                scroll_target.clone(),
                flui_foundation::geometry::Axis::Vertical,
                || true,
            )
            .expect("declare scroll target axis");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(drag_target));
        route.add(HitTestEntry::new(RenderId::new(2)).scroll_target(scroll_target));
        route
    });

    let phased = |phase: ScrollPhase, dy: f64, nanos: u64| {
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::new(50.0, 50.0), Offset::new(0.0, dy)).expect("scroll")
        else {
            unreachable!()
        };
        scroll.pointer.device = Some(dev(9));
        scroll.phase = Some(phase);
        scroll.precision = ScrollPrecision::Precise;
        scroll.time = EventTime::from_nanos(nanos);
        PointerEvent::Scroll(scroll)
    };

    lane.enter(|| {
        binding.handle_pointer_event(&phased(ScrollPhase::Began, 0.0, 0), |_| route.clone());
        clock.advance(Duration::from_millis(16));
        binding.handle_pointer_event(&phased(ScrollPhase::Changed, 2.0, 16_000_000), |_| {
            route.clone()
        });
        binding.flush_pending_moves();
        // Slop-crossing move arrives < 1ms after last sample (16.5ms), followed immediately by Ended.
        clock.advance(Duration::from_micros(500));
        binding.handle_pointer_event(&phased(ScrollPhase::Changed, 40.0, 16_500_000), |_| {
            route.clone()
        });
        clock.advance(Duration::from_micros(500));
        binding.handle_pointer_event(&phased(ScrollPhase::Ended, 0.0, 17_000_000), |_| {
            route.clone()
        });
    });

    assert_eq!(
        (drag_starts.get(), scroll_events.get()),
        (1, 0),
        "scroll-fed contact must flush resampled slop-crossing move so DragGestureRecognizer wins cleanly without replaying to ScrollTarget"
    );
}

#[test]
fn pointer_event_resampler_raise_time_preserves_monotonicity_for_all_variants() {
    let resampler = PointerEventResampler::new(pid(1));
    let source = PointerSource::new(pid(1), PointerKind::Mouse);

    let down = make_down_event_for_id_with_button(
        pid(1),
        Offset::new(0.0, 0.0),
        PointerKind::Mouse,
        PointerButton::PRIMARY,
    )
    .expect("down");
    let m1 = PointerEvent::Move(PointerMove::new(
        source,
        PointerButtons::NONE,
        PointerSample::new(EventTime::from_nanos(50_000_000), pos(10.0, 0.0)),
    ));
    let cancel = PointerEvent::Cancel(PointerCancel::new(
        source,
        EventTime::from_nanos(40_000_000),
        CancelReason::Platform,
    ));
    let enter = PointerEvent::Enter(PointerSignal::new(
        source,
        EventTime::from_nanos(35_000_000),
    ));
    let leave = PointerEvent::Leave(PointerSignal::new(
        source,
        EventTime::from_nanos(30_000_000),
    ));
    let pressed = PointerEvent::ButtonChange(flui_platform::input::pointer::ButtonChange::Pressed(
        flui_platform::input::pointer::PointerPress::new(
            source,
            PointerButton::SECONDARY,
            PointerButtons::NONE,
            PointerSample::new(EventTime::from_nanos(25_000_000), pos(10.0, 0.0)),
        ),
    ));
    let released =
        PointerEvent::ButtonChange(flui_platform::input::pointer::ButtonChange::Released(
            flui_platform::input::pointer::PointerRelease::new(
                source,
                PointerButton::SECONDARY,
                PointerButtons::NONE,
                PointerSample::new(EventTime::from_nanos(20_000_000), pos(10.0, 0.0)),
            ),
        ));

    resampler.add_event(down);
    resampler.add_event(m1);
    resampler.add_event(cancel);
    resampler.add_event(enter);
    resampler.add_event(leave);
    resampler.add_event(pressed);
    resampler.add_event(released);

    let mut emitted = Vec::new();
    let sample_at = Instant::now() + Duration::from_millis(60);
    let next_at = sample_at + Duration::from_millis(16);
    resampler.sample(sample_at, next_at, |ev| {
        if let Some(t) = event_time_nanos(&ev) {
            emitted.push(t);
        }
    });
    resampler.stop(|ev| {
        if let Some(t) = event_time_nanos(&ev) {
            emitted.push(t);
        }
    });

    assert!(
        emitted.len() >= 6,
        "expected all timed events emitted, got {emitted:?}"
    );
    for window in emitted.windows(2) {
        assert!(
            window[1] >= window[0],
            "emitted timestamps must be monotonic, got {emitted:?}"
        );
    }
}

#[test]
fn device_removed_and_settle_claims_scope_dispatched_input_sequence() {
    // Subcase A: DeviceRemoved must not leak the cancelled contact's InputSequenceId to on_exit.
    {
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let lane = InteractionLane::try_new().expect("lane");
        let exit_seq: Rc<Cell<Option<Option<InputSequenceId>>>> = Rc::new(Cell::new(None));
        let exit_seq_cb = Rc::clone(&exit_seq);
        let arena_for_exit = binding.arena().clone();
        let route = lane.enter(|| {
            let region = lane
                .dispatch_handle()
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(move |_, _| {
                        exit_seq_cb.set(Some(arena_for_exit.dispatched_sequence()));
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("region");
            let mut route = HitTestResult::new();
            route.add(
                HitTestEntry::new(RenderId::new(1))
                    .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), region)),
            );
            route
        });

        lane.enter(|| {
            binding.handle_pointer_event(&mouse_hover(1, 10.0, 10.0, 10, Some(dev(7))), |_| {
                route.clone()
            });
            let mut down = make_down_event_for_id_with_button(
                pid(1),
                Offset::new(10.0, 10.0),
                PointerKind::Mouse,
                PointerButton::PRIMARY,
            )
            .expect("down");
            if let PointerEvent::Down(ref mut press) = down {
                press.pointer.device = Some(dev(7));
            }
            binding.handle_pointer_event(&down, |_| route.clone());

            let removed = PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                dev(7),
                PointerKind::Mouse,
                EventTime::from_nanos(30_000_000),
            ));
            binding.handle_pointer_event(&removed, |_| HitTestResult::new());
        });

        assert_eq!(
            exit_seq.get(),
            Some(None),
            "DeviceRemoved on_exit must not observe the cancelled contact's stale InputSequenceId"
        );
    }

    // Subcase B: settle_claims must publish contact.sequence to outer Cancel(Claimed) listeners.
    {
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let lane = InteractionLane::try_new().expect("lane");
        let down_seq: Rc<Cell<Option<InputSequenceId>>> = Rc::new(Cell::new(None));
        let cancel_seq: Rc<Cell<Option<Option<InputSequenceId>>>> = Rc::new(Cell::new(None));
        let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
            .on_start(|_| {})
            .build();

        let route = lane.enter(|| {
            let mut set = RecognizerSet::default();
            set.attach(&drag);
            let inner = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| set.dispatch(dispatch))
                .expect("inner");
            let arena_outer = binding.arena().clone();
            let d_seq = Rc::clone(&down_seq);
            let c_seq = Rc::clone(&cancel_seq);
            let outer = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => d_seq.set(arena_outer.dispatched_sequence()),
                    PointerEvent::Cancel(c) if c.reason == CancelReason::Claimed => {
                        c_seq.set(Some(arena_outer.dispatched_sequence()));
                    }
                    _ => {}
                })
                .expect("outer");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
            route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer));
            route
        });

        lane.enter(|| {
            let d = make_down_event_for_id(pid(1), Offset::new(0.0, 0.0), PointerKind::Touch)
                .expect("down");
            let m = make_move_event_for_id(pid(1), Offset::new(40.0, 0.0), PointerKind::Touch)
                .expect("move");
            binding.handle_pointer_event(&d, |_| route.clone());
            binding.handle_pointer_event(&m, |_| route.clone());
            binding.flush_pending_moves();
        });

        let expected = down_seq.get().expect("Down must publish InputSequenceId");
        assert_eq!(
            cancel_seq.get(),
            Some(Some(expected)),
            "Cancel(Claimed) in settle_claims must publish the contact's InputSequenceId"
        );
    }
}

#[test]
fn resample_lookback_for_scales_with_display_period() {
    use flui_interaction::pointer::{DEFAULT_RESAMPLE_LOOKBACK, resample_lookback_for};

    // 60 Hz keeps the full 38 ms lookback.
    assert_eq!(
        resample_lookback_for(Duration::from_micros(16_667)),
        DEFAULT_RESAMPLE_LOOKBACK
    );
    // 120 Hz (~8.333 ms) drops to ~21.67 ms (saves >16 ms of input lag).
    let at_120hz = resample_lookback_for(Duration::from_micros(8_333));
    assert!(
        at_120hz >= Duration::from_millis(21) && at_120hz <= Duration::from_millis(22),
        "expected ~21.67 ms at 120 Hz, got {at_120hz:?}"
    );
    // 240 Hz (~4.167 ms) drops to ~13.33 ms (saves >24 ms of input lag).
    let at_240hz = resample_lookback_for(Duration::from_micros(4_167));
    assert!(
        at_240hz >= Duration::from_millis(13) && at_240hz <= Duration::from_millis(14),
        "expected ~13.33 ms at 240 Hz, got {at_240hz:?}"
    );
    // Very small periods clamp to 10 ms minimum headroom.
    assert_eq!(
        resample_lookback_for(Duration::from_millis(1)),
        Duration::from_millis(10)
    );
}

#[test]
fn frozen_pressed_move_without_contact_skips_hit_test() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let lane = InteractionLane::try_new().expect("lane");
    let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
        .on_start(|_| {})
        .build();
    let drag_route = lane.enter(|| {
        let mut set = RecognizerSet::default();
        set.attach(&drag);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        route
    });

    let hit_tests = Cell::new(0_u32);
    lane.enter(|| {
        // Freeze hover via a claimed touch drag on pointer 2.
        let down2 = make_down_event_for_id(pid(2), Offset::new(80.0, 80.0), PointerKind::Touch)
            .expect("down2");
        let move2 = make_move_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("move2");
        binding.handle_pointer_event(&down2, |_| drag_route.clone());
        binding.handle_pointer_event(&move2, |_| drag_route.clone());
        binding.flush_pending_moves();
        assert!(binding.is_hover_frozen(), "precondition: hover is frozen");

        // Send a pressed mouse Move for a pointer with no admitted contact (e.g. drag
        // started outside window). Since hover is frozen, hit_test_fn must not run.
        let pressed_mouse =
            make_move_event_for_id(pid(9), Offset::new(20.0, 20.0), PointerKind::Mouse)
                .expect("pressed mouse move");
        binding.handle_pointer_event(&pressed_mouse, |_| {
            hit_tests.set(hit_tests.get() + 1);
            HitTestResult::new()
        });
    });

    assert_eq!(
        hit_tests.get(),
        0,
        "pressed mouse move without contact must skip hit_test_fn while hover is frozen"
    );
}

#[test]
fn reentrant_hover_unfreeze_during_hit_test_still_updates_mouse_tracker() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let lane = InteractionLane::try_new().expect("lane");
    let enters = Rc::new(Cell::new(0_u32));
    let enters_cb = Rc::clone(&enters);
    let region = lane.enter(|| {
        lane.dispatch_handle()
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| enters_cb.set(enters_cb.get() + 1))),
                ..MouseRegionCallbacks::default()
            })
            .expect("region")
    });
    let region_route = move || {
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).mouse_annotation(
            MouseTrackerAnnotation::new(RenderId::new(1), region.clone()),
        ));
        route
    };

    let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
        .on_start(|_| {})
        .build();
    let drag_route = lane.enter(|| {
        let mut set = RecognizerSet::default();
        set.attach(&drag);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("drag target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target));
        route
    });

    lane.enter(|| {
        // Freeze hover via a claimed touch drag on pointer 2.
        let down2 = make_down_event_for_id(pid(2), Offset::new(80.0, 80.0), PointerKind::Touch)
            .expect("down2");
        let move2 = make_move_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("move2");
        binding.handle_pointer_event(&down2, |_| drag_route.clone());
        binding.handle_pointer_event(&move2, |_| drag_route.clone());
        binding.flush_pending_moves();
        assert!(binding.is_hover_frozen(), "precondition: hover is frozen");

        // An unpressed hover move runs hit_test_fn; inside hit_test_fn, end the
        // freezing drag so hover unfreezes reentrantly. `MouseTracker` must
        // still apply the fresh hover resolution and fire `on_enter`.
        let up2 = make_up_event_for_id(pid(2), Offset::new(120.0, 80.0), PointerKind::Touch)
            .expect("up2");
        binding.handle_pointer_event(&mouse_hover(1, 10.0, 10.0, 10, None), |_| {
            binding.handle_pointer_event(&up2, |_| HitTestResult::new());
            assert!(
                !binding.is_hover_frozen(),
                "precondition: hover unfroze inside hit_test_fn"
            );
            region_route()
        });
    });

    assert_eq!(
        enters.get(),
        1,
        "reentrant hover unfreeze during hit_test_fn must still deliver on_enter"
    );
}
