//! Recognizer containment, state-machine, reentrancy, and arena gating invariants.

use std::cell::{Cell, RefCell};
use std::num::{NonZeroU8, NonZeroU64};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Axis, Offset, Point};
use flui_foundation::panic::payload_text;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_interaction::binding::GestureBinding;
use flui_interaction::events::{
    PointerButton, PointerButtons, PointerEvent, PointerKind, PointerMove, PointerPosition,
    PointerPress, PointerRelease, PointerSample, PointerSource, TouchpadSwipeEvent,
    TouchpadSwipePhase, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::gesture::{
    ArenaMembership, CancelOutcome, ContactEnd, DoubleTapGestureRecognizer, DragAxis,
    DragGestureRecognizer, DragPointerStrategy, ForcePressGestureRecognizer, GestureArena,
    GestureArenaMember, GestureComposition, GestureContest, GestureDisposition, GestureRecognizer,
    GestureSettings, HoldEnd, HoldGestureRecognizer, LongPressGestureRecognizer, MotionRole,
    MultiTapCount, MultiTapGestureRecognizer, PhysicalEdge, PrimaryContact, SwipeGestureRecognizer,
    SwipeStart, TapAndDragGestureRecognizer, TapGestureRecognizer,
};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::PointerDispatch;
use flui_platform::input::pointer::{Pressure, SwipeOffset};
use flui_platform::{EventTime, GesturePreferences};

fn pid(n: u64) -> PointerId {
    PointerId::new(NonZeroU64::new(n).expect("nonzero pointer"))
}

fn down(id: u64, pos: Offset<f64>) -> PointerEvent {
    make_down_event_for_id(pid(id), pos, PointerKind::Touch).expect("valid down")
}

fn moved(id: u64, pos: Offset<f64>) -> PointerEvent {
    make_move_event_for_id(pid(id), pos, PointerKind::Touch).expect("valid move")
}

fn up(id: u64, pos: Offset<f64>) -> PointerEvent {
    make_up_event_for_id(pid(id), pos, PointerKind::Touch).expect("valid up")
}

fn stamped(mut event: PointerEvent, nanos: u64) -> PointerEvent {
    let time = EventTime::from_nanos(nanos);
    match &mut event {
        PointerEvent::Down(d) => d.sample.time = time,
        PointerEvent::Move(m) => {
            let mut sample = *m.current();
            sample.time = time;
            *m = PointerMove::new(m.pointer, m.buttons, sample).with_modifiers(m.modifiers);
        }
        PointerEvent::Up(u) => u.sample.time = time,
        _ => {}
    }
    event
}

fn with_pressure(mut event: PointerEvent, reading: f32) -> PointerEvent {
    let pressure = Pressure::try_new(reading).expect("valid pressure");
    match &mut event {
        PointerEvent::Down(d) => d.sample.pressure = Some(pressure),
        PointerEvent::Move(m) => {
            let sample = m.current().with_pressure(pressure);
            *m = PointerMove::new(m.pointer, m.buttons, sample).with_modifiers(m.modifiers);
        }
        _ => {}
    }
    event
}

/// Arena member that records accepts/rejects and optionally runs callbacks on accept/reject.
struct ArenaRival {
    accepted: Cell<u32>,
    rejected: Cell<u32>,
    on_accept: RefCell<Option<Box<dyn Fn()>>>,
    on_reject: RefCell<Option<Box<dyn Fn()>>>,
}

impl ArenaRival {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            accepted: Cell::new(0),
            rejected: Cell::new(0),
            on_accept: RefCell::new(None),
            on_reject: RefCell::new(None),
        })
    }
}

impl GestureArenaMember for ArenaRival {
    fn accept_gesture(&self, _: GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
        if let Some(cb) = self.on_accept.borrow_mut().take() {
            cb();
        }
    }

    fn reject_gesture(&self, _: GestureContest) {
        self.rejected.set(self.rejected.get() + 1);
        if let Some(cb) = self.on_reject.borrow_mut().take() {
            cb();
        }
    }
}

/// Clock that delegates to `ManualClock` and runs optional one-shot hooks inside `now()` / `epoch()`.
struct HookClock {
    inner: ManualClock,
    on_now: RefCell<Option<Box<dyn FnMut()>>>,
    on_epoch: RefCell<Option<Box<dyn FnMut()>>>,
}

impl HookClock {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            inner: ManualClock::new(),
            on_now: RefCell::new(None),
            on_epoch: RefCell::new(None),
        })
    }
}

impl std::fmt::Debug for HookClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookClock").finish_non_exhaustive()
    }
}

impl MonotonicClock for HookClock {
    fn now(&self) -> web_time::Instant {
        let hook = self.on_now.borrow_mut().take();
        if let Some(mut hook) = hook {
            hook();
        }
        self.inner.now()
    }

    fn epoch(&self) -> web_time::Instant {
        let hook = self.on_epoch.borrow_mut().take();
        if let Some(mut hook) = hook {
            hook();
        }
        self.inner.epoch()
    }
}

struct CallbackNamedDebugSubscriber<F: Fn() + Send + Sync + 'static>(&'static str, F);

impl<F: Fn() + Send + Sync + 'static> tracing::Subscriber for CallbackNamedDebugSubscriber<F> {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::DEBUG
    }
    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().name() == self.0 {
            (self.1)();
        }
    }
    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

struct PanickingNamedDebugSubscriber(&'static str);

impl tracing::Subscriber for PanickingNamedDebugSubscriber {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::DEBUG
    }
    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        assert_ne!(
            event.metadata().name(),
            self.0,
            "tracing debug subscriber panicked"
        );
    }
    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

// --- Issue #4721: containment & contact lifecycle ------------------------------------------------

#[test]
fn contact_tracing_panics_do_not_drop_held_out_or_replace_first_failure() {
    flui_testing::log_capture::disarm_interest_cache();
    let start_dispatch =
        tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));
    let stop_dispatch =
        tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.stop_tracking"));

    // Subcase A: `Hold` (`begin_with_recovery`) admits over competing rivals when one rival's
    // `on_reject` panics AND `recognizer.start_tracking` panics -> all `HeldOut` rejections are
    // delivered, `on_hold` still fires, and the first panic propagates.
    {
        let arena = GestureArena::new();
        let rival1 = ArenaRival::new();
        *rival1.on_reject.borrow_mut() = Some(Box::new(|| panic!("held-out-rival-panic")));
        let rival2 = ArenaRival::new();
        let d = down(1, Offset::new(10.0, 10.0));
        let _ = arena.add(pid(1), &rival1);
        let _ = arena.add(pid(1), &rival2);

        let held = Rc::new(Cell::new(0_u32));
        let held_cb = Rc::clone(&held);
        let hold = HoldGestureRecognizer::builder(arena)
            .on_hold(move |_| held_cb.set(held_cb.get() + 1))
            .build();
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                hold.add_pointer(PointerDispatch::at_root(&d));
            });
        }))
        .expect_err("first panic must propagate");
        assert_eq!(payload_text(failure.as_ref()), Some("held-out-rival-panic"));
        assert_eq!(rival1.rejected.get(), 1);
        assert_eq!(
            rival2.rejected.get(),
            1,
            "HeldOut rejections must be delivered even when tracing::debug! panics in begin_with_recovery"
        );
        assert_eq!(
            held.get(),
            1,
            "Hold must still announce on_hold after contained begin_with_recovery failures"
        );
    }

    // Subcase B: `finish(Withdrawn)` with a panicking rival in sweep AND panicking tracing::debug!
    // must preserve the rival's first panic instead of replacing it with the tracing panic.
    {
        let arena = GestureArena::new();
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_end(|_| {})
            .build();
        let rival = ArenaRival::new();
        *rival.on_accept.borrow_mut() = Some(Box::new(|| panic!("first-rival-accept")));
        let d = down(1, Offset::new(0.0, 0.0));
        drag.add_pointer(PointerDispatch::at_root(&d));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let u = up(1, Offset::new(0.0, 0.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&stop_dispatch, || {
                drag.handle_event(PointerDispatch::at_root(&u));
            });
        }))
        .expect_err("first rival panic must propagate");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("first-rival-accept"),
            "tracing::debug! panic must not replace the first panic in finish(Withdrawn)"
        );
    }

    // Subcase C: `finish(Contending)` called while already unwinding (from a Drop) when sweep
    // panics must NOT double-panic abort.
    {
        struct FinishOnDrop {
            tap: Rc<TapGestureRecognizer>,
            up_event: PointerEvent,
        }
        impl Drop for FinishOnDrop {
            fn drop(&mut self) {
                self.tap
                    .handle_event(PointerDispatch::at_root(&self.up_event));
            }
        }

        let arena = GestureArena::new();
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(|_| {})
            .build();
        let rival = ArenaRival::new();
        *rival.on_reject.borrow_mut() = Some(Box::new(|| panic!("sweep-during-unwind")));
        let d = down(1, Offset::new(0.0, 0.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let failure = catch_unwind(AssertUnwindSafe(|| {
            let _guard = FinishOnDrop {
                tap: Rc::clone(&tap),
                up_event: up(1, Offset::new(0.0, 0.0)),
            };
            panic!("outer-unwind");
        }))
        .expect_err("outer unwind must propagate without double-panic abort");
        assert_eq!(payload_text(failure.as_ref()), Some("outer-unwind"));
    }

    // Subcase D: `PrimaryContact::begin` directly delivers `HeldOut` rejections before emitting
    // `recognizer.start_tracking`, and preserves the first `HeldOut` panic.
    {
        let arena = GestureArena::new();
        let owner = ArenaRival::new();
        let rival1 = ArenaRival::new();
        *rival1.on_reject.borrow_mut() = Some(Box::new(|| panic!("begin-held-out-first")));
        let rival2 = ArenaRival::new();
        let _e1 = arena.add(pid(1), &rival1);
        let _e2 = arena.add(pid(1), &rival2);
        let contact = PrimaryContact::new(
            ArenaMembership::new(
                arena,
                Rc::downgrade(&owner) as std::rc::Weak<dyn GestureArenaMember>,
            )
            .holding_contact(),
        );
        let d = down(1, Offset::new(5.0, 5.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                let _ = contact.begin(PointerDispatch::at_root(&d), &GestureSettings::default());
            });
        }))
        .expect_err("first HeldOut panic must propagate from PrimaryContact::begin");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("begin-held-out-first"),
            "start_tracking panic must not drop or replace HeldOut panic in PrimaryContact::begin"
        );
        assert_eq!(rival1.rejected.get(), 1);
        assert_eq!(
            rival2.rejected.get(),
            1,
            "all HeldOut rejections must be delivered before start_tracking in PrimaryContact::begin"
        );
        assert!(
            contact.current().is_some(),
            "contact remains admitted after diagnostic panic"
        );
    }

    // Subcase E: `PrimaryContact::finish(ContactEnd::Contending)` preserves sweep's first panic
    // even when `recognizer.stop_tracking` also panics.
    {
        let arena = GestureArena::new();
        let owner = ArenaRival::new();
        let rival = ArenaRival::new();
        *rival.on_reject.borrow_mut() = Some(Box::new(|| panic!("contending-sweep-first")));
        let contact = PrimaryContact::new(ArenaMembership::new(
            arena.clone(),
            Rc::downgrade(&owner) as std::rc::Weak<dyn GestureArenaMember>,
        ));
        let d = down(1, Offset::new(0.0, 0.0));
        contact
            .begin(PointerDispatch::at_root(&d), &GestureSettings::default())
            .expect("admitted");
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&stop_dispatch, || {
                let _ = contact.finish(ContactEnd::Contending);
            });
        }))
        .expect_err("sweep panic must propagate");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("contending-sweep-first"),
            "stop_tracking panic must not replace sweep panic in finish(Contending)"
        );
        assert!(contact.current().is_none());
    }
}

