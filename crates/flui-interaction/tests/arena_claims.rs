//! Regression tests for gesture arena, timeline, and recognizer invariants.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ManualClock;
use flui_foundation::geometry::{Offset, Point};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{
    PointerButton, PointerCancel, PointerEvent, PointerKind, PointerMove, PointerSample,
    make_down_event_for_id, make_down_event_for_id_with_button, make_move_event_for_id,
    make_up_event_for_id, make_up_event_for_id_with_button,
};
use flui_interaction::gesture::{
    DoubleTapGestureRecognizer, GestureArena, GestureArenaMember, GestureContest,
    GestureDisposition, GestureRecognizer, RecognizerSet, ScaleGestureRecognizer,
    TapAndDragGestureRecognizer, TapGestureRecognizer,
};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::{
    HitTestEntry, HitTestResult, InteractionLane, PointerDispatch, RenderId,
};
use flui_platform::EventTime;
use flui_platform::input::pointer::{CancelReason, PointerButtons, PointerPosition, PointerSource};

fn pointer(raw: u64) -> PointerId {
    PointerId::new(NonZeroU64::new(raw).expect("nonzero pointer"))
}

fn timed(mut event: PointerEvent, ms: u64) -> PointerEvent {
    let time = EventTime::from_nanos(ms * 1_000_000);
    match &mut event {
        PointerEvent::Down(down) => down.sample.time = time,
        PointerEvent::Up(up) => up.sample.time = time,
        PointerEvent::Move(movement) => {
            let mut sample = *movement.current();
            sample.time = time;
            *movement = PointerMove::new(movement.pointer, movement.buttons, sample);
        }
        _ => {}
    }
    event
}

fn touch_down(id: u64, at: Offset<f64>, ms: u64) -> PointerEvent {
    timed(
        make_down_event_for_id(pointer(id), at, PointerKind::Touch).expect("finite down"),
        ms,
    )
}

fn touch_move(id: u64, at: Offset<f64>, ms: u64) -> PointerEvent {
    timed(
        make_move_event_for_id(pointer(id), at, PointerKind::Touch).expect("finite move"),
        ms,
    )
}

fn touch_up(id: u64, at: Offset<f64>, ms: u64) -> PointerEvent {
    timed(
        make_up_event_for_id(pointer(id), at, PointerKind::Touch).expect("finite up"),
        ms,
    )
}

fn touch_move_with_coalesced(
    id: u64,
    coalesced_at: Offset<f64>,
    coalesced_ms: u64,
    current_at: Offset<f64>,
    current_ms: u64,
) -> PointerEvent {
    let source = PointerSource::new(pointer(id), PointerKind::Touch);
    let coalesced = PointerSample::new(
        EventTime::from_nanos(coalesced_ms * 1_000_000),
        PointerPosition::try_new(Point::new(coalesced_at.dx, coalesced_at.dy))
            .expect("finite coalesced sample"),
    );
    let current = PointerSample::new(
        EventTime::from_nanos(current_ms * 1_000_000),
        PointerPosition::try_new(Point::new(current_at.dx, current_at.dy))
            .expect("finite current sample"),
    );
    PointerEvent::Move(
        PointerMove::new(source, PointerButtons::NONE, current).with_coalesced(vec![coalesced]),
    )
}

fn mouse_down(id: u64, at: Offset<f64>, ms: u64) -> PointerEvent {
    timed(
        make_down_event_for_id_with_button(
            pointer(id),
            at,
            PointerKind::Mouse,
            PointerButton::PRIMARY,
        )
        .expect("finite mouse down"),
        ms,
    )
}

fn mouse_up(id: u64, at: Offset<f64>, ms: u64) -> PointerEvent {
    timed(
        make_up_event_for_id_with_button(
            pointer(id),
            at,
            PointerKind::Mouse,
            PointerButton::PRIMARY,
        )
        .expect("finite mouse up"),
        ms,
    )
}

fn mouse_cancel(id: u64, _at: Offset<f64>, ms: u64) -> PointerEvent {
    let source = PointerSource::new(pointer(id), PointerKind::Mouse);
    PointerEvent::Cancel(PointerCancel::new(
        source,
        EventTime::from_nanos(ms * 1_000_000),
        CancelReason::Platform,
    ))
}

