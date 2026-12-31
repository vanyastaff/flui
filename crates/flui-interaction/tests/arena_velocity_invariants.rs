//! Regression tests for gesture arena slot lifecycle, pointer-frame containment,
//! observer retirement, claim precedence, published deadline completion, and
//! out-of-order `VelocityTracker` estimation.

use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    time::Duration,
};

use flui_foundation::{
    ManualClock, MonotonicClock as _,
    geometry::Offset,
    panic::{PanicRecovery, payload_text},
};
use flui_interaction::{
    __runtime::{
        has_pending_deadlines_snapshot, next_deadline_snapshot, tick_deadlines_with_recovery,
    },
    binding::GestureBinding,
    events::{
        PointerButton, PointerEvent, PointerKind, make_down_event_for_id_with_button,
        make_move_event_for_id, make_up_event_for_id_with_button,
    },
    gesture::{
        CancelOutcome, DownTake, DragAxis, DragGestureRecognizer, GestureArena, GestureArenaEntry,
        GestureArenaMember, GestureComposition, GestureContest, GestureDisposition,
        GestureObservation, GestureRecognizer, LongPressGestureRecognizer, MultiDragAxis,
        MultiDragEndDetails, MultiDragGestureRecognizer, MultiDragHandle, MultiDragUpdateDetails,
        ObserverHandle, RecognizerSet, VelocityEstimator, VelocityTracker,
    },
    ids::PointerId,
    pointer::{HitTestEntry, HitTestResult, InteractionLane, PointerDispatch, RenderId},
};
use flui_platform::{EventTime, input::pointer::CancelReason};

fn pid(raw: u64) -> PointerId {
    PointerId::try_from(raw).expect("nonzero pointer id")
}

fn at(x: f64, y: f64) -> Offset<f64> {
    Offset::new(x, y)
}

fn down(pointer: PointerId, position: Offset<f64>, kind: PointerKind) -> PointerEvent {
    make_down_event_for_id_with_button(pointer, position, kind, PointerButton::PRIMARY)
        .expect("valid down")
}

fn move_ev(pointer: PointerId, position: Offset<f64>, kind: PointerKind) -> PointerEvent {
    make_move_event_for_id(pointer, position, kind).expect("valid move")
}

fn up(pointer: PointerId, position: Offset<f64>, kind: PointerKind) -> PointerEvent {
    make_up_event_for_id_with_button(pointer, position, kind, PointerButton::PRIMARY)
        .expect("valid up")
}

fn event_label(event: &PointerEvent) -> &'static str {
    match event {
        PointerEvent::Down(_) => "down",
        PointerEvent::Move(_) => "move",
        PointerEvent::Up(_) => "up",
        PointerEvent::Cancel(c) if c.reason == CancelReason::Claimed => "claimed",
        PointerEvent::Cancel(_) => "cancel",
        _ => "other",
    }
}

struct SimpleMember {
    on_accept: RefCell<Option<Box<dyn FnOnce()>>>,
    on_reject: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl SimpleMember {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            on_accept: RefCell::new(None),
            on_reject: RefCell::new(None),
        })
    }
}

impl GestureArenaMember for SimpleMember {
    fn accept_gesture(&self, _: GestureContest) {
        if let Some(cb) = self.on_accept.borrow_mut().take() {
            cb();
        }
    }
    fn reject_gesture(&self, _: GestureContest) {
        if let Some(cb) = self.on_reject.borrow_mut().take() {
            cb();
        }
    }
}