#[test]
fn hold_delivers_on_release_when_contact_end_panics() {
    // Subcase 1: `cancel()` when a competing non-discrete recognizer (`Drag`) panics in
    // `on_cancel` during `contact.cancel()` -> `on_release` still fires while the panic propagates.
    {
        let arena = GestureArena::new();
        let released = Rc::new(Cell::new(0_u32));
        let released_cb = Rc::clone(&released);
        let hold = HoldGestureRecognizer::builder(arena.clone())
            .on_hold(|_| {})
            .on_release(move |_| released_cb.set(released_cb.get() + 1))
            .build();
        let drag = DragGestureRecognizer::builder(arena, DragAxis::Horizontal)
            .on_cancel(|| panic!("hold-cancel-rival"))
            .build();

        let d = down(1, Offset::new(5.0, 5.0));
        drag.add_pointer(PointerDispatch::at_root(&d));
        hold.add_pointer(PointerDispatch::at_root(&d));

        let failure = catch_unwind(AssertUnwindSafe(|| {
            let _ = hold.cancel();
        }))
        .expect_err("rival panic propagates");
        assert_eq!(payload_text(failure.as_ref()), Some("hold-cancel-rival"));
        assert_eq!(
            released.get(),
            1,
            "Hold::cancel must still deliver on_release when contact.cancel panics"
        );
    }

    // Subcase 2: `Up` (`finish(Contending)`) when `contact.finish` panics -> `on_release` fires.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let stop_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.stop_tracking"));
        let arena = GestureArena::new();
        let released = Rc::new(Cell::new(0_u32));
        let released_cb = Rc::clone(&released);
        let hold = HoldGestureRecognizer::builder(arena.clone())
            .on_hold(|_| {})
            .on_release(move |_| released_cb.set(released_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(5.0, 5.0));
        hold.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));

        let u = up(1, Offset::new(5.0, 5.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&stop_dispatch, || {
                hold.handle_event(PointerDispatch::at_root(&u));
            });
        }))
        .expect_err("finish panic propagates");
        assert!(
            payload_text(failure.as_ref())
                .is_some_and(|m| m.contains("tracing debug subscriber panicked"))
        );
        assert_eq!(
            released.get(),
            1,
            "Hold Up must still deliver on_release when contact.finish panics"
        );
    }

    // Subcase 3: `reject_gesture` when `recognizer.reject` diagnostic panics during
    // `contact.withdraw()` -> `on_release(HoldEnd::Yielded)` still fires.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let reject_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.reject"));
        let arena = GestureArena::new();
        let ends = Rc::new(RefCell::new(Vec::new()));
        let ends_cb = Rc::clone(&ends);
        let hold = HoldGestureRecognizer::builder(arena.clone())
            .on_hold(|_| {})
            .on_release(move |end| ends_cb.borrow_mut().push(end))
            .build();
        let rival = ArenaRival::new();
        let rival_membership = ArenaMembership::new(
            arena.clone(),
            Rc::downgrade(&rival) as std::rc::Weak<dyn GestureArenaMember>,
        )
        .with_motion_role(MotionRole::Free);

        let d = down(1, Offset::new(5.0, 5.0));
        hold.add_pointer(PointerDispatch::at_root(&d));
        let rival_entry = rival_membership
            .join(pid(1))
            .expect("rival joins alongside hold");
        arena.close(pid(1));

        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&reject_dispatch, || {
                rival_entry.resolve(GestureDisposition::Accepted);
                arena.drain_deferred_resolutions();
            });
        }))
        .expect_err("reject diagnostic panic propagates");
        assert!(
            payload_text(failure.as_ref())
                .is_some_and(|m| m.contains("tracing debug subscriber panicked"))
        );
        assert_eq!(
            *ends.borrow(),
            [HoldEnd::Yielded],
            "Hold::reject_gesture must still deliver on_release(Yielded) when withdraw panics"
        );
    }

    // Subcase 4: reentrant `hold.add_pointer(down2)` inside a rival's `on_cancel` during
    // `hold.cancel()` must not drop C1's `on_release` or corrupt C2's release.
    {
        let arena = GestureArena::new();
        let ends = Rc::new(RefCell::new(Vec::new()));
        let ends_cb = Rc::clone(&ends);
        let hold = HoldGestureRecognizer::builder(arena.clone())
            .on_hold(|_| {})
            .on_release(move |end| ends_cb.borrow_mut().push(end))
            .build();
        let hold_reenter = Rc::clone(&hold);
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_cancel(move || {
                let d2 = down(2, Offset::new(20.0, 20.0));
                hold_reenter.add_pointer(PointerDispatch::at_root(&d2));
            })
            .build();

        let d1 = down(1, Offset::new(5.0, 5.0));
        drag.add_pointer(PointerDispatch::at_root(&d1));
        hold.add_pointer(PointerDispatch::at_root(&d1));
        assert_eq!(hold.cancel(), CancelOutcome::Cancelled);
        assert_eq!(
            *ends.borrow(),
            [HoldEnd::Cancelled],
            "C1 must still receive HoldEnd::Cancelled even when C2 is admitted reentrantly"
        );

        arena.close(pid(2));
        let u2 = up(2, Offset::new(20.0, 20.0));
        hold.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            *ends.borrow(),
            [HoldEnd::Cancelled, HoldEnd::Lifted],
            "C2 must remain announced and receive HoldEnd::Lifted"
        );
    }
}