struct RecordingMember {
    verdicts: Rc<RefCell<Vec<(GestureContest, GestureDisposition)>>>,
    on_accept: RefCell<Option<Box<dyn Fn()>>>,
}

impl RecordingMember {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            verdicts: Rc::new(RefCell::new(Vec::new())),
            on_accept: RefCell::new(None),
        })
    }

    fn with_on_accept(callback: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            verdicts: Rc::new(RefCell::new(Vec::new())),
            on_accept: RefCell::new(Some(Box::new(callback))),
        })
    }

    fn verdicts(&self) -> Vec<(GestureContest, GestureDisposition)> {
        self.verdicts.borrow().clone()
    }
}

impl GestureArenaMember for RecordingMember {
    fn accept_gesture(&self, contest: GestureContest) {
        self.verdicts
            .borrow_mut()
            .push((contest, GestureDisposition::Accepted));
        if let Some(callback) = self.on_accept.borrow().as_ref() {
            callback();
        }
    }

    fn reject_gesture(&self, contest: GestureContest) {
        self.verdicts
            .borrow_mut()
            .push((contest, GestureDisposition::Rejected));
    }
}

#[test]
fn pure_two_finger_rotation_claims_arena_against_rival() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let arena = binding.arena().clone();
    let rival = RecordingMember::new();
    let started = Rc::new(Cell::new(0usize));
    let updates = Rc::new(Cell::new(0usize));
    let scale = {
        let started = Rc::clone(&started);
        let updates = Rc::clone(&updates);
        ScaleGestureRecognizer::builder(arena.clone())
            .on_start(move |_| started.set(started.get() + 1))
            .on_update(move |_| updates.set(updates.get() + 1))
            .build()
    };

    let p1_down = touch_down(1, Offset::new(-100.0, 0.0), 0);
    let _e1 = arena.add(pointer(1), &rival);
    scale.add_pointer(PointerDispatch::at_root(&p1_down));
    arena.close(pointer(1));

    let p2_down = touch_down(2, Offset::new(100.0, 0.0), 5);
    let _e2 = arena.add(pointer(2), &rival);
    scale.add_pointer(PointerDispatch::at_root(&p2_down));
    arena.close(pointer(2));

    // Rotate symmetrically around (0, 0) at constant radius 100 (zero focal pan, zero span change).
    for step in 1..=6 {
        let angle = (step as f64) * 15.0_f64.to_radians();
        let ms = 16 * step;
        let x = 100.0 * angle.cos();
        let y = 100.0 * angle.sin();
        let m1 = touch_move(1, Offset::new(-x, -y), ms);
        let m2 = touch_move(2, Offset::new(x, y), ms);
        binding.pointer_frame(|| {
            scale.handle_event(PointerDispatch::at_root(&m1));
            scale.handle_event(PointerDispatch::at_root(&m2));
        });
    }

    assert_eq!(
        started.get(),
        1,
        "pure two-finger rotation must claim the arena and start"
    );
    assert!(
        updates.get() >= 1,
        "pure two-finger rotation must deliver updates once started"
    );
    assert_eq!(
        rival
            .verdicts()
            .iter()
            .filter(|(_, d)| *d == GestureDisposition::Rejected)
            .count(),
        2,
        "rival must be rejected on both contacts when rotation claims"
    );
}

