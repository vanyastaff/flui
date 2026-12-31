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