#[test]
fn long_press_self_driven_up_in_claiming_delivers_pending_and_does_not_leak() {
    // Subcase A: `LongPress` in `RequireFailure` enters `Claiming` (`won == false`), lifts on `Up`
    // (pushing `PendingLongPressUp`), and then `preferred` rejects -> `LongPress` delivers
    // `on_long_press_start` and does not leak `pending_ups`.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let started = Rc::new(Cell::new(0_u32));
        let started_cb = Rc::clone(&started);
        let long_press = LongPressGestureRecognizer::builder(fallback_arena)
            .on_long_press_start(move |_| started_cb.set(started_cb.get() + 1))
            .build();
        let preferred = ArenaRival::new();

        let d = down(1, Offset::new(10.0, 10.0));
        let pref_entry = preferred_arena.add(pid(1), &preferred);
        long_press.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));

        clock.advance(Duration::from_secs(1));
        arena.poll_deadlines();
        assert_eq!(started.get(), 0, "blocked on preferred in Claiming");

        let u = up(1, Offset::new(10.0, 10.0));
        long_press.handle_event(PointerDispatch::at_root(&u));
        pref_entry.resolve(GestureDisposition::Rejected);
        arena.drain_deferred_resolutions();

        assert_eq!(
            started.get(),
            1,
            "LongPress must deliver on_long_press_start from pending_ups once preferred rejects"
        );
        assert_eq!(
            long_press.cancel(),
            CancelOutcome::Idle,
            "pending_ups must not leak after accept"
        );
    }

    // Subcase B: `LongPress` in `RequireFailure` enters `Claiming`, lifts on `Up`, and `preferred`
    // accepts -> `LongPress` delivers `on_long_press_cancel` from `pending_ups` and does not leak.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let cancelled = Rc::new(Cell::new(0_u32));
        let cancelled_cb = Rc::clone(&cancelled);
        let long_press = LongPressGestureRecognizer::builder(fallback_arena)
            .on_long_press_cancel(move |_| cancelled_cb.set(cancelled_cb.get() + 1))
            .build();
        let preferred = ArenaRival::new();

        let d = down(1, Offset::new(10.0, 10.0));
        let pref_entry = preferred_arena.add(pid(1), &preferred);
        long_press.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));

        clock.advance(Duration::from_secs(1));
        arena.poll_deadlines();

        let u = up(1, Offset::new(10.0, 10.0));
        long_press.handle_event(PointerDispatch::at_root(&u));
        pref_entry.resolve(GestureDisposition::Accepted);
        arena.drain_deferred_resolutions();

        assert_eq!(preferred.accepted.get(), 1);
        assert_eq!(
            cancelled.get(),
            1,
            "LongPress must deliver on_long_press_cancel from pending_ups once preferred accepts"
        );
        assert_eq!(
            long_press.cancel(),
            CancelOutcome::Idle,
            "pending_ups must not leak after reject"
        );
    }

    // Subcase C: synchronous `SelfDriven` sweep inside `Up` in `Claiming` (when the blocking
    // `preferred` member departed before `Up`, so `entry.sweep()` prunes it and resolves the
    // fallback synchronously while `Up` is still on the stack) must deliver `on_long_press_start`
    // and `on_long_press_end` from `pending_ups` AFTER `stop_tracking()`, so `cancel()` returns
    // `Idle` and `add_pointer(down2)` succeeds inside `on_long_press_end`.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let lp_slot: Rc<RefCell<Option<Rc<LongPressGestureRecognizer>>>> = Rc::default();
        let cancel_outcome = Rc::new(Cell::new(None));
        let started = Rc::new(Cell::new(0_u32));
        let ended = Rc::new(Cell::new(0_u32));
        let slot_cb = Rc::clone(&lp_slot);
        let outcome_cb = Rc::clone(&cancel_outcome);
        let started_cb = Rc::clone(&started);
        let ended_cb = Rc::clone(&ended);
        let arena_cb = arena.clone();
        let long_press = LongPressGestureRecognizer::builder(fallback_arena)
            .on_long_press_start(move |_| started_cb.set(started_cb.get() + 1))
            .on_long_press_end(move |_| {
                ended_cb.set(ended_cb.get() + 1);
                if ended_cb.get() == 1
                    && let Some(lp) = slot_cb.borrow().as_ref()
                {
                    outcome_cb.set(Some(lp.cancel()));
                    let d2 = down(2, Offset::new(10.0, 10.0));
                    lp.add_pointer(PointerDispatch::at_root(&d2));
                    arena_cb.close(pid(2));
                }
            })
            .build();
        *lp_slot.borrow_mut() = Some(Rc::clone(&long_press));
        let preferred = ArenaRival::new();

        let d1 = down(1, Offset::new(10.0, 10.0));
        let pref_entry = preferred_arena.add(pid(1), &preferred);
        long_press.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        // Deadline moves LongPress into `Claiming` (blocked on `preferred`).
        clock.advance(Duration::from_secs(1));
        arena.poll_deadlines();
        assert_eq!((started.get(), ended.get()), (0, 0), "still in Claiming");

        // Drop `preferred` without resolving it: `Up`'s own `entry.sweep()` prunes the departed
        // blocker and resolves `long_press` synchronously while `Up` is still on the stack.
        drop(pref_entry);
        drop(preferred);
        let u1 = up(1, Offset::new(10.0, 10.0));
        long_press.handle_event(PointerDispatch::at_root(&u1));

        assert_eq!(
            (started.get(), ended.get()),
            (1, 1),
            "synchronous SelfDriven sweep inside Claiming Up must resolve pending_ups"
        );
        assert_eq!(
            cancel_outcome.get(),
            Some(CancelOutcome::Idle),
            "SelfDriven Claiming Up must call stop_tracking() before entry.sweep()"
        );
        assert_eq!(
            long_press.cancel(),
            CancelOutcome::Cancelled,
            "add_pointer(down2) inside synchronous SelfDriven on_long_press_end must succeed"
        );
    }

    // Subcase D: `Move` slop excursion in `Possible` bows out without abandoning a competing
    // `Drag` in a `SelfDriven` arena; and diagnostic panic inside `begin_with_recovery` still
    // initializes `LongPressState` and arms the deadline.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock));
        let lp = LongPressGestureRecognizer::builder(arena.clone())
            .on_long_press_start(|_| {})
            .build();
        let drag_starts = Rc::new(Cell::new(0_u32));
        let ds_cb = Rc::clone(&drag_starts);
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_start(move |_| ds_cb.set(ds_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(0.0, 0.0));
        lp.add_pointer(PointerDispatch::at_root(&d));
        drag.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        let m = moved(1, Offset::new(40.0, 0.0));
        lp.handle_event(PointerDispatch::at_root(&m));
        drag.handle_event(PointerDispatch::at_root(&m));
        assert_eq!(
            drag_starts.get(),
            1,
            "LongPress slop excursion must bow out without abandoning competing Drag"
        );
    }
    {
        flui_testing::log_capture::disarm_interest_cache();
        let start_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let starts = Rc::new(Cell::new(0_u32));
        let starts_cb = Rc::clone(&starts);
        let lp = LongPressGestureRecognizer::builder(arena.clone())
            .on_long_press_start(move |_| starts_cb.set(starts_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(10.0, 10.0));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                lp.add_pointer(PointerDispatch::at_root(&d));
            });
        }))
        .expect_err("start_tracking panic must propagate");
        arena.close(pid(1));
        arena.drain_deferred_resolutions();
        clock.advance(Duration::from_secs(1));
        arena.poll_deadlines();
        assert_eq!(
            starts.get(),
            1,
            "LongPress must stay synchronized and arm deadline after diagnostic panic in begin_with_recovery"
        );
    }
}

#[test]
fn long_press_up_disarm_deadline_and_clock_epoch_containment() {
    thread_local! {
        static WAKE_HOOK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }
    fn run_wake() {
        let hook = WAKE_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
    }

    // Subcase 1: `disarm_deadline` panics on `Up` after `fire_deadline` (`on_long_press_start`)
    // already panicked -> first panic wins, `on_long_press_end` still delivers, contact finishes.
    {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let window: Rc<dyn flui_platform::PlatformWindow> = Rc::new(
            flui_platform::testing::MockWindow::new()
                .with_size(1.0, 1.0)
                .focused(true)
                .with_redraw_hook(run_wake),
        );
        let wake: Rc<dyn Fn()> = Rc::new(move || window.request_redraw());
        flui_interaction::__runtime::set_pointer_capture_wake(&binding, Rc::downgrade(&wake));
        let arena = binding.arena();
        let ended = Rc::new(Cell::new(0_u32));
        let ended_cb = Rc::clone(&ended);
        let lp = LongPressGestureRecognizer::builder(arena.clone())
            .on_long_press_start(|_| panic!("fire-deadline-first"))
            .on_long_press_end(move |_| ended_cb.set(ended_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(10.0, 10.0));
        lp.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        arena.drain_deferred_resolutions();
        clock.advance(Duration::from_secs(1));

        WAKE_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(|| panic!("disarm-deadline-second")));
        });
        let u = up(1, Offset::new(10.0, 10.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            lp.handle_event(PointerDispatch::at_root(&u));
        }))
        .expect_err("first panic must propagate");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("fire-deadline-first"),
            "disarm_deadline panic must not replace earlier fire_deadline panic"
        );
        assert_eq!(
            ended.get(),
            1,
            "on_long_press_end must still deliver when disarm_deadline panics"
        );
        assert_eq!(lp.cancel(), CancelOutcome::Idle);
        let _ = window;
    }

    // Subcase 2: `MonotonicClock::epoch()` reentrantly calls `cancel()` during `Move`'s
    // `instant_at` (no RefCell BorrowMutError) and panics during `Up`'s `instant_at` after
    // `fire_deadline` panicked (first panic wins).
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let ended = Rc::new(Cell::new(0_u32));
        let ended_cb = Rc::clone(&ended);
        let clock_start = Rc::clone(&clock);
        let lp = LongPressGestureRecognizer::builder(arena.clone())
            .on_long_press_start(move |_| {
                *clock_start.on_epoch.borrow_mut() = Some(Box::new(|| panic!("up-epoch-second")));
                panic!("lp-start-first");
            })
            .on_long_press_end(move |_| ended_cb.set(ended_cb.get() + 1))
            .build();

        let d1 = down(1, Offset::new(10.0, 10.0));
        lp.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        // First `epoch()` call runs inside `clock_for` (`contact.now()`); arm the second call
        // (`contact.instant_at`) to cancel `lp` reentrantly.
        let clock_move = Rc::clone(&clock);
        let lp_reenter = Rc::clone(&lp);
        *clock.on_epoch.borrow_mut() = Some(Box::new(move || {
            let lp_inner = Rc::clone(&lp_reenter);
            *clock_move.on_epoch.borrow_mut() = Some(Box::new(move || {
                let _ = lp_inner.cancel();
            }));
        }));
        let m1 = moved(1, Offset::new(11.0, 10.0));
        lp.handle_event(PointerDispatch::at_root(&m1));
        assert_eq!(
            lp.cancel(),
            CancelOutcome::Idle,
            "reentrant cancel inside clock.epoch() must succeed without BorrowMutError"
        );

        let d2 = down(2, Offset::new(10.0, 10.0));
        lp.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(pid(2));
        arena.drain_deferred_resolutions();
        clock.inner.advance(Duration::from_secs(1));
        let u2 = up(2, Offset::new(10.0, 10.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            lp.handle_event(PointerDispatch::at_root(&u2));
        }))
        .expect_err("first panic must propagate");
        assert_eq!(payload_text(failure.as_ref()), Some("lp-start-first"));
        assert_eq!(ended.get(), 1);
        assert_eq!(lp.cancel(), CancelOutcome::Idle);
    }

    // Subcase 3: reentrant `cancel()` + `add_pointer(down2)` inside `on_long_press_start` during
    // `Up` (`fire_deadline`) must NOT disarm C2's newly armed deadline; and `epoch()` transitioning
    // `Claiming -> Started` during `Move` must deliver `on_long_press_move_update` on that move.
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let lp_slot: Rc<RefCell<Option<Rc<LongPressGestureRecognizer>>>> = Rc::default();
        let starts = Rc::new(Cell::new(0_u32));
        let starts_cb = Rc::clone(&starts);
        let slot_cb = Rc::clone(&lp_slot);
        let arena_cb = arena.clone();
        let lp = LongPressGestureRecognizer::builder(arena.clone())
            .on_long_press_start(move |_| {
                starts_cb.set(starts_cb.get() + 1);
                if starts_cb.get() == 1
                    && let Some(r) = slot_cb.borrow().as_ref()
                {
                    let _ = r.cancel();
                    let d2 = down(2, Offset::new(10.0, 10.0));
                    r.add_pointer(PointerDispatch::at_root(&d2));
                    arena_cb.close(pid(2));
                    arena_cb.drain_deferred_resolutions();
                }
            })
            .build();
        *lp_slot.borrow_mut() = Some(Rc::clone(&lp));

        let d1 = down(1, Offset::new(10.0, 10.0));
        lp.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        arena.drain_deferred_resolutions();
        clock.inner.advance(Duration::from_secs(1));
        let u1 = up(1, Offset::new(10.0, 10.0));
        lp.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(starts.get(), 1);
        // C2's deadline must still be armed and fire after 1s!
        clock.inner.advance(Duration::from_secs(1));
        arena.poll_deadlines();
        assert_eq!(
            starts.get(),
            2,
            "C1 Up must not disarm replacement C2's deadline after fire_deadline"
        );
    }
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let moves = Rc::new(Cell::new(0_u32));
        let moves_cb = Rc::clone(&moves);
        let lp = LongPressGestureRecognizer::builder(fallback_arena)
            .on_long_press_move_update(move |_| moves_cb.set(moves_cb.get() + 1))
            .build();
        let preferred = ArenaRival::new();

        let d1 = down(1, Offset::new(10.0, 10.0));
        let pref_entry = preferred_arena.add(pid(1), &preferred);
        lp.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        clock.inner.advance(Duration::from_secs(1));
        arena.poll_deadlines();

        // First `epoch()` is in `clock_for`; second `epoch()` is in `instant_at` where we reject
        // `preferred`, transitioning `Claiming -> Started` before `Move` reads `state.phase`.
        let clock_move = Rc::clone(&clock);
        let arena_move = arena;
        *clock.on_epoch.borrow_mut() = Some(Box::new(move || {
            let entry = pref_entry.clone();
            let arena_inner = arena_move.clone();
            *clock_move.on_epoch.borrow_mut() = Some(Box::new(move || {
                entry.resolve(GestureDisposition::Rejected);
                arena_inner.drain_deferred_resolutions();
            }));
        }));
        let m1 = moved(1, Offset::new(15.0, 10.0));
        lp.handle_event(PointerDispatch::at_root(&m1));
        assert_eq!(
            moves.get(),
            1,
            "Move must re-read state.phase after instant_at so Started delivers on_long_press_move_update"
        );
    }
}