#[test]
fn reused_mouse_pointer_cancel_preserves_retained_completed_click() {
    let clock = ManualClock::new();
    let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
    let arena = binding.arena().clone();

    let taps = Rc::new(Cell::new(0usize));
    let tap = {
        let taps = Rc::clone(&taps);
        TapGestureRecognizer::builder(arena.clone())
            .on_tap(move |_| taps.set(taps.get() + 1))
            .build()
    };
    let double_tap = DoubleTapGestureRecognizer::builder(arena)
        .on_double_tap(|_| {})
        .build();

    let lane = InteractionLane::try_new().expect("lane");
    let route = lane.enter(|| {
        let mut set = RecognizerSet::default();
        set.attach(&tap);
        set.attach(&double_tap);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("register target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        route
    });

    let at = Offset::new(20.0, 20.0);
    // Click #1 completes cleanly on mouse PointerId(1); DoubleTap holds gen1 in retained.
    lane.enter(|| {
        binding.handle_pointer_event(&mouse_down(1, at, 10), |_| route.clone());
        binding.handle_pointer_event(&mouse_up(1, at, 20), |_| route.clone());
    });
    assert_eq!(
        taps.get(),
        0,
        "DoubleTap holds first click until timeout or rejection"
    );

    // Click #2 starts on the same mouse PointerId(1) and is cancelled.
    clock.advance(Duration::from_millis(80));
    lane.enter(|| {
        binding.handle_pointer_event(&mouse_down(1, at, 100), |_| route.clone());
        clock.advance(Duration::from_millis(10));
        binding.handle_pointer_event(&mouse_cancel(1, at, 110), |_| route.clone());
    });

    // DoubleTap rejects gen1 on cancel and releases its hold; drain resolves gen1.
    binding.arena().drain_deferred_resolutions();

    assert_eq!(
        taps.get(),
        1,
        "cancelling click #2 on reused mouse PointerId must not destroy completed click #1"
    );
}

#[test]
fn multi_finger_coalesced_scale_preserves_release_velocity() {
    let clock = ManualClock::new();
    let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
    let arena = binding.arena().clone();
    let end_velocity = Rc::new(Cell::new(None));
    let scale = {
        let end_velocity = Rc::clone(&end_velocity);
        ScaleGestureRecognizer::builder(arena.clone())
            .on_end(move |details| {
                end_velocity.set(Some(details.focal_velocity.pixels_per_second));
            })
            .build()
    };

    let d1 = touch_down(1, Offset::new(0.0, 0.0), 0);
    let d2 = touch_down(2, Offset::new(0.0, 100.0), 0);
    scale.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    scale.add_pointer(PointerDispatch::at_root(&d2));
    arena.close(pointer(2));
    arena.drain_deferred_resolutions();

    // 5 frames at 60 Hz (16 ms each) moving right at 1000 px/s, each with 1 coalesced sample at t-8 ms.
    for frame in 1..=5_u64 {
        let t_prev = frame * 16 - 8;
        let t_curr = frame * 16;
        let x_prev = t_prev as f64;
        let x_curr = t_curr as f64;
        clock.advance(Duration::from_millis(16));
        let m1 = touch_move_with_coalesced(
            1,
            Offset::new(x_prev, 0.0),
            t_prev,
            Offset::new(x_curr, 0.0),
            t_curr,
        );
        let m2 = touch_move_with_coalesced(
            2,
            Offset::new(x_prev, 100.0),
            t_prev,
            Offset::new(x_curr, 100.0),
            t_curr,
        );
        binding.pointer_frame(|| {
            scale.handle_event(PointerDispatch::at_root(&m1));
            scale.handle_event(PointerDispatch::at_root(&m2));
        });
    }

    let u1 = touch_up(1, Offset::new(80.0, 0.0), 80);
    let u2 = touch_up(2, Offset::new(80.0, 100.0), 80);
    scale.handle_event(PointerDispatch::at_root(&u1));
    scale.handle_event(PointerDispatch::at_root(&u2));

    let vel = end_velocity.get().expect("scale must deliver on_end");
    assert!(
        vel.dx > 850.0 && vel.dx < 1150.0,
        "expected focal velocity near 1000 px/s without timestamp inflation, got {vel:?}"
    );
}

#[test]
fn tap_and_drag_pending_tap_retires_contact_for_next_press_and_ignores_reused_cancel() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let arena = binding.arena().clone();
    let tap_ups = Rc::new(Cell::new(0usize));
    let cancels = Rc::new(Cell::new(0usize));
    let tap_drag = {
        let tap_ups = Rc::clone(&tap_ups);
        let cancels = Rc::clone(&cancels);
        TapAndDragGestureRecognizer::builder(arena.clone())
            .on_tap_up(move |_| tap_ups.set(tap_ups.get() + 1))
            .on_cancel(move || cancels.set(cancels.get() + 1))
            .build()
    };

    let holder = RecordingMember::new();
    let at = Offset::new(10.0, 10.0);

    // Contact 1: Down(P1) -> Up(P1) enters pending_taps while holder holds gen1.
    let d1 = mouse_down(1, at, 10);
    let holder_entry = arena.add(pointer(1), &holder);
    tap_drag.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    holder_entry.hold();

    let u1 = mouse_up(1, at, 20);
    tap_drag.handle_event(PointerDispatch::at_root(&u1));
    arena.sweep(pointer(1));
    assert_eq!(tap_ups.get(), 0, "gen1 is still held by rival");

    // Subcase A: A new contact on P2 must be admitted immediately while gen1 is pending.
    let d2 = touch_down(2, Offset::new(50.0, 50.0), 30);
    tap_drag.add_pointer(PointerDispatch::at_root(&d2));
    arena.close(pointer(2));
    let u2 = touch_up(2, Offset::new(50.0, 50.0), 40);
    tap_drag.handle_event(PointerDispatch::at_root(&u2));
    arena.sweep(pointer(2));
    arena.drain_deferred_resolutions();
    assert_eq!(
        tap_ups.get(),
        1,
        "new contact must not be rejected as Busy while an earlier tap is pending"
    );

    // Subcase B: A second press on reused mouse PointerId(1) that cancels must not
    // cancel gen1's already-lifted pending tap.
    let d1_second = mouse_down(1, at, 45);
    tap_drag.add_pointer(PointerDispatch::at_root(&d1_second));
    arena.close(pointer(1));
    let c1 = mouse_cancel(1, at, 50);
    tap_drag.handle_event(PointerDispatch::at_root(&c1));

    holder_entry.resolve(GestureDisposition::Rejected);
    holder_entry.release();
    arena.drain_deferred_resolutions();

    assert_eq!(
        cancels.get(),
        0,
        "Cancel on reused PointerId must not cancel already-lifted pending tap"
    );
    assert_eq!(
        tap_ups.get(),
        2,
        "held pending tap must still complete once its rival rejects"
    );
}