#[test]
fn resolved_held_arena_slots_are_not_resurrected_into_retained() {
    // Subcase A: Normal `GestureBinding` Up resolves a held contest during Up routing;
    // `sweep_detached` must not resurrect the already-resolved slot into `retained`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();
        let m1 = SimpleMember::new();
        let m2 = SimpleMember::new();
        let held_entry: Rc<RefCell<Option<GestureArenaEntry>>> = Rc::new(RefCell::new(None));

        let p = pid(1);
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let arena_cb = arena.clone();
            let m1_cb = Rc::clone(&m1);
            let m2_cb = Rc::clone(&m2);
            let entry_cb = Rc::clone(&held_entry);
            let target = handle
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        let e1 = arena_cb.add(p, &m1_cb);
                        let _e2 = arena_cb.add(p, &m2_cb);
                        e1.hold();
                        *entry_cb.borrow_mut() = Some(e1);
                    }
                    PointerEvent::Up(_) => {
                        if let Some(e1) = entry_cb.borrow_mut().take() {
                            e1.resolve(GestureDisposition::Accepted);
                        }
                    }
                    _ => {}
                })
                .expect("register target");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            route
        });

        lane.enter(|| {
            binding.handle_pointer_event(&down(p, at(0.0, 0.0), PointerKind::Touch), |_| {
                route.clone()
            });
            binding
                .handle_pointer_event(&up(p, at(0.0, 0.0), PointerKind::Touch), |_| route.clone());
        });

        assert!(
            arena.is_empty(),
            "resolved held slot must not be resurrected into retained on pointer Up (len = {})",
            arena.len()
        );
        assert_eq!(arena.len(), 0);
        assert!(!arena.contains(p));
        assert!(!arena.is_held(p));
        assert!(!arena.has_pending_sweep(p));
    }

    // Subcase B: Reentrant `entry.hold()` + `entry.sweep()` inside `reject_gesture` during
    // `resolve(Accepted)` and during `abandon(p)` must not resurrect the resolved slot into
    // `retained`.
    for use_abandon in [false, true] {
        let arena = GestureArena::new();
        let p = pid(2);
        let m1 = SimpleMember::new();
        let m2 = SimpleMember::new();
        let e1 = arena.add(p, &m1);
        let e2 = arena.add(p, &m2);
        e1.hold();
        arena.close(p);

        *m2.on_reject.borrow_mut() = Some(Box::new(move || {
            e2.hold();
            e2.sweep();
        }));

        if use_abandon {
            arena.abandon(p);
        } else {
            e1.resolve(GestureDisposition::Accepted);
        }

        assert!(
            arena.is_empty(),
            "use_abandon={use_abandon}: reentrant hold+sweep on resolved slot must leave arena empty (len = {})",
            arena.len()
        );
        assert_eq!(arena.len(), 0);
        assert!(!arena.is_held(p));
        assert!(!arena.has_pending_sweep(p));
    }

    // Subcase C: Sweeping a resolved `Sequenced` hold entry inside `accept_gesture` must still
    // drain and reject its carried successor without resurrecting the slot into `retained`.
    {
        let arena = GestureArena::new();
        let p = pid(3);
        let branch = arena.sequenced().expect("sequenced");
        let hold_member = SimpleMember::new();
        let succ_member = SimpleMember::new();
        let hold_entry = branch.hold().add(p, &hold_member);
        let _succ_entry = branch.successor().add(p, &succ_member);
        arena.close(p);

        let succ_rejected = Rc::new(Cell::new(0_u32));
        let succ_rejected_cb = Rc::clone(&succ_rejected);
        *succ_member.on_reject.borrow_mut() = Some(Box::new(move || {
            succ_rejected_cb.set(succ_rejected_cb.get() + 1);
        }));
        let hold_entry_cb = hold_entry.clone();
        *hold_member.on_accept.borrow_mut() = Some(Box::new(move || {
            hold_entry_cb.sweep();
        }));

        hold_entry.resolve(GestureDisposition::Accepted);
        assert_eq!(
            succ_rejected.get(),
            1,
            "sweeping a resolved Sequenced hold contest must still reject its carried successor"
        );
        assert!(arena.is_empty());
    }

    // Subcase D: `ArenaFollowUp::RemoveEmpty` in `drain_deferred_resolutions` on a held slot must
    // mark the slot resolved and clear `is_held`, so a subsequent `entry.sweep()` while `slot` is
    // live on the stack cannot resurrect it into `retained`.
    {
        let arena = GestureArena::new();
        let p = pid(4);
        let branch = arena.sequenced().expect("sequenced");
        let m1 = Rc::new(RefCell::new(Some(SimpleMember::new())));
        let orphan = SimpleMember::new();
        let e1 = arena.add(p, m1.borrow().as_ref().expect("m1"));
        let _e_orphan = branch.successor().add(p, &orphan);
        e1.hold();

        let arena_cb = arena.clone();
        let m1_cb = Rc::clone(&m1);
        *orphan.on_reject.borrow_mut() = Some(Box::new(move || {
            drop(m1_cb.borrow_mut().take());
            let _ = arena_cb.drain_deferred_resolutions();
            e1.sweep();
        }));

        arena.close(p);
        assert!(
            arena.is_empty(),
            "RemoveEmpty in drain_deferred_resolutions must prevent held slot resurrection on sweep (len = {})",
            arena.len()
        );
        assert!(!arena.is_held(p));
    }
}