#[test]
fn double_tap_waiting_add_pointer_preserves_first_failure_across_clock_panic() {
    flui_testing::log_capture::disarm_interest_cache();
    let start_dispatch =
        tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));

    // Subcase 1: `retire_attempt` panics, then `contact.begin` panics on `start_tracking` ->
    // first panic propagates AND `DoubleTap` initializes `FirstDown` instead of wedging.
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let doubled = Rc::new(Cell::new(0_u32));
        let doubled_cb = Rc::clone(&doubled);
        let dt = DoubleTapGestureRecognizer::builder(arena.clone())
            .on_double_tap(move |_| doubled_cb.set(doubled_cb.get() + 1))
            .on_double_tap_cancel(|_| {
                panic!("first-cancel-panic");
            })
            .build();

        let d1 = down(1, Offset::new(0.0, 0.0));
        dt.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let u1 = up(1, Offset::new(0.0, 0.0));
        dt.handle_event(PointerDispatch::at_root(&u1));

        let d2 = down(2, Offset::new(500.0, 500.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                dt.add_pointer(PointerDispatch::at_root(&d2));
            });
        }))
        .expect_err("first panic must propagate");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("first-cancel-panic"),
            "contact.begin panic must not replace earlier retire_attempt panic"
        );
        arena.close(pid(2));
        // DoubleTap must be in FirstDown for pointer 2 (not wedged in Ready with an occupied contact).
        let u2 = up(2, Offset::new(500.0, 500.0));
        dt.handle_event(PointerDispatch::at_root(&u2));
        clock.inner.advance(Duration::from_millis(80));
        let d3 = down(3, Offset::new(500.0, 500.0));
        dt.add_pointer(PointerDispatch::at_root(&d3));
        arena.close(pid(3));
        let u3 = up(3, Offset::new(500.0, 500.0));
        dt.handle_event(PointerDispatch::at_root(&u3));
        assert_eq!(
            doubled.get(),
            1,
            "DoubleTap must not wedge after diagnostic panic inside contact.begin"
        );
    }

    // Subcase 2: `PointerKind::Mouse` with `double_click_interval` (`double_tap_uses_down_time`)
    // where `clock.on_now` panics during `contact.now()` after `retire_attempt` panicked.
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let prefs =
            GesturePreferences::default().with_double_click_interval(Duration::from_millis(500));
        let settings =
            GestureSettings::resolve_preferences(&GestureSettings::default(), &prefs, None)
                .expect("valid settings");
        let dt = DoubleTapGestureRecognizer::builder(arena.clone())
            .settings(settings)
            .on_double_tap(|_| {})
            .on_double_tap_cancel(|_| panic!("mouse-retire-first"))
            .build();

        let d1 = make_down_event_for_id(pid(1), Offset::new(0.0, 0.0), PointerKind::Mouse)
            .expect("mouse down");
        dt.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let u1 = make_up_event_for_id(pid(1), Offset::new(0.0, 0.0), PointerKind::Mouse)
            .expect("mouse up");
        dt.handle_event(PointerDispatch::at_root(&u1));

        // First `now()` read checks the Waiting timeout; arm the second `now()` (down_time) to panic.
        let clock_inner = Rc::clone(&clock);
        *clock.on_now.borrow_mut() = Some(Box::new(move || {
            *clock_inner.on_now.borrow_mut() = Some(Box::new(|| panic!("mouse-down-clock-second")));
        }));
        let d2 = make_down_event_for_id(pid(2), Offset::new(500.0, 500.0), PointerKind::Mouse)
            .expect("mouse down");
        let failure = catch_unwind(AssertUnwindSafe(|| {
            dt.add_pointer(PointerDispatch::at_root(&d2));
        }))
        .expect_err("first panic must propagate");
        assert_eq!(
            payload_text(failure.as_ref()),
            Some("mouse-retire-first"),
            "mouse down_time clock panic must not replace retire_attempt panic"
        );
    }

    // Subcase 3: reentrant `dt.cancel()` inside `recognizer.stop_tracking` during `Waiting`
    // `contact.finish(ContactEnd::Contending)` must NOT enter `SecondDown` or fire `on_double_tap_down`.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let second_downs = Rc::new(Cell::new(0_u32));
        let sd_cb = Rc::clone(&second_downs);
        let dt = DoubleTapGestureRecognizer::builder(arena.clone())
            .on_double_tap(|_| {})
            .on_double_tap_down(move |_| sd_cb.set(sd_cb.get() + 1))
            .build();

        let d1 = down(1, Offset::new(0.0, 0.0));
        dt.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let u1 = up(1, Offset::new(0.0, 0.0));
        dt.handle_event(PointerDispatch::at_root(&u1));
        clock.advance(Duration::from_millis(80));

        thread_local! {
            static CANCEL_DT: RefCell<Option<Rc<DoubleTapGestureRecognizer>>> = const { RefCell::new(None) };
        }
        CANCEL_DT.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&dt)));
        let cancel_on_stop = tracing::Dispatch::new(CallbackNamedDebugSubscriber(
            "recognizer.stop_tracking",
            || {
                let target = CANCEL_DT.with(|slot| slot.borrow_mut().take());
                if let Some(target) = target {
                    let _ = target.cancel();
                }
            },
        ));
        let d2 = down(2, Offset::new(0.0, 0.0));
        tracing::dispatcher::with_default(&cancel_on_stop, || {
            dt.add_pointer(PointerDispatch::at_root(&d2));
        });
        assert_eq!(
            second_downs.get(),
            0,
            "cancelled first tap must not turn pointer 2 into SecondDown"
        );

        // Replacement waiting attempt C3 installed during C1's `finish` must NOT be destroyed by
        // C1's stale `add_pointer(d2)`.
        let d_a = down(10, Offset::new(0.0, 0.0));
        dt.add_pointer(PointerDispatch::at_root(&d_a));
        arena.close(pid(10));
        let u_a = up(10, Offset::new(0.0, 0.0));
        dt.handle_event(PointerDispatch::at_root(&u_a));
        clock.advance(Duration::from_millis(80));

        thread_local! {
            static REPLACE_DT: RefCell<Option<(Rc<DoubleTapGestureRecognizer>, GestureArena)>> = const { RefCell::new(None) };
        }
        REPLACE_DT.with(|slot| *slot.borrow_mut() = Some((Rc::clone(&dt), arena.clone())));
        let replace_on_stop = tracing::Dispatch::new(CallbackNamedDebugSubscriber(
            "recognizer.stop_tracking",
            || {
                let target = REPLACE_DT.with(|slot| slot.borrow_mut().take());
                if let Some((target, arena_inner)) = target {
                    let _ = target.cancel();
                    let d_c3 = down(30, Offset::new(100.0, 100.0));
                    target.add_pointer(PointerDispatch::at_root(&d_c3));
                    arena_inner.close(pid(30));
                    let u_c3 = up(30, Offset::new(100.0, 100.0));
                    target.handle_event(PointerDispatch::at_root(&u_c3));
                }
            },
        ));
        let d_b = down(20, Offset::new(0.0, 0.0));
        tracing::dispatcher::with_default(&replace_on_stop, || {
            dt.add_pointer(PointerDispatch::at_root(&d_b));
        });
        assert_eq!(
            dt.cancel(),
            CancelOutcome::Cancelled,
            "C3 waiting attempt installed during C1 finish must not be retired by C1's add_pointer"
        );
    }

    // Subcase 4: `FirstDown` `Up` does not perform a second clock read after `entry.hold()`, and
    // `Move` slop excursion bows out without abandoning competing `Drag` in `SelfDriven` arena.
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let dt = DoubleTapGestureRecognizer::builder(arena.clone())
            .on_double_tap(|_| {})
            .build();
        let drag_starts = Rc::new(Cell::new(0_u32));
        let ds_cb = Rc::clone(&drag_starts);
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_start(move |_| ds_cb.set(ds_cb.get() + 1))
            .build();

        let d1 = down(1, Offset::new(0.0, 0.0));
        dt.add_pointer(PointerDispatch::at_root(&d1));
        drag.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let m1 = moved(1, Offset::new(40.0, 0.0));
        dt.handle_event(PointerDispatch::at_root(&m1));
        drag.handle_event(PointerDispatch::at_root(&m1));
        assert_eq!(
            drag_starts.get(),
            1,
            "DoubleTap slop excursion must bow out without abandoning competing Drag"
        );
        let _ = drag.cancel();

        // Single clock read on FirstDown Up: arm a second read to panic and ensure it never fires.
        let d2 = down(2, Offset::new(0.0, 0.0));
        dt.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(pid(2));
        let clock_inner = Rc::clone(&clock);
        *clock.on_now.borrow_mut() = Some(Box::new(move || {
            *clock_inner.on_now.borrow_mut() = Some(Box::new(|| panic!("unexpected-second-now")));
        }));
        let u2 = up(2, Offset::new(0.0, 0.0));
        dt.handle_event(PointerDispatch::at_root(&u2));
        *clock.on_now.borrow_mut() = None;
    }
}