#[test]
fn drain_deferred_resolutions_settles_cascading_verdicts_in_same_call() {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let arena = binding.arena().clone();
    let member1 = RecordingMember::new();
    let double_tap1 = DoubleTapGestureRecognizer::builder(arena.clone())
        .on_double_tap(|_| {})
        .build();

    // P1: member1 + DoubleTap1. Down -> Up leaves P1 retained and held by DoubleTap1.
    let at = Offset::new(10.0, 10.0);
    let d1 = touch_down(1, at, 10);
    let _e1 = arena.add(pointer(1), &member1);
    double_tap1.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    let u1 = touch_up(1, at, 20);
    double_tap1.handle_event(PointerDispatch::at_root(&u1));
    arena.sweep(pointer(1));
    assert!(
        member1.verdicts().is_empty(),
        "P1 must be held by DoubleTap1 before drain"
    );

    // P2 has a lone member whose accept_gesture cancels DoubleTap1 (which rejects + release_deferred P1).
    let dt = Rc::clone(&double_tap1);
    let member2 = RecordingMember::with_on_accept(move || {
        dt.cancel();
    });
    let _e2 = arena.add(pointer(2), &member2);
    arena.close(pointer(2));

    let resolved = arena.drain_deferred_resolutions();
    assert!(
        resolved >= 2,
        "both P2 and cascading P1 must resolve in one drain, got {resolved}"
    );
    assert_eq!(
        member1.verdicts().len(),
        1,
        "member1 must receive Accepted during the same drain_deferred_resolutions call"
    );
    assert_eq!(member1.verdicts()[0].1, GestureDisposition::Accepted);
}