#[test]
fn end_pointer_frame_contains_member_drop_panic_and_resets_depth() {
    type FrameSlot = Rc<RefCell<Option<Rc<FrameRecognizer>>>>;

    struct FrameRecognizer {
        owner: RefCell<Option<FrameSlot>>,
        ended: Rc<Cell<u32>>,
        panic_on_end: Option<&'static str>,
        panic_on_drop: Option<&'static str>,
    }

    impl GestureArenaMember for FrameRecognizer {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {}
    }

    impl GestureRecognizer for FrameRecognizer {
        fn takes_down(&self, _: PointerDispatch<'_>) -> Option<DownTake> {
            None
        }
        fn gestures(&self) -> flui_interaction::gesture::PointerGestures {
            flui_interaction::gesture::PointerGestures::NONE
        }
        fn add_pointer(&self, _: PointerDispatch<'_>) {}
        fn handle_event(&self, _: PointerDispatch<'_>) {}
        fn cancel(&self) -> CancelOutcome {
            CancelOutcome::Idle
        }
        fn pointer_frame_end(&self) {
            self.ended.set(self.ended.get() + 1);
            if let Some(owner) = self.owner.borrow_mut().take() {
                drop(owner.borrow_mut().take());
            }
            if let Some(msg) = self.panic_on_end {
                panic!("{msg}");
            }
        }
    }

    impl Drop for FrameRecognizer {
        fn drop(&mut self) {
            if let Some(msg) = self.panic_on_drop {
                assert!(std::thread::panicking(), "{msg}");
            }
        }
    }

    // Subcase A: `R1` panics in `pointer_frame_end` AND panics on `Drop` when its last strong `Rc`
    // drops at loop end. First panic must win, `R2` must settle, `frames.depth` must reset to 0,
    // and a subsequent `pointer_frame` must settle `R3`.
    // Subcase B: `R1` succeeds in `pointer_frame_end` and panics only on `Drop`.
    for (panic_on_end, expected_msg) in [
        (Some("frame-end-first"), "frame-end-first"),
        (None, "frame-drop-second"),
    ] {
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();

        let r1_slot: Rc<RefCell<Option<Rc<FrameRecognizer>>>> = Rc::new(RefCell::new(None));
        let r1_ended = Rc::new(Cell::new(0_u32));
        let r2_ended = Rc::new(Cell::new(0_u32));
        let r3_ended = Rc::new(Cell::new(0_u32));

        let r1 = Rc::new(FrameRecognizer {
            owner: RefCell::new(Some(Rc::clone(&r1_slot))),
            ended: Rc::clone(&r1_ended),
            panic_on_end,
            panic_on_drop: Some("frame-drop-second"),
        });
        *r1_slot.borrow_mut() = Some(Rc::clone(&r1));
        let r2 = Rc::new(FrameRecognizer {
            owner: RefCell::new(None),
            ended: Rc::clone(&r2_ended),
            panic_on_end: None,
            panic_on_drop: None,
        });
        let r3 = Rc::new(FrameRecognizer {
            owner: RefCell::new(None),
            ended: Rc::clone(&r3_ended),
            panic_on_end: None,
            panic_on_drop: None,
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            binding.pointer_frame(|| {
                let r1_dyn: Rc<dyn GestureRecognizer> = r1.clone();
                let r2_dyn: Rc<dyn GestureRecognizer> = r2.clone();
                arena.join_pointer_frame(Rc::downgrade(&r1_dyn));
                arena.join_pointer_frame(Rc::downgrade(&r2_dyn));
                drop(r1_dyn);
                drop(r2_dyn);
                drop(r1);
            });
        }));
        let err = failed.expect_err("pointer_frame must propagate panic");
        assert_eq!(
            payload_text(err.as_ref()),
            Some(expected_msg),
            "panic_on_end={panic_on_end:?}: first failure must be preserved"
        );
        assert_eq!(r1_ended.get(), 1);
        assert_eq!(
            r2_ended.get(),
            1,
            "remaining frame member R2 must still receive pointer_frame_end"
        );
        assert!(
            !arena.in_pointer_frame(),
            "frames.depth must reset to 0 after member drop panic"
        );

        binding.pointer_frame(|| {
            let r3_dyn: Rc<dyn GestureRecognizer> = r3.clone();
            arena.join_pointer_frame(Rc::downgrade(&r3_dyn));
        });
        assert_eq!(
            r3_ended.get(),
            1,
            "subsequent pointer_frame must still settle R3 instead of being permanently jammed"
        );
    }
}

#[test]
fn observer_hub_drains_nested_outgoing_observers_within_delivery() {
    struct DropSentinel {
        drops: Rc<Cell<u32>>,
        on_drop: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    impl Drop for DropSentinel {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            if let Some(cb) = self.on_drop.borrow_mut().take() {
                cb();
            }
        }
    }

    // Subcase A: 3-observer chain (O1's destructor drops h2, O2's destructor drops h3) exercises
    // multi-pass looping in `ObserverHub::drain_outgoing`.
    {
        let arena = GestureArena::new();
        let h1: Rc<RefCell<Option<ObserverHandle>>> = Rc::new(RefCell::new(None));
        let h2: Rc<RefCell<Option<ObserverHandle>>> = Rc::new(RefCell::new(None));
        let h3: Rc<RefCell<Option<ObserverHandle>>> = Rc::new(RefCell::new(None));
        let o1_drops = Rc::new(Cell::new(0_u32));
        let o2_drops = Rc::new(Cell::new(0_u32));
        let o3_drops = Rc::new(Cell::new(0_u32));
        let o3_calls = Rc::new(Cell::new(0_u32));

        let h2_for_o1_drop = Rc::clone(&h2);
        let s1 = DropSentinel {
            drops: Rc::clone(&o1_drops),
            on_drop: RefCell::new(Some(Box::new(move || {
                drop(h2_for_o1_drop.borrow_mut().take());
            }))),
        };
        let h3_for_o2_drop = Rc::clone(&h3);
        let s2 = DropSentinel {
            drops: Rc::clone(&o2_drops),
            on_drop: RefCell::new(Some(Box::new(move || {
                drop(h3_for_o2_drop.borrow_mut().take());
            }))),
        };
        let s3 = DropSentinel {
            drops: Rc::clone(&o3_drops),
            on_drop: RefCell::new(None),
        };

        // Register O3, O2, then O1 so O3 and O2 have already released their local loop `Rc`
        // before O1's destructor triggers the cascade during the first observation (`Joined`).
        let o3_calls_cb = Rc::clone(&o3_calls);
        *h3.borrow_mut() = Some(
            arena
                .observe(move |_: &GestureObservation| {
                    let _keep = &s3;
                    o3_calls_cb.set(o3_calls_cb.get() + 1);
                })
                .expect("o3"),
        );
        *h2.borrow_mut() = Some(
            arena
                .observe(move |_: &GestureObservation| {
                    let _keep = &s2;
                })
                .expect("o2"),
        );
        let h1_cb = Rc::clone(&h1);
        *h1.borrow_mut() = Some(
            arena
                .observe(move |_: &GestureObservation| {
                    let _keep = &s1;
                    drop(h1_cb.borrow_mut().take());
                })
                .expect("o1"),
        );

        let m = SimpleMember::new();
        let _entry = arena.add(pid(10), &m);
        arena.close(pid(10));

        assert_eq!(o1_drops.get(), 1, "O1 must be retired during delivery");
        assert_eq!(o2_drops.get(), 1, "O2 must be retired during delivery");
        assert_eq!(
            o3_drops.get(),
            1,
            "O3 dropped from O2's destructor must be drained in the loop within the same delivery pass"
        );
        assert_eq!(
            o3_calls.get(),
            1,
            "O3 must be retired during Joined delivery so it does not receive Closed afterward"
        );
    }

    // Subcase B: Dropping an observer handle from a `tracing` subscriber invoked by
    // `failures.report(&retire)` must still drain and retire that observer before delivery ends.
    {
        thread_local! {
            static DIAG_DROP: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        }
        struct DropOnObserverErrorSubscriber;
        impl tracing::Subscriber for DropOnObserverErrorSubscriber {
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                metadata.target() == "flui.input.observer"
            }
            fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {
            }
            fn event(&self, event: &tracing::Event<'_>) {
                if event.metadata().target() == "flui.input.observer" {
                    let action = DIAG_DROP.with(|slot| slot.borrow_mut().take());
                    if let Some(cb) = action {
                        cb();
                    }
                }
            }
            fn enter(&self, _span: &tracing::span::Id) {}
            fn exit(&self, _span: &tracing::span::Id) {}
        }

        let arena = GestureArena::new();
        let bystander_drops = Rc::new(Cell::new(0_u32));
        let sentinel = DropSentinel {
            drops: Rc::clone(&bystander_drops),
            on_drop: RefCell::new(None),
        };
        let bystander_handle = Rc::new(RefCell::new(Some(
            arena
                .observe(move |_: &GestureObservation| {
                    let _keep = &sentinel;
                })
                .expect("bystander"),
        )));
        let _failing = arena
            .observe(|_: &GestureObservation| panic!("observer-diag-panic"))
            .expect("failing");

        let bystander_cb = Rc::clone(&bystander_handle);
        DIAG_DROP.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                drop(bystander_cb.borrow_mut().take());
            }));
        });

        flui_testing::log_capture::disarm_interest_cache();
        tracing::subscriber::with_default(DropOnObserverErrorSubscriber, || {
            let m = SimpleMember::new();
            let _entry = arena.add(pid(11), &m);
            arena.close(pid(11));
        });
        DIAG_DROP.with(|slot| *slot.borrow_mut() = None);

        assert_eq!(
            bystander_drops.get(),
            1,
            "observer dropped from diagnostic reporting in ObserverHub::deliver must be drained before delivery finishes"
        );
    }
}