// --- Issue #4722: tap, tap_and_drag, multi_tap ---------------------------------------------------

#[test]
fn tap_cancel_lifted_entry_and_cancel_inside_up_and_buttons() {
    // Subcase A: `Tap::cancel()` on a lifted sequence held in a SelfDriven arena must
    // synchronously withdraw/abandon its arena entry before `tap` is dropped.
    {
        let arena = GestureArena::new();
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(|_| {})
            .build();
        let rival = ArenaRival::new();
        let d = down(1, Offset::new(10.0, 10.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        let rival_entry = arena.add(pid(1), &rival);
        rival_entry.hold();
        arena.close(pid(1));

        let u = up(1, Offset::new(10.0, 10.0));
        tap.handle_event(PointerDispatch::at_root(&u));
        assert_eq!(rival.rejected.get(), 0, "still contested while tap lives");

        // Cancel tap while `tap` itself is still alive: its lifted sequence's arena entry must
        // be withdrawn synchronously (in SelfDriven, abandoning the contest immediately).
        assert_eq!(tap.cancel(), CancelOutcome::Cancelled);
        assert_eq!(
            rival.rejected.get(),
            1,
            "tap.cancel() must synchronously withdraw the lifted sequence's arena entry"
        );
    }

    // Subcase B: calling `tap.cancel()` inside `on_tap_up` suppresses `on_tap` without firing
    // `on_tap_cancel`, and calling `tap.cancel()` inside `on_tap` returns `Idle` without firing
    // `on_tap_cancel`.
    {
        let arena = GestureArena::new();
        let tap_slot: Rc<RefCell<Option<Rc<TapGestureRecognizer>>>> = Rc::default();
        let up_fired = Rc::new(Cell::new(0_u32));
        let cancel_fired = Rc::new(Cell::new(0_u32));
        let tap_fired = Rc::new(Cell::new(0_u32));

        let slot_up = Rc::clone(&tap_slot);
        let uf = Rc::clone(&up_fired);
        let cf = Rc::clone(&cancel_fired);
        let tf = Rc::clone(&tap_fired);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap_down(|_| {})
            .on_tap_up(move |_| {
                uf.set(uf.get() + 1);
                if let Some(t) = slot_up.borrow().as_ref() {
                    let _ = t.cancel();
                }
            })
            .on_tap(move |_| tf.set(tf.get() + 1))
            .on_tap_cancel(move |_| cf.set(cf.get() + 1))
            .build();
        *tap_slot.borrow_mut() = Some(Rc::clone(&tap));

        let d = down(1, Offset::new(10.0, 10.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        let u = up(1, Offset::new(10.0, 10.0));
        tap.handle_event(PointerDispatch::at_root(&u));

        assert_eq!(up_fired.get(), 1, "on_tap_up must have executed");
        assert_eq!(
            tap_fired.get(),
            0,
            "cancel inside on_tap_up still suppresses on_tap"
        );
        assert_eq!(
            cancel_fired.get(),
            0,
            "on_tap_cancel must not fire when cancel() is called inside on_tap_up"
        );
    }
    {
        let arena = GestureArena::new();
        let tap_slot: Rc<RefCell<Option<Rc<TapGestureRecognizer>>>> = Rc::default();
        let cancel_outcome = Rc::new(Cell::new(None));
        let cancel_fired = Rc::new(Cell::new(0_u32));

        let slot_tap = Rc::clone(&tap_slot);
        let out_tap = Rc::clone(&cancel_outcome);
        let cf = Rc::clone(&cancel_fired);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap_down(|_| {})
            .on_tap(move |_| {
                if let Some(t) = slot_tap.borrow().as_ref() {
                    out_tap.set(Some(t.cancel()));
                }
            })
            .on_tap_cancel(move |_| cf.set(cf.get() + 1))
            .build();
        *tap_slot.borrow_mut() = Some(Rc::clone(&tap));

        let d = down(1, Offset::new(10.0, 10.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        let u = up(1, Offset::new(10.0, 10.0));
        tap.handle_event(PointerDispatch::at_root(&u));

        assert_eq!(
            cancel_outcome.get(),
            Some(CancelOutcome::Idle),
            "cancel inside on_tap must return Idle"
        );
        assert_eq!(
            cancel_fired.get(),
            0,
            "on_tap_cancel must not fire when cancel() is called inside on_tap"
        );
    }

    // Subcase C: `on_tap_move` must NOT fire for Secondary button moves.
    {
        let arena = GestureArena::new();
        let moves = Rc::new(Cell::new(0_u32));
        let moves_cb = Rc::clone(&moves);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap_move(move |_| moves_cb.set(moves_cb.get() + 1))
            .on_secondary_tap(|_| {})
            .build();

        let source = PointerSource::new(pid(1), PointerKind::Mouse);
        let sec_down = PointerEvent::Down(PointerPress::new(
            source,
            PointerButton::SECONDARY,
            PointerButtons::NONE.with(PointerButton::SECONDARY),
            PointerSample::new(
                EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("pos"),
            ),
        ));
        let sec_move = PointerEvent::Move(PointerMove::new(
            source,
            PointerButtons::NONE.with(PointerButton::SECONDARY),
            PointerSample::new(
                EventTime::from_nanos(2_000_000),
                PointerPosition::try_new(Point::new(11.0, 10.0)).expect("pos"),
            ),
        ));
        tap.add_pointer(PointerDispatch::at_root(&sec_down));
        arena.close(pid(1));
        tap.handle_event(PointerDispatch::at_root(&sec_move));
        assert_eq!(
            moves.get(),
            0,
            "on_tap_move must only fire for Primary button contacts, not Secondary"
        );
    }

    // Subcase D: `Up` with an unsupported button (`BACK`) must cancel the sequence and clear
    // `sequences.current` so a subsequent `Down` succeeds.
    {
        let arena = GestureArena::new();
        let taps = Rc::new(Cell::new(0_u32));
        let taps_cb = Rc::clone(&taps);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(move |_| taps_cb.set(taps_cb.get() + 1))
            .build();

        let source = PointerSource::new(pid(1), PointerKind::Mouse);
        let prim_down = PointerEvent::Down(PointerPress::new(
            source,
            PointerButton::PRIMARY,
            PointerButtons::NONE.with(PointerButton::PRIMARY),
            PointerSample::new(
                EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("pos"),
            ),
        ));
        let back_up = PointerEvent::Up(PointerRelease::new(
            source,
            PointerButton::BACK,
            PointerButtons::NONE,
            PointerSample::new(
                EventTime::from_nanos(2_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("pos"),
            ),
        ));
        tap.add_pointer(PointerDispatch::at_root(&prim_down));
        arena.close(pid(1));
        tap.handle_event(PointerDispatch::at_root(&back_up));

        // Next tap on pointer 2 must work (not wedged by `sequences.current == Some(old)`).
        let d2 = down(2, Offset::new(10.0, 10.0));
        tap.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(pid(2));
        let u2 = up(2, Offset::new(10.0, 10.0));
        tap.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            taps.get(),
            1,
            "unsupported-button Up must clear sequences.current so later taps work"
        );
    }

    // Subcase E: `Move` slop excursion in a `SelfDriven` arena bows out without abandoning a
    // competing `DragGestureRecognizer`.
    {
        let arena = GestureArena::new();
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(|_| {})
            .build();
        let drag_starts = Rc::new(Cell::new(0_u32));
        let ds_cb = Rc::clone(&drag_starts);
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_start(move |_| ds_cb.set(ds_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(0.0, 0.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        drag.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        let m = moved(1, Offset::new(40.0, 0.0));
        tap.handle_event(PointerDispatch::at_root(&m));
        drag.handle_event(PointerDispatch::at_root(&m));
        assert_eq!(
            drag_starts.get(),
            1,
            "Tap slop excursion must bow out without abandoning competing Drag"
        );
    }

    // Subcase F: `Up` after `Tap` already won under a panicking `recognizer.stop_tracking`
    // subscriber still delivers `on_tap_up`/`on_tap` and does not leak the sequence.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let stop_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.stop_tracking"));
        let arena = GestureArena::new();
        let taps = Rc::new(Cell::new(0_u32));
        let cancels = Rc::new(Cell::new(0_u32));
        let taps_cb = Rc::clone(&taps);
        let cancels_cb = Rc::clone(&cancels);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap_down(|_| {})
            .on_tap(move |_| taps_cb.set(taps_cb.get() + 1))
            .on_tap_cancel(move |_| cancels_cb.set(cancels_cb.get() + 1))
            .build();

        let d = down(1, Offset::new(10.0, 10.0));
        tap.add_pointer(PointerDispatch::at_root(&d));
        arena.close(pid(1));
        let u = up(1, Offset::new(10.0, 10.0));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&stop_dispatch, || {
                tap.handle_event(PointerDispatch::at_root(&u));
            });
        }))
        .expect_err("stop_tracking panic must propagate");
        assert!(
            payload_text(failure.as_ref())
                .is_some_and(|m| m.contains("tracing debug subscriber panicked"))
        );
        assert_eq!(taps.get(), 1, "accepted tap must still deliver on_tap");
        assert_eq!(
            tap.cancel(),
            CancelOutcome::Idle,
            "TapSequence must not leak after contact.finish panic"
        );
        assert_eq!(cancels.get(), 0);
    }
}

#[test]
fn tap_and_drag_retires_contact_before_terminal_notices_and_keeps_ready_clean() {
    // Subcase 1: `cancel()` inside `on_tap_up` returns `Idle`, fires no `on_cancel`, and keeps
    // `last_tap` for consecutive tap counting.
    {
        let arena = GestureArena::new();
        let rec_slot: Rc<RefCell<Option<Rc<TapAndDragGestureRecognizer>>>> = Rc::default();
        let cancel_outcome = Rc::new(Cell::new(None));
        let cancel_fired = Rc::new(Cell::new(0_u32));
        let tap_counts = Rc::new(RefCell::new(Vec::new()));

        let slot_up = Rc::clone(&rec_slot);
        let out_up = Rc::clone(&cancel_outcome);
        let cf = Rc::clone(&cancel_fired);
        let tc = Rc::clone(&tap_counts);
        let rec = TapAndDragGestureRecognizer::builder(arena.clone())
            .on_tap_down(|_| {})
            .on_tap_up(move |d| {
                tc.borrow_mut().push(d.consecutive_tap_count);
                if d.consecutive_tap_count == 1
                    && let Some(r) = slot_up.borrow().as_ref()
                {
                    out_up.set(Some(r.cancel()));
                }
            })
            .on_cancel(move || cf.set(cf.get() + 1))
            .build();
        *rec_slot.borrow_mut() = Some(Rc::clone(&rec));

        let d1 = down(1, Offset::new(10.0, 10.0));
        rec.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let u1 = up(1, Offset::new(10.0, 10.0));
        rec.handle_event(PointerDispatch::at_root(&u1));

        assert_eq!(
            cancel_outcome.get(),
            Some(CancelOutcome::Idle),
            "contact must already be retired before on_tap_up runs"
        );
        assert_eq!(
            cancel_fired.get(),
            0,
            "cancel inside on_tap_up must not fire spurious on_cancel"
        );

        let d2 = down(2, Offset::new(10.0, 10.0));
        rec.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(pid(2));
        let u2 = up(2, Offset::new(10.0, 10.0));
        rec.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            *tap_counts.borrow(),
            [1, 2],
            "idle cancel inside on_tap_up must preserve last_tap for double-tap chaining"
        );
    }

    // Subcase 2: reentrantly starting Sequence 2 (`add_pointer` + `close`) inside Sequence 1's
    // `on_tap_up` must NOT have Sequence 2's `tap_down_delivered` clobbered when Sequence 1's
    // `finish()` exits its loop.
    {
        let arena = GestureArena::new();
        let rec_slot: Rc<RefCell<Option<Rc<TapAndDragGestureRecognizer>>>> = Rc::default();
        let downs = Rc::new(Cell::new(0_u32));
        let cancels = Rc::new(Cell::new(0_u32));
        let downs_cb = Rc::clone(&downs);
        let cancels_cb = Rc::clone(&cancels);
        let slot_up = Rc::clone(&rec_slot);
        let arena_up = arena.clone();
        let rec = TapAndDragGestureRecognizer::builder(arena.clone())
            .on_tap_down(move |_| downs_cb.set(downs_cb.get() + 1))
            .on_tap_up(move |d| {
                if d.consecutive_tap_count == 1
                    && let Some(r) = slot_up.borrow().as_ref()
                {
                    let d2 = down(2, Offset::new(10.0, 10.0));
                    r.add_pointer(PointerDispatch::at_root(&d2));
                    arena_up.close(pid(2));
                    arena_up.drain_deferred_resolutions();
                }
            })
            .on_cancel(move || cancels_cb.set(cancels_cb.get() + 1))
            .build();
        *rec_slot.borrow_mut() = Some(Rc::clone(&rec));

        let d1 = down(1, Offset::new(10.0, 10.0));
        rec.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let u1 = up(1, Offset::new(10.0, 10.0));
        rec.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(downs.get(), 2, "Sequence 2 must have delivered on_tap_down");

        assert_eq!(rec.cancel(), CancelOutcome::Cancelled);
        assert_eq!(
            cancels.get(),
            1,
            "Sequence 2's tap_down_delivered must survive Sequence 1's finish() exit"
        );
    }

    // Subcase 3: diagnostic panic inside `contact.begin` during `add_pointer` still initializes
    // `TapDragState` so the contact completes instead of wedging.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let start_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));
        let arena = GestureArena::new();
        let ups = Rc::new(Cell::new(0_u32));
        let ups_cb = Rc::clone(&ups);
        let rec = TapAndDragGestureRecognizer::builder(arena.clone())
            .on_tap_up(move |_| ups_cb.set(ups_cb.get() + 1))
            .build();

        let d1 = down(1, Offset::new(10.0, 10.0));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                rec.add_pointer(PointerDispatch::at_root(&d1));
            });
        }))
        .expect_err("start_tracking panic must propagate");
        arena.close(pid(1));
        let u1 = up(1, Offset::new(10.0, 10.0));
        rec.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(
            ups.get(),
            1,
            "TapAndDrag must stay synchronized after diagnostic panic in contact.begin"
        );
    }
}