#[test]
fn uncomposed_arena_refuses_duplicate_member_admission() {
    let arena = GestureArena::new();

    // Subcase A: lone member added twice still wins by default once.
    let m1 = RecordingMember::new();
    let _a1 = arena.add(pointer(1), &m1);
    let _a2 = arena.add(pointer(1), &m1);
    arena.close(pointer(1));
    arena.drain_deferred_resolutions();
    assert_eq!(
        m1.verdicts().len(),
        1,
        "lone member added twice must win by default exactly once"
    );
    assert_eq!(m1.verdicts()[0].1, GestureDisposition::Accepted);

    // Subcase B: rejecting a member added twice must not subsequently accept it.
    let m2 = RecordingMember::new();
    let b1 = arena.add(pointer(2), &m2);
    let _b2 = arena.add(pointer(2), &m2);
    arena.close(pointer(2));
    b1.resolve(GestureDisposition::Rejected);
    arena.drain_deferred_resolutions();
    assert_eq!(
        m2.verdicts().len(),
        1,
        "rejecting a member must deliver exactly one Rejected verdict, never reject+accept"
    );
    assert_eq!(m2.verdicts()[0].1, GestureDisposition::Rejected);

    // Subcase C: accepting a member added twice must deliver Accepted only once.
    let m3 = RecordingMember::new();
    let c1 = arena.add(pointer(3), &m3);
    let _c2 = arena.add(pointer(3), &m3);
    arena.close(pointer(3));
    c1.resolve(GestureDisposition::Accepted);
    arena.drain_deferred_resolutions();
    assert_eq!(
        m3.verdicts().len(),
        1,
        "accepting a member must deliver Accepted exactly once"
    );
    assert_eq!(m3.verdicts()[0].1, GestureDisposition::Accepted);
}

#[test]
fn double_tap_and_tap_and_drag_ignore_secondary_button_up_during_chorded_click() {
    let arena = GestureArena::new();
    let double_taps = Rc::new(Cell::new(0_u32));
    let double_taps_cb = Rc::clone(&double_taps);
    let double_tap = DoubleTapGestureRecognizer::builder(arena.clone())
        .on_double_tap(move |_| double_taps_cb.set(double_taps_cb.get() + 1))
        .build();

    let d1 = mouse_down(1, Offset::new(20.0, 20.0), 10);
    double_tap.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    // Secondary button release must not advance FirstDown to Waiting.
    let sec_up = timed(
        make_up_event_for_id_with_button(
            pointer(1),
            Offset::new(20.0, 20.0),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        )
        .expect("secondary up"),
        20,
    );
    double_tap.handle_event(PointerDispatch::at_root(&sec_up));
    // Primary up finishes first tap; second press + secondary up must not complete double tap.
    let u1 = mouse_up(1, Offset::new(20.0, 20.0), 30);
    double_tap.handle_event(PointerDispatch::at_root(&u1));
    let d2 = mouse_down(2, Offset::new(20.0, 20.0), 60);
    double_tap.add_pointer(PointerDispatch::at_root(&d2));
    arena.close(pointer(2));
    let sec_up2 = timed(
        make_up_event_for_id_with_button(
            pointer(2),
            Offset::new(20.0, 20.0),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        )
        .expect("secondary up 2"),
        70,
    );
    double_tap.handle_event(PointerDispatch::at_root(&sec_up2));
    assert_eq!(
        double_taps.get(),
        0,
        "secondary button Up must not complete DoubleTapGestureRecognizer"
    );

    let arena2 = GestureArena::new();
    let tap_ups = Rc::new(Cell::new(0_u32));
    let tap_ups_cb = Rc::clone(&tap_ups);
    let tap_and_drag = TapAndDragGestureRecognizer::builder(arena2.clone())
        .on_tap_up(move |_| tap_ups_cb.set(tap_ups_cb.get() + 1))
        .build();
    let d3 = mouse_down(3, Offset::new(20.0, 20.0), 10);
    tap_and_drag.add_pointer(PointerDispatch::at_root(&d3));
    arena2.close(pointer(3));
    let sec_up3 = timed(
        make_up_event_for_id_with_button(
            pointer(3),
            Offset::new(20.0, 20.0),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        )
        .expect("secondary up 3"),
        20,
    );
    tap_and_drag.handle_event(PointerDispatch::at_root(&sec_up3));
    assert_eq!(
        tap_ups.get(),
        0,
        "secondary button Up must not complete TapAndDragGestureRecognizer"
    );
}