#[test]
fn follow_up_preserves_claimed_resolution_and_handoff_for_require_failure_and_lone_eager() {
    // Subcase A: `RequireFailure` fallback (`Drag`) claims while blocked by `preferred`, then
    // `preferred` rejects. Fallback must win as `Resolution::Claimed` and trigger
    // `feeder.hand_off()`, sending `Cancel(Claimed)` to `outer_observer`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();
        let (preferred_branch, fallback_branch) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("require_failure")
            .into_branches();

        let preferred_member = SimpleMember::new();
        let preferred_entry: Rc<RefCell<Option<GestureArenaEntry>>> = Rc::new(RefCell::new(None));
        let drag_started = Rc::new(Cell::new(0_u32));
        let drag_started_cb = Rc::clone(&drag_started);
        let fallback_drag = DragGestureRecognizer::builder(fallback_branch, DragAxis::Horizontal)
            .on_start(move |_| drag_started_cb.set(drag_started_cb.get() + 1))
            .build();

        let inner_log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let outer_log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let p = pid(20);
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let mut set = RecognizerSet::default();
            set.attach(&fallback_drag);
            let inner_log_cb = Rc::clone(&inner_log);
            let pref_member_cb = Rc::clone(&preferred_member);
            let pref_entry_cb = Rc::clone(&preferred_entry);
            let inner = handle
                .register_pointer(move |dispatch| {
                    inner_log_cb.borrow_mut().push(event_label(dispatch.local));
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        let e = preferred_branch.add(p, &pref_member_cb);
                        *pref_entry_cb.borrow_mut() = Some(e);
                    }
                    set.dispatch(dispatch);
                })
                .expect("inner");
            let outer_log_cb = Rc::clone(&outer_log);
            let outer = handle
                .register_pointer(move |dispatch| {
                    outer_log_cb.borrow_mut().push(event_label(dispatch.local));
                })
                .expect("outer");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
            route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer));
            route
        });

        let send = |ev: PointerEvent| {
            lane.enter(|| {
                binding.handle_pointer_event(&ev, |_| route.clone());
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        send(down(p, at(0.0, 0.0), PointerKind::Touch));
        // Move past drag slop: fallback Drag claims while blocked by preferred.
        send(move_ev(p, at(40.0, 0.0), PointerKind::Touch));
        assert_eq!(
            drag_started.get(),
            0,
            "fallback must stay blocked until preferred rejects"
        );

        // Now preferred rejects; fallback must win immediately as Claimed and hand off.
        lane.enter(|| {
            preferred_entry
                .borrow_mut()
                .take()
                .expect("preferred entry")
                .resolve(GestureDisposition::Rejected);
            binding.drain_deferred_arena_resolutions();
        });
        assert_eq!(
            drag_started.get(),
            1,
            "fallback must win once preferred rejects"
        );

        send(move_ev(p, at(60.0, 0.0), PointerKind::Touch));
        send(up(p, at(60.0, 0.0), PointerKind::Touch));

        assert_eq!(
            *outer_log.borrow(),
            ["down", "move", "claimed"],
            "RequireFailure fallback that claimed must trigger feeder.hand_off() and send Cancel(Claimed) to outer observer"
        );
    }

    // Subcase B: Lone recognizer claiming eagerly on Down before `arena.close(p)` must resolve
    // as `Resolution::Claimed` when deferred resolutions drain and send `Cancel(Claimed)` to
    // `outer_observer`.
    struct LiveMultiDragHandle;
    impl MultiDragHandle for LiveMultiDragHandle {
        fn update(&self, _: MultiDragUpdateDetails) {}
        fn end(&self, _: MultiDragEndDetails) {}
        fn cancel(&self) {}
    }

    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();
        let drag = MultiDragGestureRecognizer::builder(arena.clone(), MultiDragAxis::Free)
            .on_start(|_, _| Some(Rc::new(LiveMultiDragHandle)))
            .build();
        let outer_log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));

        let p = pid(21);
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let mut set = RecognizerSet::default();
            set.attach(&drag);
            let arena_cb = arena.clone();
            let drag_member: Rc<dyn GestureArenaMember> = drag.clone();
            let inner = handle
                .register_pointer(move |dispatch| {
                    set.dispatch(dispatch);
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        // Claim eagerly while the arena is still open during Down.
                        arena_cb.accept(p, &drag_member);
                    }
                })
                .expect("inner");
            let outer_log_cb = Rc::clone(&outer_log);
            let outer = handle
                .register_pointer(move |dispatch| {
                    outer_log_cb.borrow_mut().push(event_label(dispatch.local));
                })
                .expect("outer");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
            route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer));
            route
        });

        // Split Down dispatch and drain to verify that a lone eager claimant stays deferred
        // across `arena.close(p)` and resolves as `Resolution::Claimed` on drain.
        lane.enter(|| {
            binding.handle_pointer_event(&down(p, at(0.0, 0.0), PointerKind::Touch), |_| {
                route.clone()
            });
            binding.flush_pending_moves();
        });
        assert!(
            arena.contains(p),
            "lone eager claimant must remain deferred after arena.close(p) until drain"
        );
        assert_eq!(*outer_log.borrow(), ["down"]);

        lane.enter(|| {
            binding.drain_deferred_arena_resolutions();
        });
        assert!(!arena.contains(p));
        assert_eq!(
            *outer_log.borrow(),
            ["down", "claimed"],
            "lone recognizer claiming eagerly before close must resolve as Claimed on drain"
        );

        lane.enter(|| {
            binding.handle_pointer_event(&move_ev(p, at(10.0, 0.0), PointerKind::Touch), |_| {
                route.clone()
            });
            binding.flush_pending_moves();
            binding
                .handle_pointer_event(&up(p, at(10.0, 0.0), PointerKind::Touch), |_| route.clone());
        });

        assert_eq!(
            *outer_log.borrow(),
            ["down", "claimed"],
            "outer observer must hear no further events after Cancel(Claimed)"
        );
    }

    // Subcase B2: `collect_follow_up` must preserve `DeferDefault` when `reject_orphans()`
    // removes an orphan `Sequenced` successor beside an eagerly claiming lone competitor.
    {
        let arena = GestureArena::new();
        let p = pid(23);
        let branch = arena.sequenced().expect("sequenced");
        let lone = SimpleMember::new();
        let orphan = SimpleMember::new();
        let e1 = arena.add(p, &lone);
        let _e_orphan = branch.successor().add(p, &orphan);
        e1.resolve(GestureDisposition::Accepted);

        let accepted = Rc::new(Cell::new(0_u32));
        let accepted_cb = Rc::clone(&accepted);
        *lone.on_accept.borrow_mut() = Some(Box::new(move || {
            accepted_cb.set(accepted_cb.get() + 1);
        }));

        arena.close(p);
        assert_eq!(
            accepted.get(),
            0,
            "rejecting an orphan Sequenced successor in close() must keep lone competitor deferred"
        );
        assert!(arena.contains(p));
        assert_eq!(arena.drain_deferred_resolutions(), 1);
        assert_eq!(accepted.get(), 1);
    }

    // Subcase B3: `close_if_open_with_recovery` (triggered by `LongPressGestureRecognizer`'s
    // deadline on an open arena) must delegate `DeferDefault` to `entry.follow_up()`, resolving
    // a lone `requested`-only claimant immediately even when `eager_winner` was cleared.
    {
        let clock = Rc::new(ManualClock::new());
        let binding = GestureBinding::with_clock(clock.clone());
        let arena = binding.arena().clone();
        let branch = arena.sequenced().expect("sequenced");
        let long_press = LongPressGestureRecognizer::builder(branch.successor()).build();

        let p = pid(24);
        let m1 = SimpleMember::new();
        let x = SimpleMember::new();
        let x_accepted = Rc::new(Cell::new(0_u32));
        let x_accepted_cb = Rc::clone(&x_accepted);
        *x.on_accept.borrow_mut() = Some(Box::new(move || {
            x_accepted_cb.set(x_accepted_cb.get() + 1);
        }));

        let e1 = arena.add(p, &m1);
        let ex = arena.add(p, &x);
        let down_ev = down(p, at(0.0, 0.0), PointerKind::Touch);
        long_press.add_pointer(PointerDispatch::at_root(&down_ev));

        // m1 takes eager_winner; x records in requested; m1 rejects clearing eager_winner while
        // the arena stays open.
        e1.resolve(GestureDisposition::Accepted);
        ex.resolve(GestureDisposition::Accepted);
        e1.resolve(GestureDisposition::Rejected);
        assert_eq!(x_accepted.get(), 0);

        clock.advance(Duration::from_millis(600));
        let mut recovery = PanicRecovery::new();
        tick_deadlines_with_recovery(&binding, clock.now(), &mut recovery.scope());
        recovery.finish();

        assert_eq!(
            x_accepted.get(),
            1,
            "close_if_open_with_recovery must resolve a requested-only lone claimant immediately"
        );
        assert!(!arena.contains(p));
    }

    // Subcase C (control): Lone recognizer that does NOT claim eagerly wins by default and does
    // not send `Cancel(Claimed)` to `outer_observer`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();
        let drag = MultiDragGestureRecognizer::builder(arena, MultiDragAxis::Free)
            .on_start(|_, _| Some(Rc::new(LiveMultiDragHandle)))
            .build();
        let outer_log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));

        let p = pid(22);
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let mut set = RecognizerSet::default();
            set.attach(&drag);
            let inner = handle
                .register_pointer(move |dispatch| {
                    set.dispatch(dispatch);
                })
                .expect("inner");
            let outer_log_cb = Rc::clone(&outer_log);
            let outer = handle
                .register_pointer(move |dispatch| {
                    outer_log_cb.borrow_mut().push(event_label(dispatch.local));
                })
                .expect("outer");
            let mut route = HitTestResult::new();
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
            route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer));
            route
        });

        let send = |ev: PointerEvent| {
            lane.enter(|| {
                binding.handle_pointer_event(&ev, |_| route.clone());
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        send(down(p, at(0.0, 0.0), PointerKind::Touch));
        send(move_ev(p, at(5.0, 0.0), PointerKind::Touch));
        send(up(p, at(5.0, 0.0), PointerKind::Touch));

        assert_eq!(
            *outer_log.borrow(),
            ["down", "move", "up"],
            "unclaimed lone default win must not cancel outer observer"
        );
    }
}

#[test]
fn completed_published_deadline_does_not_spin_forever() {
    struct OneShotDeadlineMember {
        due: Cell<Option<EventTime>>,
        effects: Cell<u32>,
    }

    impl GestureArenaMember for OneShotDeadlineMember {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {}
        fn deadline(&self) -> Option<EventTime> {
            self.due.get()
        }
        fn poll_deadline(&self, _now: EventTime) {
            self.effects.set(self.effects.get() + 1);
            // Clears its internal deadline without calling `update.publish(None)`.
            self.due.set(None);
        }
    }

    let clock = Rc::new(ManualClock::new());
    let binding = GestureBinding::with_clock(clock.clone());
    let due =
        EventTime::from_nanos(u64::try_from(Duration::from_millis(50).as_nanos()).expect("nanos"));
    let member = Rc::new(OneShotDeadlineMember {
        due: Cell::new(Some(due)),
        effects: Cell::new(0),
    });
    let member_dyn: Rc<dyn GestureArenaMember> = member.clone();
    let registration = binding
        .arena()
        .register_deadline(&member_dyn)
        .expect("register deadline");
    registration
        .update_handle()
        .publish(Some(due))
        .expect("publish due");

    clock.advance(Duration::from_millis(50));
    let mut recovery = PanicRecovery::new();
    tick_deadlines_with_recovery(&binding, clock.now(), &mut recovery.scope());
    recovery.finish();

    assert_eq!(member.effects.get(), 1, "deadline must fire once when due");
    assert_eq!(
        next_deadline_snapshot(&binding),
        None,
        "completed published deadline must be cleared from next_deadline_snapshot"
    );
    assert!(
        !has_pending_deadlines_snapshot(&binding),
        "completed published deadline must not stay pending"
    );

    // Sampling again at the same or later timestamp must not re-fire `poll_deadline`.
    clock.advance(Duration::from_millis(16));
    let mut recovery2 = PanicRecovery::new();
    tick_deadlines_with_recovery(&binding, clock.now(), &mut recovery2.scope());
    recovery2.finish();
    assert_eq!(
        member.effects.get(),
        1,
        "completed published deadline must not spin and re-invoke poll_deadline on subsequent frames"
    );
}

#[test]
fn velocity_tracker_least_squares_and_stop_gate_handle_out_of_order_timestamps() {
    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut tracker = VelocityTracker::new();

    // Accelerating swipe x(t) = 0.05 * t_ms^2:
    // true velocity at release (t = 30 ms) is dx/dt = 0.1 * 30 = 3.0 px/ms = 3000.0 px/s.
    // Deliver t0 LAST to exercise out-of-order timestamp handling.
    tracker.add_position(t0 + Duration::from_millis(10), at(5.0, 0.0));
    tracker.add_position(t0 + Duration::from_millis(20), at(20.0, 0.0));
    tracker.add_position(t0 + Duration::from_millis(30), at(45.0, 0.0));
    tracker.add_position(t0, at(0.0, 0.0));

    let est = tracker
        .estimate_at(t0 + Duration::from_millis(30))
        .expect("velocity estimate");
    assert!(
        (est.pixels_per_second.dx - 3000.0).abs() < 1e-2,
        "LeastSquares must evaluate derivative at chronological latest sample (expected ~3000.0, got {})",
        est.pixels_per_second.dx
    );
    assert!(
        (est.offset.dx - 45.0).abs() < 1e-6,
        "offset must span chron_earliest -> chron_latest (expected 45.0, got {})",
        est.offset.dx
    );
    assert_eq!(
        est.duration,
        Duration::from_millis(30),
        "duration must span chron_earliest -> chron_latest"
    );

    // 20 ms after chronological latest sample (t0 + 30ms) is under the 40 ms stop gate.
    let moving = tracker.velocity_at(t0 + Duration::from_millis(50));
    assert!(
        moving.pixels_per_second.dx > 2900.0,
        "estimate_at must apply 40ms stop gate against chronological latest sample, not arrival order (got {})",
        moving.pixels_per_second.dx
    );

    // 40 ms after chronological latest sample (t0 + 30ms) must trigger the stop gate.
    let stopped = tracker.velocity_at(t0 + Duration::from_millis(70));
    assert_eq!(
        stopped.pixels_per_second.dx, 0.0,
        "40ms after chronological latest sample must report stopped"
    );

    // Duplicate timestamps at both earliest and latest instants preserve arrival order
    // (earliest arrival at chron_earliest, latest arrival at chron_latest).
    {
        let mut dup = VelocityTracker::new();
        dup.add_position(t0, at(0.0, 0.0));
        dup.add_position(t0, at(2.0, 0.0));
        dup.add_position(t0 + Duration::from_millis(15), at(20.0, 0.0));
        dup.add_position(t0 + Duration::from_millis(30), at(40.0, 0.0));
        dup.add_position(t0 + Duration::from_millis(30), at(45.0, 0.0));
        let est = dup
            .estimate_at(t0 + Duration::from_millis(30))
            .expect("dup estimate");
        assert!(
            (est.offset.dx - 45.0).abs() < 1e-6,
            "duplicate-timestamp offset must use arrival-latest at chron_latest minus arrival-earliest at chron_earliest (got {})",
            est.offset.dx
        );
    }

    // Late-arriving out-of-order sample > 40 ms older than latest, > 100 ms horizon clamping,
    // and 40 ms stop gate must all hold across every VelocityEstimator.
    for estimator in [
        VelocityEstimator::LeastSquares,
        VelocityEstimator::Impulse,
        VelocityEstimator::Ios,
        VelocityEstimator::Macos,
    ] {
        let mut late = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
        for step in 2..=7 {
            let ms = step * 10;
            late.add_position(t0 + Duration::from_millis(ms), at(ms as f64, 0.0));
        }
        // Arrives 45 ms older than t0+70ms, but only 5 ms from t0+20ms/t0+30ms.
        late.add_position(t0 + Duration::from_millis(25), at(25.0, 0.0));
        let est = late
            .estimate_at(t0 + Duration::from_millis(70))
            .expect("late sample estimate");
        assert!(
            (est.pixels_per_second.dx - 1000.0).abs() < 1e-2,
            "{estimator:?}: late out-of-order sample >40ms before latest must not trigger false stop or break window (got {})",
            est.pixels_per_second.dx
        );
        assert!(
            late.velocity_at(t0 + Duration::from_millis(90))
                .pixels_per_second
                .dx
                > 900.0,
            "{estimator:?}: 20ms after chronological latest must stay moving"
        );
        assert_eq!(
            late.velocity_at(t0 + Duration::from_millis(110))
                .pixels_per_second
                .dx,
            0.0,
            "{estimator:?}: 40ms after chronological latest must report stopped"
        );

        let mut horizon = VelocityTracker::with_estimator(PointerKind::Touch, estimator);
        for step in 0..=12 {
            let ms = step * 10;
            horizon.add_position(t0 + Duration::from_millis(ms), at(ms as f64, 0.0));
        }
        horizon.add_position(t0 + Duration::from_millis(85), at(85.0, 0.0));
        let est = horizon
            .estimate_at(t0 + Duration::from_millis(120))
            .expect("horizon estimate");
        assert_eq!(
            est.duration,
            Duration::from_millis(100),
            "{estimator:?}: window duration must enforce 100ms HORIZON on out-of-order sample (got {:?})",
            est.duration
        );
    }
}