#[test]
fn multi_tap_non_recognition_does_not_abandon_rivals_in_self_driven_arena() {
    // Subcase A: Early `Up` (Finger 1 lifts before Finger 2 arrives) must let competing Tap win.
    {
        let arena = GestureArena::new();
        let multi = MultiTapGestureRecognizer::builder(arena.clone(), MultiTapCount::TWO)
            .on_multi_tap(|_| {})
            .build();
        let taps = Rc::new(Cell::new(0_u32));
        let taps_cb = Rc::clone(&taps);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(move |_| taps_cb.set(taps_cb.get() + 1))
            .build();

        let d1 = down(1, Offset::new(10.0, 10.0));
        multi.add_pointer(PointerDispatch::at_root(&d1));
        tap.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        let u1 = up(1, Offset::new(10.0, 10.0));
        multi.handle_event(PointerDispatch::at_root(&u1));
        tap.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(
            taps.get(),
            1,
            "MultiTap early Up must bow out without abandoning competing Tap"
        );
    }

    // Subcase B: Timeout (`poll_deadline`) must let competing member win.
    {
        let clock = ManualClock::new();
        let arena = GestureArena::with_clock(Rc::new(clock.clone()));
        let multi = MultiTapGestureRecognizer::builder(arena.clone(), MultiTapCount::TWO)
            .on_multi_tap(|_| {})
            .build();
        let rival = ArenaRival::new();

        let d1 = down(1, Offset::new(10.0, 10.0));
        multi.add_pointer(PointerDispatch::at_root(&d1));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        clock.advance(Duration::from_millis(200));
        arena.poll_deadlines();
        arena.drain_deferred_resolutions();
        assert_eq!(
            rival.accepted.get(),
            1,
            "MultiTap timeout must bow out without abandoning competing member"
        );
        assert_eq!(rival.rejected.get(), 0);
    }
}

// --- Issue #4723: force_press, drag, swipe -------------------------------------------------------

#[test]
fn force_press_up_in_claiming_withdraws_and_sample_now_reentry_guards_current() {
    // Subcase A: `Up` in `ForcePressPhase::Claiming` (unaccepted) must withdraw so competing Tap
    // wins instead of ForcePress winning sweep with zero callbacks.
    {
        let arena = GestureArena::new();
        let fp_starts = Rc::new(Cell::new(0_u32));
        let fp_cb = Rc::clone(&fp_starts);
        let fp = ForcePressGestureRecognizer::builder(arena.clone())
            .on_start(move |_| fp_cb.set(fp_cb.get() + 1))
            .build();
        let taps = Rc::new(Cell::new(0_u32));
        let taps_cb = Rc::clone(&taps);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(move |_| taps_cb.set(taps_cb.get() + 1))
            .build();

        let d1 = with_pressure(down(1, Offset::new(10.0, 10.0)), 0.2);
        fp.add_pointer(PointerDispatch::at_root(&d1));
        tap.add_pointer(PointerDispatch::at_root(&d1));
        // Arena is still open while pressure crosses start -> ForcePress enters `Claiming` with
        // `won == false`.
        let m1 = with_pressure(moved(1, Offset::new(10.0, 10.0)), 0.7);
        fp.handle_event(PointerDispatch::at_root(&m1));
        tap.handle_event(PointerDispatch::at_root(&m1));
        // Now close arena (or lift immediately): ForcePress is Claiming and not won; on Up it
        // must withdraw (`ContactEnd::Withdrawn`), letting `tap` win!
        let u1 = up(1, Offset::new(10.0, 10.0));
        fp.handle_event(PointerDispatch::at_root(&u1));
        tap.handle_event(PointerDispatch::at_root(&u1));
        arena.close(pid(1));
        arena.drain_deferred_resolutions();

        assert_eq!(fp_starts.get(), 0);
        assert_eq!(
            taps.get(),
            1,
            "unaccepted Claiming ForcePress must withdraw on Up so competing Tap wins"
        );
    }

    // Subcase B: clock `sample_now()` re-entrantly cancels C1 and begins C2 during `handle_sample`
    // -> C2 must NOT be withdrawn by C1's slop!
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let fp_starts = Rc::new(Cell::new(0_u32));
        let fp_cb = Rc::clone(&fp_starts);
        let fp = ForcePressGestureRecognizer::builder(arena.clone())
            .on_start(move |_| fp_cb.set(fp_cb.get() + 1))
            .build();

        let d1 = with_pressure(down(1, Offset::new(0.0, 0.0)), 0.2);
        fp.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        let fp_reenter = Rc::clone(&fp);
        let arena_reenter = arena;
        *clock.on_now.borrow_mut() = Some(Box::new(move || {
            let _ = fp_reenter.cancel();
            let d2 = with_pressure(down(2, Offset::new(500.0, 500.0)), 0.2);
            fp_reenter.add_pointer(PointerDispatch::at_root(&d2));
            arena_reenter.close(pid(2));
        }));
        // Move C1 far from C1's origin (exceeds C1 slop, matches C2's position): if `handle_sample`
        // fails to recheck `is_current(contact.id)` after `sample_now()`, it will withdraw C2!
        let m1 = with_pressure(moved(1, Offset::new(500.0, 500.0)), 0.2);
        fp.handle_event(PointerDispatch::at_root(&m1));

        // Now press C2 to start_pressure -> C2 must still be alive and start!
        let m2 = with_pressure(moved(2, Offset::new(500.0, 500.0)), 0.7);
        fp.handle_event(PointerDispatch::at_root(&m2));
        assert_eq!(
            fp_starts.get(),
            1,
            "reentrant C2 admitted during sample_now() must not be withdrawn by stale C1 sample"
        );
    }

    // Subcase C: diagnostic panic inside `begin_with_recovery` during `add_pointer` still
    // initializes `ForcePressState` so subsequent pressure starts the gesture instead of wedging.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let start_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));
        let arena = GestureArena::new();
        let fp_starts = Rc::new(Cell::new(0_u32));
        let fp_cb = Rc::clone(&fp_starts);
        let fp = ForcePressGestureRecognizer::builder(arena.clone())
            .on_start(move |_| fp_cb.set(fp_cb.get() + 1))
            .build();

        let d = with_pressure(down(1, Offset::new(10.0, 10.0)), 0.2);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                fp.add_pointer(PointerDispatch::at_root(&d));
            });
        }))
        .expect_err("start_tracking panic must propagate");
        arena.close(pid(1));
        let m = with_pressure(moved(1, Offset::new(10.0, 10.0)), 0.7);
        fp.handle_event(PointerDispatch::at_root(&m));
        assert_eq!(
            fp_starts.get(),
            1,
            "ForcePress must stay synchronized after diagnostic panic in begin_with_recovery"
        );
    }
}