#[test]
fn multi_tap_reused_pointer_id_after_lift_bows_out_instead_of_completing() {
    use flui_interaction::gesture::{MultiTapCount, MultiTapGestureRecognizer};

    let arena = GestureArena::new();
    let completed = Rc::new(Cell::new(0_u32));
    let completed_cb = Rc::clone(&completed);
    let multi = MultiTapGestureRecognizer::builder(arena.clone(), MultiTapCount::TWO)
        .on_multi_tap(move |_| completed_cb.set(completed_cb.get() + 1))
        .build();

    let d1 = touch_down(1, Offset::new(10.0, 10.0), 10);
    let d2 = touch_down(2, Offset::new(40.0, 10.0), 20);
    multi.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    multi.add_pointer(PointerDispatch::at_root(&d2));
    arena.close(pointer(2));

    // Lift pointer 1, then reuse pointer 1 for a third press while pointer 2 is still down.
    let u1 = touch_up(1, Offset::new(10.0, 10.0), 30);
    multi.handle_event(PointerDispatch::at_root(&u1));
    let d1_reused = touch_down(1, Offset::new(10.0, 10.0), 40);
    multi.add_pointer(PointerDispatch::at_root(&d1_reused));
    arena.close(pointer(1));
    let u2 = touch_up(2, Offset::new(40.0, 10.0), 50);
    multi.handle_event(PointerDispatch::at_root(&u2));

    assert_eq!(
        completed.get(),
        0,
        "reused PointerId pressing down again after lift must bow out, not fire a 2-finger tap"
    );
}

#[test]
fn long_press_reentrant_cancel_during_pending_up_aborts_remaining_callbacks() {
    use flui_interaction::gesture::{
        CancelOutcome, GestureComposition, LongPressGestureRecognizer,
    };

    let clock = ManualClock::new();
    let arena = GestureArena::with_clock(Rc::new(clock.clone()));
    let (preferred_arena, fallback_arena) = arena
        .compose(GestureComposition::RequireFailure)
        .expect("valid composition")
        .into_branches();
    let lp_slot: Rc<RefCell<Option<Rc<LongPressGestureRecognizer>>>> = Rc::new(RefCell::new(None));
    let events = Rc::new(RefCell::new(Vec::<&'static str>::new()));

    let slot_cb = Rc::clone(&lp_slot);
    let ev_lp = Rc::clone(&events);
    let ev_start = Rc::clone(&events);
    let ev_up = Rc::clone(&events);
    let ev_end = Rc::clone(&events);
    let ev_cancel = Rc::clone(&events);

    let long_press = LongPressGestureRecognizer::builder(fallback_arena)
        .on_long_press(move || {
            ev_lp.borrow_mut().push("lp");
            if let Some(lp) = slot_cb.borrow().as_ref() {
                assert_eq!(lp.cancel(), CancelOutcome::Cancelled);
            }
        })
        .on_long_press_start(move |_| ev_start.borrow_mut().push("start"))
        .on_long_press_up(move |_| ev_up.borrow_mut().push("up"))
        .on_long_press_end(move |_| ev_end.borrow_mut().push("end"))
        .on_long_press_cancel(move |_| ev_cancel.borrow_mut().push("cancel"))
        .build();
    *lp_slot.borrow_mut() = Some(Rc::clone(&long_press));

    let blocker = RecordingMember::new();
    let d1 = touch_down(1, Offset::new(10.0, 10.0), 10);
    let blocker_entry = preferred_arena.add(pointer(1), &blocker);
    long_press.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));

    clock.advance(Duration::from_secs(1));
    arena.poll_deadlines();
    let u1 = touch_up(1, Offset::new(10.0, 10.0), 1010);
    long_press.handle_event(PointerDispatch::at_root(&u1));

    // Rejecting blocker delivers PendingLongPressUp; on_long_press calls cancel().
    blocker_entry.resolve(GestureDisposition::Rejected);
    arena.drain_deferred_resolutions();

    assert_eq!(
        *events.borrow(),
        vec!["lp", "cancel"],
        "reentrant cancel() during PendingLongPressUp must fire on_long_press_cancel and stop remaining callbacks"
    );
}

#[test]
fn swipe_cancel_clears_tracking_state() {
    use flui_foundation::geometry::Axis;
    use flui_interaction::gesture::{CancelOutcome, SwipeGestureRecognizer, SwipeStart};

    let arena = GestureArena::new();
    let swipe =
        SwipeGestureRecognizer::builder(arena.clone(), SwipeStart::Anywhere(Axis::Horizontal))
            .build();
    let d1 = touch_down(1, Offset::new(10.0, 10.0), 10);
    swipe.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    assert_eq!(swipe.cancel(), CancelOutcome::Cancelled);
    assert_eq!(
        swipe.cancel(),
        CancelOutcome::Idle,
        "second cancel after clearing Tracking must report Idle"
    );
}