#[test]
fn drag_continue_with_remaining_up_does_not_abandon_unaccepted_secondary_contact() {
    // Subcase 1: completing Finger 1 withdraws unaccepted Finger 2 instead of abandoning its arena.
    {
        let arena = GestureArena::new();
        let ended = Rc::new(Cell::new(0_u32));
        let ended_cb = Rc::clone(&ended);
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .pointer_strategy(DragPointerStrategy::ContinueWithRemaining)
            .on_end(move |_| ended_cb.set(ended_cb.get() + 1))
            .build();

        // Finger 1 wins drag.
        let d1 = down(1, Offset::new(0.0, 0.0));
        drag.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        let m1 = moved(1, Offset::new(40.0, 0.0));
        drag.handle_event(PointerDispatch::at_root(&m1));

        // Finger 2 joins alongside a competing member while arena 2 is still open (`accepted == false`).
        let rival = ArenaRival::new();
        let d2 = down(2, Offset::new(0.0, 0.0));
        drag.add_pointer(PointerDispatch::at_root(&d2));
        let _e2 = arena.add(pid(2), &rival);

        // Finger 1 lifts (`Up`): drag completes. Finger 2 was never accepted, so drag must withdraw
        // Finger 2 (NOT abandon Finger 2's arena!).
        let u1 = up(1, Offset::new(40.0, 0.0));
        drag.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(ended.get(), 1);
        assert_eq!(
            rival.rejected.get(),
            0,
            "completing Finger 1 must not abandon Finger 2's competing member"
        );
        arena.close(pid(2));
        arena.drain_deferred_resolutions();
        assert_eq!(
            rival.accepted.get(),
            1,
            "Finger 2's competing member must win once drag withdrew Finger 2"
        );
    }

    // Subcase 2: unaccepted active `Drag` lifting on `Up` (`ContactEnd::Withdrawn`) sweeps a
    // competing rival in a closed `SelfDriven` arena so the rival wins.
    {
        let arena = GestureArena::new();
        let drag = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_end(|_| {})
            .build();
        let rival = ArenaRival::new();
        let d1 = down(1, Offset::new(0.0, 0.0));
        drag.add_pointer(PointerDispatch::at_root(&d1));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let u1 = up(1, Offset::new(0.0, 0.0));
        drag.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(
            rival.accepted.get(),
            1,
            "unaccepted active Drag Up must withdraw and sweep the SelfDriven arena for its rival"
        );
        assert_eq!(rival.rejected.get(), 0);
    }
}