#[test]
fn focus_manager_global_handler_consuming_key_up_clears_key_ledger() {
    use flui_interaction::focus::{FocusManager, FocusNode, KeyEventResult};
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};

    let manager = FocusManager::new();
    let node = FocusNode::new();
    let _attachment = manager.root_scope().attach_node(&node).expect("attach");
    let cancel_count = Rc::new(Cell::new(0_u32));
    let cancel_cb = Rc::clone(&cancel_count);
    let _cancel_reg = node.register_on_key_cancel(Rc::new(move |_: &KeyEvent| {
        cancel_cb.set(cancel_cb.get() + 1);
    }));
    let _ = node.request_focus();

    let consume_up = Rc::new(Cell::new(true));
    let consume_up_cb = Rc::clone(&consume_up);
    manager.add_global_key_handler(Rc::new(move |event: &KeyEvent| {
        if event.state == KeyState::Up && consume_up_cb.get() {
            KeyEventResult::Handled
        } else {
            KeyEventResult::Ignored
        }
    }));

    let down = KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Enter),
        Code::Enter,
        EventTime::from_nanos(1_000_000),
    );
    let up = KeyEvent::new(
        KeyState::Up,
        Key::Named(NamedKey::Enter),
        Code::Enter,
        EventTime::from_nanos(2_000_000),
    );
    assert_eq!(manager.dispatch_key_event(&down), KeyEventResult::Ignored);
    assert_eq!(manager.dispatch_key_event(&up), KeyEventResult::Handled);

    // Unfocusing later must not emit a bogus cancel for the already-released key.
    node.unfocus();
    assert_eq!(
        cancel_count.get(),
        0,
        "key whose KeyState::Up was consumed by a global handler must not leak in KeyLedger"
    );
}

#[test]
fn pan_zoom_hit_test_panic_on_start_does_not_cache_empty_path() {
    use flui_interaction::pointer::EventPropagation;
    use flui_platform::input::pointer::{PanZoomEvent, PanZoomPhase, PanZoomTransform};

    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let seen_updates = Rc::new(Cell::new(0_u32));
    let seen_cb = Rc::clone(&seen_updates);
    let target = lane.enter(|| {
        lane.dispatch_handle()
            .register_pan_zoom(move |dispatch| {
                if matches!(dispatch.local.phase, PanZoomPhase::Update(_)) {
                    seen_cb.set(seen_cb.get() + 1);
                    EventPropagation::Stop
                } else {
                    EventPropagation::Continue
                }
            })
            .expect("register pan_zoom")
    });
    let mut path = HitTestResult::new();
    path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(target));

    let source = PointerSource::new(pointer(7), PointerKind::Trackpad);
    let pos = PointerPosition::try_new(Point::new(50.0, 50.0)).expect("finite");
    let start = PointerEvent::PanZoom(PanZoomEvent::new(
        source,
        EventTime::from_nanos(1_000_000),
        pos,
        PanZoomPhase::Start,
    ));
    let update = PointerEvent::PanZoom(PanZoomEvent::new(
        source,
        EventTime::from_nanos(2_000_000),
        pos,
        PanZoomPhase::Update(PanZoomTransform::IDENTITY),
    ));

    let panicked = flui_foundation::panic::catch(|| {
        lane.enter(|| {
            binding.handle_pointer_event(&start, |_| -> HitTestResult {
                panic!("simulated hit-test panic on pan-zoom Start");
            });
        });
    });
    assert!(panicked.is_err());

    lane.enter(|| {
        binding.handle_pointer_event(&update, |_| path.clone());
    });
    assert_eq!(
        seen_updates.get(),
        1,
        "pan-zoom Start hit-test panic must not cache an empty path that drops subsequent Updates"
    );
}