#[test]
fn swipe_failed_admit_preserves_released_and_overflow_preserves_edge_direction() {
    // Subcase A: `Swipe` in `SwipeState::Released` awaiting arena verdict; a new `Down` that fails
    // `contact.begin()` (arena closed) must NOT destroy the pending Released swipe!
    {
        let arena = GestureArena::new();
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let swipes = Rc::new(Cell::new(0_u32));
        let swipes_cb = Rc::clone(&swipes);
        let swipe =
            SwipeGestureRecognizer::builder(fallback_arena, SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(move |_| swipes_cb.set(swipes_cb.get() + 1))
                .build();
        let rival = ArenaRival::new();

        let d1 = stamped(down(1, Offset::new(0.0, 10.0)), 100_000_000);
        let rival_entry = preferred_arena.add(pid(1), &rival);
        rival_entry.hold();
        swipe.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        for i in 1..=5_u64 {
            let m = stamped(
                moved(1, Offset::new((i as f64) * 20.0, 10.0)),
                100_000_000 + i * 16_000_000,
            );
            swipe.handle_event(PointerDispatch::at_root(&m));
        }
        let u1 = stamped(up(1, Offset::new(100.0, 10.0)), 196_000_000);
        swipe.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(swipes.get(), 0, "waiting in SwipeState::Released");

        // Send a new Down on pointer 2 whose arena is already closed -> `contact.begin()` fails!
        let _e2 = arena.add(pid(2), &rival);
        arena.close(pid(2));
        let d2 = down(2, Offset::new(0.0, 0.0));
        swipe.add_pointer(PointerDispatch::at_root(&d2));

        // Now rival rejects pointer 1 -> swipe 1 wins and MUST fire `on_swipe`!
        rival_entry.resolve(GestureDisposition::Rejected);
        rival_entry.release();
        arena.drain_deferred_resolutions();
        assert_eq!(
            swipes.get(),
            1,
            "failed admit on pointer 2 must not retire pending SwipeState::Released on pointer 1"
        );
    }

    // Subcase B: `SwipeStart::FromEdge(PhysicalEdge::Left)` (admits Right only): moving leftward
    // from `1e308` to `-1e308` overflows `f64` subtraction and must withdraw (NOT claim as Right!).
    {
        let arena = GestureArena::new();
        let swipe = SwipeGestureRecognizer::builder(
            arena.clone(),
            SwipeStart::FromEdge(PhysicalEdge::Left),
        )
        .on_swipe(|_| {})
        .build();
        let rival = ArenaRival::new();

        let d = stamped(down(1, Offset::new(1e308, 0.0)), 100_000_000);
        swipe.add_pointer(PointerDispatch::at_root(&d));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let m = stamped(moved(1, Offset::new(-1e308, 0.0)), 116_000_000);
        swipe.handle_event(PointerDispatch::at_root(&m));
        arena.drain_deferred_resolutions();

        assert_eq!(
            rival.accepted.get(),
            1,
            "leftward overflow move from Left edge must withdraw swipe, not claim as Right"
        );
        assert_eq!(rival.rejected.get(), 0);
    }

    // Subcase C: `sample_now()` re-entrantly cancels C1 and admits C2 during `track()` -> C2 must
    // NOT be withdrawn by C1's leftward move!
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let swipes = Rc::new(Cell::new(0_u32));
        let swipes_cb = Rc::clone(&swipes);
        let swipe = SwipeGestureRecognizer::builder(
            arena.clone(),
            SwipeStart::FromEdge(PhysicalEdge::Left),
        )
        .on_swipe(move |_| swipes_cb.set(swipes_cb.get() + 1))
        .build();

        let d1 = stamped(down(1, Offset::new(100.0, 0.0)), 100_000_000);
        swipe.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        let swipe_reenter = Rc::clone(&swipe);
        let arena_reenter = arena;
        *clock.on_now.borrow_mut() = Some(Box::new(move || {
            let _ = swipe_reenter.cancel();
            let d2 = stamped(down(2, Offset::new(0.0, 0.0)), 110_000_000);
            swipe_reenter.add_pointer(PointerDispatch::at_root(&d2));
            arena_reenter.close(pid(2));
        }));
        let m1 = stamped(moved(1, Offset::new(0.0, 0.0)), 116_000_000);
        swipe.handle_event(PointerDispatch::at_root(&m1));

        for i in 1..=5_u64 {
            let m2 = stamped(
                moved(2, Offset::new((i as f64) * 20.0, 0.0)),
                110_000_000 + i * 16_000_000,
            );
            swipe.handle_event(PointerDispatch::at_root(&m2));
        }
        let u2 = stamped(up(2, Offset::new(100.0, 0.0)), 200_000_000);
        swipe.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            swipes.get(),
            1,
            "reentrant C2 admitted during sample_now() must not be withdrawn by stale C1 move"
        );
    }

    // Subcase D: `sample_now()` reentrantly cancels C1 and admits C2 during `handle_up()` ->
    // C2 must NOT be retired by C1's Up!
    {
        let clock = HookClock::new();
        let arena = GestureArena::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let swipes = Rc::new(Cell::new(0_u32));
        let swipes_cb = Rc::clone(&swipes);
        let swipe =
            SwipeGestureRecognizer::builder(arena.clone(), SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(move |_| swipes_cb.set(swipes_cb.get() + 1))
                .build();

        let d1 = stamped(down(1, Offset::new(0.0, 0.0)), 100_000_000);
        swipe.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));

        let swipe_reenter = Rc::clone(&swipe);
        let arena_reenter = arena;
        *clock.on_now.borrow_mut() = Some(Box::new(move || {
            let _ = swipe_reenter.cancel();
            let d2 = stamped(down(2, Offset::new(0.0, 0.0)), 120_000_000);
            swipe_reenter.add_pointer(PointerDispatch::at_root(&d2));
            arena_reenter.close(pid(2));
        }));
        let u1 = stamped(up(1, Offset::new(0.0, 0.0)), 130_000_000);
        swipe.handle_event(PointerDispatch::at_root(&u1));

        for i in 1..=5_u64 {
            let m2 = stamped(
                moved(2, Offset::new((i as f64) * 20.0, 0.0)),
                120_000_000 + i * 16_000_000,
            );
            swipe.handle_event(PointerDispatch::at_root(&m2));
        }
        let u2 = stamped(up(2, Offset::new(100.0, 0.0)), 210_000_000);
        swipe.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            swipes.get(),
            1,
            "reentrant C2 admitted during handle_up sample_now() must not be retired by C1 Up"
        );
    }

    // Subcase E: `TouchpadSwipe` Start at `(1e308, 0.0)` + Update `(1e308, 0.0)` overflowing
    // `snapshot.local + local.get()` withdraws cleanly without panicking or claiming.
    {
        let arena = GestureArena::new();
        let swipe =
            SwipeGestureRecognizer::builder(arena.clone(), SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(|_| {})
                .build();
        let rival = ArenaRival::new();
        let source = PointerSource::new(pid(1), PointerKind::Trackpad);
        let start = PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
            source,
            EventTime::from_nanos(100_000_000),
            PointerPosition::try_new(Point::new(1e308, 0.0)).expect("finite"),
            NonZeroU8::new(3).expect("fingers"),
            TouchpadSwipePhase::Start,
        ));
        let update = PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
            source,
            EventTime::from_nanos(116_000_000),
            PointerPosition::try_new(Point::new(1e308, 0.0)).expect("finite"),
            NonZeroU8::new(3).expect("fingers"),
            TouchpadSwipePhase::Update(
                SwipeOffset::try_new(Offset::new(1e308, 0.0)).expect("finite offset"),
            ),
        ));
        swipe.add_touchpad_swipe(PointerDispatch::at_root(&start));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));
        swipe.handle_event(PointerDispatch::at_root(&update));
        arena.drain_deferred_resolutions();
        assert_eq!(
            rival.accepted.get(),
            1,
            "overflowing touchpad swipe sum must withdraw cleanly"
        );
        assert_eq!(rival.rejected.get(), 0);
    }

    // Subcase F: `FromEdge(PhysicalEdge::Left)` rightward overflow `-1e308 -> 1e308` claims motion
    // and beats a competing rival.
    {
        let arena = GestureArena::new();
        let swipe = SwipeGestureRecognizer::builder(
            arena.clone(),
            SwipeStart::FromEdge(PhysicalEdge::Left),
        )
        .on_swipe(|_| {})
        .build();
        let rival = ArenaRival::new();

        let d = stamped(down(1, Offset::new(-1e308, 0.0)), 100_000_000);
        swipe.add_pointer(PointerDispatch::at_root(&d));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let m = stamped(moved(1, Offset::new(1e308, 0.0)), 116_000_000);
        swipe.handle_event(PointerDispatch::at_root(&m));
        arena.drain_deferred_resolutions();
        assert_eq!(
            rival.rejected.get(),
            1,
            "rightward overflow move from Left edge must claim motion and win"
        );
        assert_eq!(rival.accepted.get(), 0);
    }

    // Subcase G: synchronous `SelfDriven` sweep inside `Up` in `SwipeState::Released` (when the
    // blocking `preferred` member departed before `Up`) clears contact before `entry.sweep()` so
    // `on_swipe` sees `Idle` and can admit a follow-up contact; replacing `Released` on a new
    // `Down` bows out without abandoning its rival.
    {
        let arena = GestureArena::new();
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let swipe_slot: Rc<RefCell<Option<Rc<SwipeGestureRecognizer>>>> = Rc::default();
        let cancel_outcome = Rc::new(Cell::new(None));
        let swipes = Rc::new(Cell::new(0_u32));
        let slot_cb = Rc::clone(&swipe_slot);
        let out_cb = Rc::clone(&cancel_outcome);
        let swipes_cb = Rc::clone(&swipes);
        let arena_cb = arena.clone();
        let swipe =
            SwipeGestureRecognizer::builder(fallback_arena, SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(move |_| {
                    swipes_cb.set(swipes_cb.get() + 1);
                    if swipes_cb.get() == 1
                        && let Some(s) = slot_cb.borrow().as_ref()
                    {
                        out_cb.set(Some(s.cancel()));
                        let d2 = stamped(down(2, Offset::new(0.0, 0.0)), 250_000_000);
                        s.add_pointer(PointerDispatch::at_root(&d2));
                        arena_cb.close(pid(2));
                    }
                })
                .build();
        *swipe_slot.borrow_mut() = Some(Rc::clone(&swipe));
        let preferred = ArenaRival::new();

        let d1 = stamped(down(1, Offset::new(0.0, 10.0)), 100_000_000);
        let pref_entry = preferred_arena.add(pid(1), &preferred);
        swipe.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(pid(1));
        for i in 1..=5_u64 {
            let m = stamped(
                moved(1, Offset::new((i as f64) * 20.0, 10.0)),
                100_000_000 + i * 16_000_000,
            );
            swipe.handle_event(PointerDispatch::at_root(&m));
        }
        // Drop `preferred` without resolving so `Up` enters `SwipeState::Released` and `Up`'s own
        // `entry.sweep()` settles synchronously while `Up` is still on the stack.
        drop(pref_entry);
        drop(preferred);
        let u1 = stamped(up(1, Offset::new(100.0, 10.0)), 196_000_000);
        swipe.handle_event(PointerDispatch::at_root(&u1));
        assert_eq!(swipes.get(), 1);
        assert_eq!(
            cancel_outcome.get(),
            Some(CancelOutcome::Idle),
            "SelfDriven Released Up sweep must clear contact before on_swipe runs"
        );
        assert_eq!(
            swipe.cancel(),
            CancelOutcome::Cancelled,
            "add_pointer(down2) inside synchronous SelfDriven on_swipe must succeed"
        );

        // Replacing pending `SwipeState::Released` with a new Down bows out without abandoning rival.
        let arena3 = GestureArena::new();
        let (preferred_arena, fallback_arena) = arena3
            .compose(GestureComposition::RequireFailure)
            .expect("valid composition")
            .into_branches();
        let swipe3 =
            SwipeGestureRecognizer::builder(fallback_arena, SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(|_| {})
                .build();
        let rival3 = ArenaRival::new();
        let d3 = stamped(down(3, Offset::new(0.0, 10.0)), 300_000_000);
        let rival3_entry = preferred_arena.add(pid(3), &rival3);
        rival3_entry.hold();
        swipe3.add_pointer(PointerDispatch::at_root(&d3));
        arena3.close(pid(3));
        for i in 1..=5_u64 {
            let m = stamped(
                moved(3, Offset::new((i as f64) * 20.0, 10.0)),
                300_000_000 + i * 16_000_000,
            );
            swipe3.handle_event(PointerDispatch::at_root(&m));
        }
        let u3 = stamped(up(3, Offset::new(100.0, 10.0)), 396_000_000);
        swipe3.handle_event(PointerDispatch::at_root(&u3));
        // Now admit pointer 4 while pointer 3 is still Released -> rival3 must win, not be abandoned.
        let d4 = stamped(down(4, Offset::new(0.0, 0.0)), 410_000_000);
        swipe3.add_pointer(PointerDispatch::at_root(&d4));
        rival3_entry.release();
        arena3.sweep(pid(3));
        arena3.drain_deferred_resolutions();
        assert_eq!(
            rival3.accepted.get(),
            1,
            "replacing Released swipe on new Down must bow out so rival3 wins"
        );
        assert_eq!(rival3.rejected.get(), 0);
    }

    // Subcase H: perpendicular-axis coordinate subtraction overflow (`(0, f64::MAX)` ->
    // `(0, -f64::MAX)`) has zero horizontal displacement and must neither claim nor withdraw a
    // horizontal edge swipe.
    {
        let arena = GestureArena::new();
        let swipe = SwipeGestureRecognizer::builder(
            arena.clone(),
            SwipeStart::FromEdge(PhysicalEdge::Left),
        )
        .on_swipe(|_| {})
        .build();
        let rival = ArenaRival::new();

        let d = stamped(down(1, Offset::new(0.0, f64::MAX)), 100_000_000);
        swipe.add_pointer(PointerDispatch::at_root(&d));
        let _e = arena.add(pid(1), &rival);
        arena.close(pid(1));

        let m = stamped(moved(1, Offset::new(0.0, -f64::MAX)), 116_000_000);
        swipe.handle_event(PointerDispatch::at_root(&m));
        arena.drain_deferred_resolutions();
        assert_eq!(
            rival.rejected.get(),
            0,
            "zero horizontal displacement with vertical overflow must not claim horizontal swipe"
        );
        assert_eq!(
            rival.accepted.get(),
            0,
            "zero horizontal displacement with vertical overflow must not withdraw horizontal swipe"
        );
    }

    // Subcase I: diagnostic panic inside `begin_with_recovery` still initializes `SwipeState` and
    // diagnostic panic inside `contact.finish` on accepted `Up` still delivers `on_swipe`.
    {
        flui_testing::log_capture::disarm_interest_cache();
        let start_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.start_tracking"));
        let stop_dispatch =
            tracing::Dispatch::new(PanickingNamedDebugSubscriber("recognizer.stop_tracking"));
        let arena = GestureArena::new();
        let swipes = Rc::new(Cell::new(0_u32));
        let swipes_cb = Rc::clone(&swipes);
        let swipe =
            SwipeGestureRecognizer::builder(arena.clone(), SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(move |_| swipes_cb.set(swipes_cb.get() + 1))
                .build();

        let d = stamped(down(1, Offset::new(0.0, 10.0)), 100_000_000);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&start_dispatch, || {
                swipe.add_pointer(PointerDispatch::at_root(&d));
            });
        }))
        .expect_err("start_tracking panic must propagate");
        arena.close(pid(1));
        for i in 1..=5_u64 {
            let m = stamped(
                moved(1, Offset::new((i as f64) * 20.0, 10.0)),
                100_000_000 + i * 16_000_000,
            );
            swipe.handle_event(PointerDispatch::at_root(&m));
        }
        let u = stamped(up(1, Offset::new(100.0, 10.0)), 196_000_000);
        let failure = catch_unwind(AssertUnwindSafe(|| {
            tracing::dispatcher::with_default(&stop_dispatch, || {
                swipe.handle_event(PointerDispatch::at_root(&u));
            });
        }))
        .expect_err("stop_tracking panic must propagate");
        assert!(
            payload_text(failure.as_ref())
                .is_some_and(|m| m.contains("tracing debug subscriber panicked"))
        );
        assert_eq!(
            swipes.get(),
            1,
            "Swipe must stay synchronized after begin_with_recovery panic and deliver on_swipe after finish panic"
        );
    }
}