#[test]
fn scale_add_pointer_resolves_arena_claim_before_committing_started() {
    let arena = GestureArena::new();
    let starts = Rc::new(Cell::new(0_u32));
    let cancels = Rc::new(Cell::new(0_u32));
    let starts_cb = Rc::clone(&starts);
    let cancels_cb = Rc::clone(&cancels);
    let scale = ScaleGestureRecognizer::builder(arena.clone())
        .on_start(move |_| starts_cb.set(starts_cb.get() + 1))
        .on_cancel(move || cancels_cb.set(cancels_cb.get() + 1))
        .build();

    // Finger 1 wins the arena alone (state.won == true, phase == Possible).
    let d1 = touch_down(1, Offset::new(10.0, 10.0), 10);
    scale.add_pointer(PointerDispatch::at_root(&d1));
    arena.close(pointer(1));
    arena.drain_deferred_resolutions();
    assert_eq!(
        starts.get(),
        0,
        "1 finger must stay Possible for 2-contact scale"
    );

    // A competitor on Finger 2 rejects scale synchronously when Finger 2's arena resolves.
    struct RejectingCompetitor {
        scale: Rc<ScaleGestureRecognizer>,
    }
    impl GestureArenaMember for RejectingCompetitor {
        fn accept_gesture(&self, _contest: GestureContest) {}
        fn reject_gesture(&self, _contest: GestureContest) {
            let _ = self.scale.cancel();
        }
    }
    let competitor = Rc::new(RejectingCompetitor {
        scale: Rc::clone(&scale),
    });
    let _comp_entry = arena.add(pointer(2), &competitor);
    let d2 = touch_down(2, Offset::new(40.0, 10.0), 20);
    scale.add_pointer(PointerDispatch::at_root(&d2));
    arena.close(pointer(2));
    arena.drain_deferred_resolutions();

    assert!(
        cancels.get() <= starts.get(),
        "on_cancel must never fire without a preceding on_start (starts={}, cancels={})",
        starts.get(),
        cancels.get()
    );
}

#[test]
fn hover_interleaved_skips_foreign_lane_and_deduplicates_region_id() {
    use flui_interaction::ids::RegionId;
    use flui_interaction::pointer::{MouseRegionCallbacks, MouseTrackerAnnotation};

    let lane_a = InteractionLane::try_new().expect("lane_a");
    let lane_b = InteractionLane::try_new().expect("lane_b");
    let binding = GestureBinding::new();

    let hover_count = Rc::new(Cell::new(0_u32));
    let hover_cb = Rc::clone(&hover_count);
    let foreign_target = lane_b.enter(|| {
        lane_b
            .dispatch_handle()
            .register_mouse_region(MouseRegionCallbacks::default())
            .expect("foreign mouse region")
    });
    let local_target = lane_a.enter(|| {
        lane_a
            .dispatch_handle()
            .register_mouse_region(MouseRegionCallbacks {
                on_hover: Some(Rc::new(move |_, _| hover_cb.set(hover_cb.get() + 1))),
                ..MouseRegionCallbacks::default()
            })
            .expect("local mouse region")
    });

    let region = RegionId::new(42);
    let mut path = HitTestResult::new();
    // Foreign-lane entry shares RegionId(42) and appears first; it must be skipped
    // without blocking the valid local-lane entry or triggering premature dedup.
    path.add(
        HitTestEntry::new(RenderId::new(1))
            .mouse_annotation(MouseTrackerAnnotation::new(region, foreign_target)),
    );
    path.add(
        HitTestEntry::new(RenderId::new(2))
            .mouse_annotation(MouseTrackerAnnotation::new(region, local_target.clone())),
    );
    // Duplicate local entry with the same RegionId(42) must be deduplicated.
    path.add(
        HitTestEntry::new(RenderId::new(3))
            .mouse_annotation(MouseTrackerAnnotation::new(region, local_target)),
    );

    let move_ev = PointerEvent::Move(PointerMove::new(
        PointerSource::new(pointer(9), PointerKind::Mouse),
        PointerButtons::NONE,
        PointerSample::new(
            EventTime::from_nanos(10_000_000),
            PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
        ),
    ));
    lane_a.enter(|| {
        binding.handle_pointer_event(&move_ev, |_| path.clone());
        binding.flush_pending_moves();
    });

    assert_eq!(
        hover_count.get(),
        1,
        "foreign-lane mouse region must be skipped and duplicate RegionId must fire on_hover exactly once"
    );
}
