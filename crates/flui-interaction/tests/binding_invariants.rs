//! Pointer capture, binding close/withdrawal, TapContact, and TouchpadSwipes invariants.

use std::{
    cell::{Cell, RefCell},
    num::{NonZeroU8, NonZeroU64},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::{Rc, Weak},
};

use flui_foundation::{
    IdMint, ManualClock, MonotonicClock, PopupId,
    geometry::{Axis, Offset, Point},
    panic::payload_text,
};
use flui_interaction::{
    __runtime::{CloseMode, close_gestures, set_pointer_capture_wake},
    binding::GestureBinding,
    events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
        make_pinch_gesture_event, make_scroll_event, make_up_event_for_id,
    },
    gesture::{
        ArenaMembership, DragAxis, DragGestureRecognizer, GestureArenaEntry, GestureArenaMember,
        GestureContest, GestureRecognizer, GestureSettings, PrimaryContact,
    },
    ids::{DeviceId, InputSurface, PointerId},
    pointer::{
        EventPropagation, HitMetadata, HitTestEntry, HitTestResult, InteractionLane,
        MouseRegionCallbacks, MouseTrackerAnnotation, PointerCapture, RenderId, TapPhase,
        TapRegionCell, TapRegionEvent, TapRegionGroup, TapSide,
    },
    testing::ScriptedTapRegion,
};
use flui_platform::{
    EventTime, PlatformWindow,
    input::pointer::{
        CancelReason, PanZoomEvent, PanZoomPhase, PointerButtons, PointerMove, PointerPosition,
        PointerSample, PointerSource, ScrollPhase, ScrollPrecision, SmartZoomEvent, SwipeOffset,
        TouchpadSwipeEvent, TouchpadSwipePhase,
    },
};

fn pid(raw: u64) -> PointerId {
    PointerId::new(NonZeroU64::new(raw).expect("nonzero pointer"))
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

fn swipe_event(id: u64, phase: TouchpadSwipePhase) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Trackpad)
        .with_device(DeviceId::try_from(7_u64).expect("nonzero device"));
    PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
        source,
        EventTime::from_nanos(1_000_000),
        PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
        NonZeroU8::new(3).expect("three fingers"),
        phase,
    ))
}

fn hover_move(id: u64, pos: Offset<f64>) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Mouse);
    PointerEvent::Move(PointerMove::new(
        source,
        PointerButtons::NONE,
        PointerSample::new(
            EventTime::from_nanos(1_000_000),
            PointerPosition::try_new(Point::new(pos.dx, pos.dy)).expect("finite"),
        ),
    ))
}

fn smart_zoom_event(id: u64) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Trackpad);
    PointerEvent::SmartZoom(SmartZoomEvent::new(
        source,
        EventTime::from_nanos(1_000_000),
        PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
    ))
}

fn phased_scroll(phase: ScrollPhase, dy: f64, nanos: u64) -> PointerEvent {
    let PointerEvent::Scroll(mut scroll) =
        make_scroll_event(Offset::new(50.0, 60.0), Offset::new(0.0, dy)).expect("scroll")
    else {
        unreachable!()
    };
    scroll.pointer.device = Some(DeviceId::try_from(9_u64).expect("device"));
    scroll.phase = Some(phase);
    scroll.precision = ScrollPrecision::Precise;
    scroll.time = EventTime::from_nanos(nanos);
    PointerEvent::Scroll(scroll)
}

fn pan_zoom_event(id: u64, phase: PanZoomPhase) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Trackpad)
        .with_device(DeviceId::try_from(1_u64).expect("device"));
    PointerEvent::PanZoom(PanZoomEvent::new(
        source,
        EventTime::from_nanos(0),
        PointerPosition::try_new(Point::new(10.0, 10.0)).expect("pos"),
        phase,
    ))
}

struct ArenaClaimant {
    accepted: Cell<u32>,
    rejected: Cell<u32>,
}

impl ArenaClaimant {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            accepted: Cell::new(0),
            rejected: Cell::new(0),
        })
    }
}

impl GestureArenaMember for ArenaClaimant {
    fn accept_gesture(&self, _: GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
    }

    fn reject_gesture(&self, _: GestureContest) {
        self.rejected.set(self.rejected.get() + 1);
    }
}

struct CountingClock {
    inner: ManualClock,
    now_calls: Cell<u32>,
}

impl CountingClock {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            inner: ManualClock::new(),
            now_calls: Cell::new(0),
        })
    }
}

impl std::fmt::Debug for CountingClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountingClock").finish_non_exhaustive()
    }
}

impl MonotonicClock for CountingClock {
    fn now(&self) -> web_time::Instant {
        self.now_calls.set(self.now_calls.get() + 1);
        self.inner.now()
    }

    fn epoch(&self) -> web_time::Instant {
        self.inner.epoch()
    }
}

fn event_tag(event: &PointerEvent) -> &'static str {
    match event {
        PointerEvent::Down(_) => "down",
        PointerEvent::Move(_) => "move",
        PointerEvent::Up(_) => "up",
        PointerEvent::Cancel(c) if c.reason == CancelReason::Claimed => "cancel(claimed)",
        PointerEvent::Cancel(c) if c.reason == CancelReason::CaptureLost => "cancel(capture_lost)",
        PointerEvent::Cancel(_) => "cancel",
        PointerEvent::TouchpadSwipe(s) => match s.phase {
            TouchpadSwipePhase::Start => "swipe(start)",
            TouchpadSwipePhase::Update(_) => "swipe(update)",
            TouchpadSwipePhase::End => "swipe(end)",
            TouchpadSwipePhase::Cancelled => "swipe(cancelled)",
        },
        PointerEvent::SmartZoom(_) => "smart_zoom",
        PointerEvent::Scroll(_) => "scroll",
        PointerEvent::PanZoom(_) => "pan_zoom",
        _ => "other",
    }
}

// --- Issue #4768: PointerCapture claim() after hand_off() & finish_terminal_sequence claim_debt ---

#[test]
fn pointer_capture_claim_after_hand_off_clears_stale_claim_debt() {
    let lane = InteractionLane::try_new().expect("lane");
    let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
    let claimant = ArenaClaimant::new();
    let rival = ArenaClaimant::new();
    let arena_a = binding.arena().clone();
    let contact = PrimaryContact::new(ArenaMembership::new(
        binding.arena().clone(),
        Rc::downgrade(&claimant) as Weak<dyn GestureArenaMember>,
    ));
    let log_a: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let log_b: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let held_capture: Rc<RefCell<Option<PointerCapture>>> = Rc::default();

    let log_a_cb = Rc::clone(&log_a);
    let log_b_cb = Rc::clone(&log_b);
    let cap_cb = Rc::clone(&held_capture);
    let rival_cb = Rc::clone(&rival);
    let (target_a, target_b) = lane.enter(|| {
        let a = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                log_a_cb.borrow_mut().push(event_tag(dispatch.local));
                if matches!(dispatch.local, PointerEvent::Down(_))
                    && contact.begin(dispatch, &GestureSettings::default()).is_ok()
                {
                    // With a second member in the arena, closing resolves via
                    // `Resolution::Claimed` and calls `feeder.hand_off()` for target A.
                    let _r = arena_a.add(pid(1), &rival_cb);
                    contact.accept();
                    arena_a.close(pid(1));
                }
            })
            .expect("target a");
        let b = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                log_b_cb.borrow_mut().push(event_tag(dispatch.local));
                if matches!(dispatch.local, PointerEvent::Down(_)) {
                    *cap_cb.borrow_mut() = Some(dispatch.capture().expect("explicit capture"));
                }
            })
            .expect("target b");
        (a, b)
    });

    let mut path = HitTestResult::new();
    path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target_a));
    path.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target_b));

    lane.enter(|| {
        binding.handle_pointer_event(&down(1, Offset::new(10.0, 10.0)), |_| path.clone());
        binding.handle_pointer_event(&moved(1, Offset::new(20.0, 10.0)), |_| path.clone());
        binding.flush_pending_moves();
        binding.handle_pointer_event(&up(1, Offset::new(20.0, 10.0)), |_| path.clone());
    });

    assert_eq!(
        *log_b.borrow(),
        ["down", "move", "up"],
        "explicit capture owner B must NOT receive spurious Cancel(Claimed) from A's superseded hand_off"
    );
    drop(held_capture);
}

#[test]
fn finish_terminal_sequence_delivers_pending_claim_debt_to_non_owners() {
    let lane = InteractionLane::try_new().expect("lane");
    let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
    let claimant = ArenaClaimant::new();
    let rival = ArenaClaimant::new();
    let arena_a = binding.arena().clone();
    let contact = PrimaryContact::new(ArenaMembership::new(
        binding.arena().clone(),
        Rc::downgrade(&claimant) as Weak<dyn GestureArenaMember>,
    ));
    let log_a: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let log_b: Rc<RefCell<Vec<&'static str>>> = Rc::default();

    let log_a_cb = Rc::clone(&log_a);
    let log_b_cb = Rc::clone(&log_b);
    let binding_cb = Rc::clone(&binding);
    let rival_cb = Rc::clone(&rival);
    let (target_a, target_b) = lane.enter(|| {
        let a = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                log_a_cb.borrow_mut().push(event_tag(dispatch.local));
                if matches!(dispatch.local, PointerEvent::Down(_)) {
                    if contact.begin(dispatch, &GestureSettings::default()).is_ok() {
                        // Target A claims the contact via `Resolution::Claimed` (`claim_debt = true`).
                        let _r = arena_a.add(pid(1), &rival_cb);
                        contact.accept();
                        arena_a.close(pid(1));
                    }
                    // Immediately end the contact before the outer `dispatch()` reaches `settle_claims()`.
                    binding_cb.handle_pointer_event(&up(1, Offset::new(10.0, 10.0)), |_| {
                        HitTestResult::new()
                    });
                }
            })
            .expect("target a");
        let b = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                log_b_cb.borrow_mut().push(event_tag(dispatch.local));
            })
            .expect("target b");
        (a, b)
    });

    // Order B first, then A: B receives Down before A claims and ends the contact.
    let mut path = HitTestResult::new();
    path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target_b));
    path.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target_a));

    lane.enter(|| {
        binding.handle_pointer_event(&down(1, Offset::new(10.0, 10.0)), |_| path.clone());
    });

    assert_eq!(
        *log_b.borrow(),
        ["down", "cancel(claimed)"],
        "non-owner target B that received Down must receive Cancel(Claimed) when terminal runs before settle_claims()"
    );
    assert_eq!(*log_a.borrow(), ["down", "up"]);
}

// --- Issue #4769: Binding close / withholds_delivery & TapContact -------------------------------

#[test]
fn ephemeral_dispatch_and_claims_respect_withholds_delivery_after_close() {
    // Subcase A: SmartZoom ephemeral observer closes binding in PreservingFailure ->
    // SmartZoom claim must NOT run.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let binding_cb = Rc::clone(&binding);
        let log_obs = Rc::clone(&log);
        let log_claim = Rc::clone(&log);

        let (obs_target, zoom_target) = lane.enter(|| {
            let obs = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    log_obs.borrow_mut().push(event_tag(dispatch.local));
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                })
                .expect("obs");
            let zoom = lane
                .dispatch_handle()
                .register_smart_zoom(move |_| {
                    log_claim.borrow_mut().push("smart_zoom_claim");
                    EventPropagation::Stop
                })
                .expect("zoom");
            (obs, zoom)
        });

        let mut zoom_path = HitTestResult::new();
        zoom_path.add(
            HitTestEntry::new(RenderId::new(1))
                .pointer_target(obs_target)
                .smart_zoom_target(zoom_target),
        );

        lane.enter(|| {
            binding.handle_pointer_event(&smart_zoom_event(1), |_| zoom_path.clone());
        });
        assert_eq!(
            *log.borrow(),
            ["smart_zoom"],
            "SmartZoom claim must not run after observer closed binding with PreservingFailure"
        );
    }

    // Subcase A2: Closing inside `hit_test_fn` of an ephemeral event reaches `dispatch_ephemeral`
    // with `withholds_delivery() == true` -> pointer targets on the returned path must NOT run.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let hits = Rc::new(Cell::new(0_u32));
        let hits_cb = Rc::clone(&hits);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |_| hits_cb.set(hits_cb.get() + 1))
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        let binding_cb = Rc::clone(&binding);
        lane.enter(|| {
            binding.handle_pointer_event(&smart_zoom_event(1), |_| {
                close_gestures(&binding_cb, CloseMode::PreservingFailure);
                path.clone()
            });
        });
        assert_eq!(
            hits.get(),
            0,
            "dispatch_ephemeral must skip route targets when withholds_delivery() is true"
        );
    }

    // Subcase A3: Two queued hover moves flushed in one `flush_pending_moves()` batch where the
    // first hover target closes the binding -> the second hover target must NOT run and the
    // flushed count must stop at 1.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let hits = Rc::new(Cell::new(0_u32));
        let triggered = Rc::new(Cell::new(false));
        let mut paths = Vec::new();
        for render_id in [1_usize, 2] {
            let hits_cb = Rc::clone(&hits);
            let trig_cb = Rc::clone(&triggered);
            let binding_cb = Rc::clone(&binding);
            let target = lane.enter(|| {
                lane.dispatch_handle()
                    .register_pointer(move |_| {
                        hits_cb.set(hits_cb.get() + 1);
                        if !trig_cb.replace(true) {
                            close_gestures(&binding_cb, CloseMode::PreservingFailure);
                        }
                    })
                    .expect("hover target")
            });
            let mut p = HitTestResult::new();
            p.add(HitTestEntry::new(RenderId::new(render_id)).pointer_target(target));
            paths.push(p);
        }

        let flushed = lane.enter(|| {
            binding.handle_pointer_event(&hover_move(1, Offset::new(10.0, 10.0)), |_| {
                paths[0].clone()
            });
            binding.handle_pointer_event(&hover_move(2, Offset::new(20.0, 20.0)), |_| {
                paths[1].clone()
            });
            binding.flush_pending_moves()
        });
        assert_eq!(
            hits.get(),
            1,
            "second queued hover move must not deliver after first closed the binding"
        );
        assert_eq!(
            flushed, 1,
            "deliver_pending_moves must not count withheld hover moves"
        );
    }

    // Subcase B: Scroll observer closing binding suppresses scroll claim, and `arm_down` closing
    // during `supersede()` or `hit_test_fn` does not mint or admit a new contact.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let binding_cb = Rc::clone(&binding);
        let log_obs = Rc::clone(&log);
        let log_scroll = Rc::clone(&log);

        let (obs_target, scroll_target) = lane.enter(|| {
            let obs = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    log_obs.borrow_mut().push(event_tag(dispatch.local));
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                })
                .expect("obs");
            let scroll = lane
                .dispatch_handle()
                .register_scroll(move |_| {
                    log_scroll.borrow_mut().push("scroll_claim");
                    EventPropagation::Stop
                })
                .expect("scroll");
            (obs, scroll)
        });

        let mut scroll_path = HitTestResult::new();
        scroll_path.add(
            HitTestEntry::new(RenderId::new(1))
                .pointer_target(obs_target)
                .scroll_target(scroll_target),
        );
        let scroll = make_scroll_event(Offset::new(10.0, 10.0), Offset::new(0.0, 20.0))
            .expect("valid scroll");
        lane.enter(|| {
            binding.handle_pointer_event(&scroll, |_| scroll_path.clone());
        });
        assert_eq!(
            *log.borrow(),
            ["scroll"],
            "Scroll claim must not run after observer closed binding with PreservingFailure"
        );
    }

    // Subcase B2: Closing inside `Down`'s `supersede()` handler must NOT invoke `hit_test_fn` or
    // admit a new contact; closing inside `Down`'s `hit_test_fn` must NOT publish a sequence or
    // admit a contact.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::Cancel(c) if c.reason == CancelReason::Superseded
                    ) {
                        close_gestures(&binding_cb, CloseMode::Ordinary);
                    }
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        let hit_called = Rc::new(Cell::new(0_u32));
        let hit_cb = Rc::clone(&hit_called);
        let outcome = lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path.clone());
            binding.dispatch_pointer_on(
                InputSurface::Window,
                &down(1, Offset::new(15.0, 15.0)),
                |_| {
                    hit_cb.set(hit_cb.get() + 1);
                    HitTestResult::new()
                },
            )
        });
        assert_eq!(
            hit_called.get(),
            0,
            "arm_down must not call hit_test_fn after supersede closed the binding"
        );
        assert_eq!(outcome.sequence(), None);
        assert_eq!(binding.active_pointer_count(), 0);
    }
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let binding_cb = Rc::clone(&binding);
        let outcome = lane.enter(|| {
            binding.dispatch_pointer_on(
                InputSurface::Window,
                &down(1, Offset::new(5.0, 5.0)),
                |_| {
                    close_gestures(&binding_cb, CloseMode::Ordinary);
                    HitTestResult::new()
                },
            )
        });
        assert_eq!(
            outcome.sequence(),
            None,
            "arm_down must not publish a sequence when hit_test_fn closed the binding"
        );
        assert_eq!(binding.active_pointer_count(), 0);
    }

    // Subcase C: Inside a PanZoom observer, close binding in PreservingFailure -> PanZoom claim
    // must NOT run.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let claimed = Rc::new(Cell::new(0_u32));
        let claimed_cb = Rc::clone(&claimed);
        let binding_cb = Rc::clone(&binding);

        let (obs_target, pz_target) = lane.enter(|| {
            let obs = lane
                .dispatch_handle()
                .register_pointer(move |_| {
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                })
                .expect("obs");
            let pz = lane
                .dispatch_handle()
                .register_pan_zoom(move |_| {
                    claimed_cb.set(claimed_cb.get() + 1);
                    EventPropagation::Stop
                })
                .expect("pz");
            (obs, pz)
        });
        let mut pz_path = HitTestResult::new();
        pz_path.add(
            HitTestEntry::new(RenderId::new(1))
                .pointer_target(obs_target)
                .pan_zoom_target(pz_target),
        );
        let pinch = make_pinch_gesture_event(Offset::new(10.0, 10.0), 1.2).expect("pinch");
        lane.enter(|| {
            binding.handle_pointer_event(&pinch, |_| pz_path.clone());
        });
        assert_eq!(
            claimed.get(),
            0,
            "PanZoom claim must not run after observer closed binding with PreservingFailure"
        );
    }

    // Subcase B3: Phased touchpad scroll whose feed closes the binding during `ScrollPhase::Ended`
    // synthetic `Up` while arbitration is still pending (`ContactOutcome::Replay`) must not replay
    // buffered scroll packets to the scroll target once delivery is withheld.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let scroll_hits = Rc::new(Cell::new(0_u32));
        let binding_cb = Rc::clone(&binding);
        let scroll_hits_cb = Rc::clone(&scroll_hits);

        let path = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let mut set = flui_interaction::gesture::RecognizerSet::default();
            set.attach(&drag);
            let feed = handle
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Up(_)) {
                        close_gestures(&binding_cb, CloseMode::PreservingFailure);
                    } else {
                        set.dispatch(dispatch);
                    }
                })
                .expect("feed");
            handle
                .declare_scroll_contact_feed(feed.clone())
                .expect("declare feed");
            let scroll = handle
                .register_scroll(move |_| {
                    scroll_hits_cb.set(scroll_hits_cb.get() + 1);
                    EventPropagation::Stop
                })
                .expect("scroll");
            handle
                .declare_scroll_target_axis(scroll.clone(), Axis::Vertical, || true)
                .expect("declare axis");
            let mut hit = HitTestResult::new();
            hit.add(
                HitTestEntry::new(RenderId::new(1))
                    .pointer_target(feed)
                    .scroll_target(scroll),
            );
            hit
        });

        lane.enter(|| {
            binding
                .handle_pointer_event(&phased_scroll(ScrollPhase::Began, 0.0, 1), |_| path.clone());
            binding.handle_pointer_event(&phased_scroll(ScrollPhase::Changed, 2.0, 2), |_| {
                path.clone()
            });
            binding
                .handle_pointer_event(&phased_scroll(ScrollPhase::Ended, 0.0, 3), |_| path.clone());
        });
        assert_eq!(
            scroll_hits.get(),
            0,
            "buffered scroll packets must not replay after feed Up closed the binding"
        );
    }

    // Subcase C2: Phased PanZoom with staged `on_retirement` tickets:
    // - Closing inside `PanZoomPhase::End`'s raw observer parks the detached terminal sequence's
    //   staged ticket in `owed_pan_zoom_tickets`, so `PreservingFailure` skips it (`retired == 0`)
    //   while `Ordinary` runs it once during `retire_closed` (`retired == 1`).
    // - Closing inside the first of two staged tickets during `cancel_active_pointers()`
    //   (`retire_pan_zoom_sequences`) parks the remaining ticket so `PreservingFailure` skips it.
    for mode in [CloseMode::PreservingFailure, CloseMode::Ordinary] {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let retired = Rc::new(Cell::new(0_u32));
        let binding_cb = Rc::clone(&binding);
        let retired_cb = Rc::clone(&retired);

        let path = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let obs = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::PanZoom(pz) if pz.phase == PanZoomPhase::End
                    ) {
                        close_gestures(&binding_cb, mode);
                    }
                })
                .expect("obs");
            let pz = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let count = Rc::clone(&retired_cb);
                        assert!(dispatch.on_retirement(move || {
                            count.set(count.get() + 1);
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("pz");
            let mut hit = HitTestResult::new();
            hit.add(
                HitTestEntry::new(RenderId::new(1))
                    .pointer_target(obs)
                    .pan_zoom_target(pz),
            );
            hit
        });

        lane.enter(|| {
            binding.handle_pointer_event(&pan_zoom_event(7, PanZoomPhase::Start), |_| path.clone());
            binding.handle_pointer_event(&pan_zoom_event(7, PanZoomPhase::End), |_| path.clone());
        });
        let expected = u32::from(mode == CloseMode::Ordinary);
        assert_eq!(
            retired.get(),
            expected,
            "detached PanZoom End staged ticket must settle according to close mode {mode:?}"
        );
    }
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let retired = Rc::new(Cell::new(0_u32));
        let binding_cb = Rc::clone(&binding);
        let retired_first = Rc::clone(&retired);
        let retired_second = Rc::clone(&retired);

        let path = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let pz1 = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let count = Rc::clone(&retired_first);
                        let b = Rc::clone(&binding_cb);
                        assert!(dispatch.on_retirement(move || {
                            count.set(count.get() + 1);
                            close_gestures(&b, CloseMode::PreservingFailure);
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("pz1");
            let pz2 = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let count = Rc::clone(&retired_second);
                        assert!(dispatch.on_retirement(move || {
                            count.set(count.get() + 1);
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("pz2");
            let mut hit = HitTestResult::new();
            hit.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(pz1));
            hit.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(pz2));
            hit
        });

        lane.enter(|| {
            binding.handle_pointer_event(&pan_zoom_event(8, PanZoomPhase::Start), |_| path.clone());
            binding.cancel_active_pointers();
        });
        assert_eq!(
            retired.get(),
            1,
            "retire_pan_zoom_sequences must park remaining tickets once first ticket closes binding with PreservingFailure"
        );
    }

    // Subcase D: `drain_capture_losses` callback closes binding -> `dispatch_pointer_kernel`
    // must NOT proceed to `handle_pointer_event_kernel` (must not call `hit_test_fn`).
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let held_capture: Rc<RefCell<Option<PointerCapture>>> = Rc::default();
        let cap_cb = Rc::clone(&held_capture);
        let binding_cb = Rc::clone(&binding);

        let target1 = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        *cap_cb.borrow_mut() = Some(dispatch.capture().expect("capture"));
                    }
                    PointerEvent::Cancel(c) if c.reason == CancelReason::CaptureLost => {
                        close_gestures(&binding_cb, CloseMode::Ordinary);
                    }
                    _ => {}
                })
                .expect("target1")
        });
        let mut path1 = HitTestResult::new();
        path1.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target1));

        let hit_tested = Rc::new(Cell::new(0_u32));
        let hit_tested_cb = Rc::clone(&hit_tested);
        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path1.clone());
            // Drop capture so pointer 1 awaits `drain_capture_losses`.
            drop(held_capture.borrow_mut().take());
            binding.handle_pointer_event(&down(2, Offset::new(20.0, 20.0)), |_| {
                hit_tested_cb.set(hit_tested_cb.get() + 1);
                HitTestResult::new()
            });
        });
        assert_eq!(
            hit_tested.get(),
            0,
            "dispatch_pointer_kernel must not hit-test or dispatch after drain_capture_losses closed the binding"
        );
    }
}

#[test]
fn drain_capture_losses_under_withholds_delivery_defers_to_ordinary_retire_closed() {
    // Subcase 1: Inside `flush_pending_moves()`, pointer 2's move callback releases pointer 1's
    // capture and closes the binding in `Ordinary` mode. `flush_pending_moves_kernel`'s trailing
    // `drain_capture_losses(None)` runs while `withholds_delivery()` is true and must defer
    // pointer 1's `Cancel(CaptureLost)` to `retire_closed(Ordinary)`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let held_capture: Rc<RefCell<Option<PointerCapture>>> = Rc::default();
        let capture_lost_seen = Rc::new(Cell::new(0_u32));

        let cap_store = Rc::clone(&held_capture);
        let cap_drop = Rc::clone(&held_capture);
        let lost_cb = Rc::clone(&capture_lost_seen);
        let binding_cb = Rc::clone(&binding);
        let (target1, target2) = lane.enter(|| {
            let t1 = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        *cap_store.borrow_mut() = Some(dispatch.capture().expect("capture"));
                    }
                    PointerEvent::Cancel(c) if c.reason == CancelReason::CaptureLost => {
                        lost_cb.set(lost_cb.get() + 1);
                    }
                    _ => {}
                })
                .expect("t1");
            let t2 = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Move(_)) {
                        drop(cap_drop.borrow_mut().take());
                        close_gestures(&binding_cb, CloseMode::Ordinary);
                    }
                })
                .expect("t2");
            (t1, t2)
        });
        let mut path1 = HitTestResult::new();
        path1.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target1));
        let mut path2 = HitTestResult::new();
        path2.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target2));

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path1.clone());
            binding.handle_pointer_event(&down(2, Offset::new(20.0, 20.0)), |_| path2.clone());
            binding.handle_pointer_event(&moved(2, Offset::new(25.0, 20.0)), |_| path2.clone());
            let _ = binding.flush_pending_moves();
        });

        assert_eq!(
            capture_lost_seen.get(),
            1,
            "trailing drain_capture_losses under withholds_delivery() must defer CaptureLost to retire_closed(Ordinary)"
        );
    }

    // Subcase 2: Two released captures drained together: pointer 1's `Cancel(CaptureLost)` closes
    // in `Ordinary` mode -> `drain_capture_losses` breaks its loop before detaching pointer 2 so
    // `retire_closed(Ordinary)` still delivers pointer 2's `Cancel(CaptureLost)`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let cap1: Rc<RefCell<Option<PointerCapture>>> = Rc::default();
        let cap2: Rc<RefCell<Option<PointerCapture>>> = Rc::default();
        let lost2 = Rc::new(Cell::new(0_u32));

        let cap1_cb = Rc::clone(&cap1);
        let cap2_cb = Rc::clone(&cap2);
        let lost2_cb = Rc::clone(&lost2);
        let binding_cb = Rc::clone(&binding);
        let (target1, target2) = lane.enter(|| {
            let t1 = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        *cap1_cb.borrow_mut() = Some(dispatch.capture().expect("cap1"));
                    }
                    PointerEvent::Cancel(c) if c.reason == CancelReason::CaptureLost => {
                        close_gestures(&binding_cb, CloseMode::Ordinary);
                    }
                    _ => {}
                })
                .expect("t1");
            let t2 = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        *cap2_cb.borrow_mut() = Some(dispatch.capture().expect("cap2"));
                    }
                    PointerEvent::Cancel(c) if c.reason == CancelReason::CaptureLost => {
                        lost2_cb.set(lost2_cb.get() + 1);
                    }
                    _ => {}
                })
                .expect("t2");
            (t1, t2)
        });
        let mut path1 = HitTestResult::new();
        path1.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target1));
        let mut path2 = HitTestResult::new();
        path2.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target2));

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path1.clone());
            binding.handle_pointer_event(&down(2, Offset::new(20.0, 20.0)), |_| path2.clone());
            drop(cap1.borrow_mut().take());
            drop(cap2.borrow_mut().take());
            binding.tick_deadlines();
        });
        assert_eq!(
            lost2.get(),
            1,
            "pointer 2 CaptureLost must survive pointer 1 closing in Ordinary mode inside drain_capture_losses"
        );
    }
}

#[test]
fn closed_binding_skips_hover_refresh_and_public_entry_points() {
    thread_local! {
        static REDRAWS: Cell<u32> = const { Cell::new(0) };
    }
    fn count_redraw() {
        REDRAWS.with(|c| c.set(c.get() + 1));
    }

    // Subcase A: Closing a binding while hover is frozen (latched drag) must NOT request a hover
    // refresh redraw on the window (for both Ordinary and PreservingFailure).
    for mode in [CloseMode::Ordinary, CloseMode::PreservingFailure] {
        REDRAWS.with(|c| c.set(0));
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let window: Rc<dyn PlatformWindow> = Rc::new(
            flui_platform::testing::MockWindow::new()
                .with_size(100.0, 100.0)
                .focused(true)
                .with_redraw_hook(count_redraw),
        );
        let wake: Rc<dyn Fn()> = Rc::new(move || window.request_redraw());
        set_pointer_capture_wake(&binding, Rc::downgrade(&wake));

        let drag = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
            .on_start(|_| {})
            .build();
        let target = lane.enter(|| {
            let drag_cb = Rc::clone(&drag);
            lane.dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => drag_cb.add_pointer(dispatch),
                    _ => drag_cb.handle_event(dispatch),
                })
                .expect("drag target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(0.0, 0.0)), |_| path.clone());
            binding.handle_pointer_event(&moved(1, Offset::new(40.0, 0.0)), |_| path.clone());
            binding.flush_pending_moves();
            assert!(binding.is_hover_frozen(), "drag must freeze hover");
            REDRAWS.with(|c| c.set(0));
            close_gestures(&binding, mode);
        });
        assert_eq!(
            REDRAWS.with(Cell::get),
            0,
            "{mode:?}: closing a binding must not request a hover refresh redraw"
        );
        let _ = window;
    }

    // Subcase B: Public entry points on an already-closed binding must early-return without
    // touching the clock, cancelling active contacts, delivering tap cancellations under
    // PreservingFailure, or firing mouse_tracker `on_exit`.
    {
        let clock = CountingClock::new();
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::clone(&clock) as Rc<dyn MonotonicClock>);
        let InputSurface::Embedded(surface) = binding.embed_surface().expect("surface") else {
            unreachable!("embed_surface returns Embedded");
        };
        lane.enter(|| close_gestures(&binding, CloseMode::Ordinary));
        let before = clock.now_calls.get();
        let popup = IdMint::<PopupId>::new().next().expect("popup id");
        lane.enter(|| {
            binding.withdraw_surface(surface);
            binding.withdraw_popup(popup);
            binding.cancel_active_pointers();
            binding.handle_lifecycle_pause();
            binding.cancel_all_pointer_sequences();
            binding.handle_pointer_left_window();
            assert_eq!(binding.drain_deferred_arena_resolutions(), 0);
            binding.tick_deadlines();
        });
        assert_eq!(
            clock.now_calls.get(),
            before,
            "closed binding entry points must early-return before reading the clock"
        );
    }
    // Reentrant closed-but-not-yet-drained window: calling `cancel_active_pointers`,
    // `handle_lifecycle_pause`, `cancel_all_pointer_sequences`, and `handle_pointer_left_window`
    // right after `close_gestures(PreservingFailure)` inside a dispatch callback must NOT retire
    // contacts prematurely or fire `TapPhase::Cancel` / `MouseRegion::on_exit`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region = ScriptedTapRegion::register(binding.tap_regions());
        let hover_exits = Rc::new(Cell::new(0_u32));
        let hover_exits_cb = Rc::clone(&hover_exits);
        let mouse_region = lane.enter(|| {
            lane.dispatch_handle()
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(move |_, _| {
                        hover_exits_cb.set(hover_exits_cb.get() + 1);
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("mouse region")
        });
        let mut hover_path = HitTestResult::new();
        hover_path.add(
            HitTestEntry::new(RenderId::new(9))
                .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(9), mouse_region)),
        );

        let active_after_calls = Rc::new(Cell::new(0_usize));
        let active_cb = Rc::clone(&active_after_calls);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Move(_)) {
                        close_gestures(&binding_cb, CloseMode::PreservingFailure);
                        binding_cb.cancel_active_pointers();
                        binding_cb.handle_lifecycle_pause();
                        binding_cb.cancel_all_pointer_sequences();
                        binding_cb.handle_pointer_left_window();
                        active_cb.set(binding_cb.active_pointer_count());
                    }
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));

        lane.enter(|| {
            // Establish hover on pointer 9 and active contact on pointer 1.
            binding.handle_pointer_event(&hover_move(9, Offset::new(5.0, 5.0)), |_| {
                hover_path.clone()
            });
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path.clone());
            binding.handle_pointer_event(&moved(1, Offset::new(6.0, 5.0)), |_| path.clone());
            let _ = binding.flush_pending_moves();
        });
        assert_eq!(
            active_after_calls.get(),
            1,
            "closed entry points must not prematurely drain active contacts before retire_closed"
        );
        let phases: Vec<_> = region.heard().into_iter().map(|(e, _)| e.phase).collect();
        assert_eq!(
            phases,
            [TapPhase::Down],
            "handle_lifecycle_pause and cancel_all_pointer_sequences must not deliver TapPhase::Cancel under PreservingFailure"
        );
        assert_eq!(
            hover_exits.get(),
            0,
            "handle_pointer_left_window must not fire on_exit after close"
        );
    }
    // `handle_pointer_left_window`: queued hover metadata Drop closes the binding ->
    // `dispatch_window_left()` must NOT fire `on_exit` afterward.
    {
        struct CloseOnDrop(Rc<GestureBinding>);
        impl Drop for CloseOnDrop {
            fn drop(&mut self) {
                close_gestures(&self.0, CloseMode::PreservingFailure);
            }
        }
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let hover_exits = Rc::new(Cell::new(0_u32));
        let hover_exits_cb = Rc::clone(&hover_exits);
        let mouse_region = lane.enter(|| {
            lane.dispatch_handle()
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(move |_, _| {
                        hover_exits_cb.set(hover_exits_cb.get() + 1);
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("mouse region")
        });
        let binding_drop = Rc::clone(&binding);
        lane.enter(|| {
            binding.handle_pointer_event(&hover_move(1, Offset::new(5.0, 5.0)), |_| {
                let mut p = HitTestResult::new();
                p.add(
                    HitTestEntry::new(RenderId::new(1))
                        .mouse_annotation(MouseTrackerAnnotation::new(
                            RenderId::new(1),
                            mouse_region.clone(),
                        ))
                        .metadata(HitMetadata::new(CloseOnDrop(Rc::clone(&binding_drop)))),
                );
                p
            });
            binding.handle_pointer_left_window();
        });
        assert_eq!(
            hover_exits.get(),
            0,
            "handle_pointer_left_window must skip dispatch_window_left if drop_queued_hovers closed the binding"
        );
    }
}

#[test]
fn tap_contact_deliver_down_and_tell_respect_withheld_on_close() {
    // Subcase A: Inside `TapPhase::Down`, the first delivered region closes the binding in
    // `PreservingFailure` AND ends the contact via `Up`. That region must hear only `[Down]`
    // (no `Up`/`Tap`/`Cancel`) and the second region must hear nothing.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let region_b = ScriptedTapRegion::register(binding.tap_regions());
        let triggered = Rc::new(Cell::new(false));
        for region in [&region_a, &region_b] {
            let binding_cb = Rc::clone(&binding);
            let trig_cb = Rc::clone(&triggered);
            region.on_deliver(move |event, _| {
                if event.phase == TapPhase::Down && !trig_cb.replace(true) {
                    // End the contact (commits `TapEnd::Up`) and close in `PreservingFailure`.
                    binding_cb.handle_pointer_event(&up(1, Offset::new(5.0, 5.0)), |_| {
                        HitTestResult::new()
                    });
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                }
            });
        }

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
        });
        let mut counts: Vec<Vec<TapPhase>> = [&region_a, &region_b]
            .into_iter()
            .map(|r| r.heard().into_iter().map(|(e, _)| e.phase).collect())
            .collect();
        counts.sort_by_key(Vec::len);
        assert_eq!(
            counts,
            vec![vec![], vec![TapPhase::Down]],
            "PreservingFailure close during deliver_down must stop Down delivery and suppress Up/Tap/Cancel"
        );
    }

    // Subcase B: Same setup with `CloseMode::Ordinary`: the close takes over the terminal, so
    // region A must hear `[Down, Cancel]` (from `retire_closed`), NOT `[Down, Up, Tap]`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let binding_cb = Rc::clone(&binding);
        region_a.on_deliver(move |event, _| {
            if event.phase == TapPhase::Down {
                binding_cb
                    .handle_pointer_event(&up(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
                close_gestures(&binding_cb, CloseMode::Ordinary);
            }
        });

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
        });
        let phases_a: Vec<_> = region_a.heard().into_iter().map(|(e, _)| e.phase).collect();
        assert_eq!(
            phases_a,
            [TapPhase::Down, TapPhase::Cancel],
            "Ordinary close during deliver_down must park OwedTap and deliver Cancel instead of Up+Tap"
        );
    }

    // Subcase C: Both regions heard `Down`. On `Up`, the first delivered region closes in
    // `PreservingFailure`: that region must hear `[Down, Up]` (no `Tap`) and the second must hear
    // only `[Down]` (no `Up` or `Tap`).
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let region_b = ScriptedTapRegion::register(binding.tap_regions());
        let triggered = Rc::new(Cell::new(false));
        for region in [&region_a, &region_b] {
            let binding_cb = Rc::clone(&binding);
            let trig_cb = Rc::clone(&triggered);
            region.on_deliver(move |event, _| {
                if event.phase == TapPhase::Up && !trig_cb.replace(true) {
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                }
            });
        }

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
            binding.handle_pointer_event(&up(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
        });
        let mut counts: Vec<Vec<TapPhase>> = [&region_a, &region_b]
            .into_iter()
            .map(|r| r.heard().into_iter().map(|(e, _)| e.phase).collect())
            .collect();
        counts.sort_by_key(Vec::len);
        assert_eq!(
            counts,
            vec![vec![TapPhase::Down], vec![TapPhase::Down, TapPhase::Up]],
            "PreservingFailure during TapPhase::Up must stop further Up delivery and suppress Tap"
        );
    }

    // Subcase D: Two regions both heard `Down`. On `Up`, the first delivered region closes in
    // `CloseMode::Ordinary`. That region must hear `[Down, Up]` (no duplicate Cancel) while the
    // second region still receives `[Down, Cancel]` from `retire_closed(Ordinary)`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let region_b = ScriptedTapRegion::register(binding.tap_regions());
        let triggered = Rc::new(Cell::new(false));
        for region in [&region_a, &region_b] {
            let binding_cb = Rc::clone(&binding);
            let trig_cb = Rc::clone(&triggered);
            region.on_deliver(move |event, _| {
                if event.phase == TapPhase::Up && !trig_cb.replace(true) {
                    close_gestures(&binding_cb, CloseMode::Ordinary);
                }
            });
        }

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
            binding.handle_pointer_event(&up(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
        });
        let mut phases: Vec<Vec<TapPhase>> = [&region_a, &region_b]
            .into_iter()
            .map(|r| r.heard().into_iter().map(|(e, _)| e.phase).collect())
            .collect();
        phases.sort_by_key(|v| usize::from(v.contains(&TapPhase::Up)));
        assert_eq!(
            phases,
            vec![
                vec![TapPhase::Down, TapPhase::Cancel],
                vec![TapPhase::Down, TapPhase::Up],
            ],
            "Ordinary close mid-Up must park remaining OwedTap so unnotified region receives Cancel without duplicating Up"
        );
    }

    // Subcase E: During `retire_closed(Ordinary)`, the first region's `TapPhase::Cancel` escalates
    // the close to `PreservingFailure` -> `withholds_delivery()` flips true and the second region
    // must NOT receive `TapPhase::Cancel`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let region_b = ScriptedTapRegion::register(binding.tap_regions());
        let triggered = Rc::new(Cell::new(false));
        for region in [&region_a, &region_b] {
            let binding_cb = Rc::clone(&binding);
            let trig_cb = Rc::clone(&triggered);
            region.on_deliver(move |event, _| {
                if event.phase == TapPhase::Cancel && !trig_cb.replace(true) {
                    close_gestures(&binding_cb, CloseMode::PreservingFailure);
                }
            });
        }

        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
            close_gestures(&binding, CloseMode::Ordinary);
        });
        let mut phases: Vec<Vec<TapPhase>> = [&region_a, &region_b]
            .into_iter()
            .map(|r| r.heard().into_iter().map(|(e, _)| e.phase).collect())
            .collect();
        phases.sort_by_key(Vec::len);
        assert_eq!(
            phases,
            vec![vec![TapPhase::Down], vec![TapPhase::Down, TapPhase::Cancel]],
            "escalating to PreservingFailure during retire_closed(Ordinary) must stop remaining Cancel deliveries"
        );
    }
    // Panicking inside the first region's `Cancel` during `retire_closed(Ordinary)` must also
    // stop delivering `Cancel` to remaining regions (ADR-0424 §3).
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let region_a = ScriptedTapRegion::register(binding.tap_regions());
        let region_b = ScriptedTapRegion::register(binding.tap_regions());
        let triggered = Rc::new(Cell::new(false));
        for region in [&region_a, &region_b] {
            let trig_cb = Rc::clone(&triggered);
            region.on_deliver(move |event, _| {
                assert!(
                    event.phase != TapPhase::Cancel || trig_cb.replace(true),
                    "ordinary-close-first-cancel-panic"
                );
            });
        }

        let failure = lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
            catch_unwind(AssertUnwindSafe(|| {
                close_gestures(&binding, CloseMode::Ordinary);
            }))
        });
        let err = failure.expect_err("first Cancel panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("ordinary-close-first-cancel-panic")
        );
        let mut phases: Vec<Vec<TapPhase>> = [&region_a, &region_b]
            .into_iter()
            .map(|r| r.heard().into_iter().map(|(e, _)| e.phase).collect())
            .collect();
        phases.sort_by_key(Vec::len);
        assert_eq!(
            phases,
            vec![vec![TapPhase::Down], vec![TapPhase::Down, TapPhase::Cancel]],
            "first Cancel panic during retire_closed(Ordinary) must stop remaining Cancel deliveries"
        );
    }

    // Subcase F: Dropping the last `Rc<dyn TapRegionCell>` inside `deliver_down` when its `Drop`
    // panics must stay contained behind an earlier panic without leaving `delivering == true`.
    {
        struct HolderCell {
            group: TapRegionGroup,
            holder: Rc<RefCell<Option<Rc<dyn TapRegionCell>>>>,
        }
        impl Drop for HolderCell {
            fn drop(&mut self) {
                panic!("holder-cell-drop-second");
            }
        }
        impl TapRegionCell for HolderCell {
            fn group(&self) -> TapRegionGroup {
                self.group
            }
            fn consumes_outside(&self) -> bool {
                false
            }
            fn render_id(&self) -> Option<RenderId> {
                None
            }
            fn is_live(&self, _: &[RenderId]) -> bool {
                true
            }
            fn deliver(&self, event: &TapRegionEvent, _: TapSide) {
                if event.phase == TapPhase::Down {
                    let _ = self.holder.borrow_mut().take();
                    panic!("holder-cell-deliver-first");
                }
            }
        }

        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let group = binding.tap_regions().mint_group().expect("group");
        let holder: Rc<RefCell<Option<Rc<dyn TapRegionCell>>>> = Rc::default();
        let holder_cell: Rc<dyn TapRegionCell> = Rc::new(HolderCell {
            group,
            holder: Rc::clone(&holder),
        });
        let _reg = binding
            .tap_regions()
            .register(Rc::downgrade(&holder_cell))
            .expect("reg");
        *holder.borrow_mut() = Some(holder_cell);

        let failure = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| {
                    HitTestResult::new()
                });
            }))
        });
        let err = failure.expect_err("first deliver panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("holder-cell-deliver-first"),
            "panicking TapRegionCell::drop must be contained behind deliver panic"
        );
    }
}

// --- Issue #4770: TouchpadSwipes displacement, cross-surface, sequence, and metadata ------------

#[test]
fn touchpad_swipes_displacement_cross_surface_sequence_and_metadata_retirement() {
    // Subcase A: Cross-surface `PointerId` collision: opening swipe(pointer 1) on surface B must
    // cancel surface A's swipe(pointer 1) BEFORE inserting surface B's swipe, so surface A's
    // cancel callback cannot corrupt surface B and surface B's arena contest wins cleanly on End.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let surface_a = binding.embed_surface().expect("surface a");
        let surface_b = binding.embed_surface().expect("surface b");
        let events_log: Rc<RefCell<Vec<(&'static str, &'static str)>>> = Rc::default();
        let member_a = ArenaClaimant::new();
        let member_b = ArenaClaimant::new();
        let arena_a = binding.arena().clone();
        let arena_b = binding.arena().clone();
        let log_a = Rc::clone(&events_log);
        let log_b = Rc::clone(&events_log);
        let binding_a = Rc::clone(&binding);
        let m_a = Rc::clone(&member_a);
        let m_b = Rc::clone(&member_b);

        let (target_a, target_b) = lane.enter(|| {
            let ta = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    let tag = event_tag(dispatch.local);
                    log_a.borrow_mut().push(("a", tag));
                    if tag == "swipe(start)" {
                        let _ = arena_a.add(pid(1), &m_a);
                    } else if tag == "swipe(cancelled)" {
                        // Try sending an End on surface B from A's cancel callback: B's swipe
                        // must NOT be open yet!
                        let _ = binding_a.dispatch_pointer_on(
                            surface_b,
                            &swipe_event(1, TouchpadSwipePhase::End),
                            |_| HitTestResult::new(),
                        );
                    }
                })
                .expect("ta");
            let tb = lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    let tag = event_tag(dispatch.local);
                    log_b.borrow_mut().push(("b", tag));
                    if tag == "swipe(start)" {
                        let _ = arena_b.add(pid(1), &m_b);
                    }
                })
                .expect("tb");
            (ta, tb)
        });
        let mut path_a = HitTestResult::new();
        path_a.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target_a));
        let mut path_b = HitTestResult::new();
        path_b.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target_b));

        lane.enter(|| {
            let out_a = binding.dispatch_pointer_on(
                surface_a,
                &swipe_event(1, TouchpadSwipePhase::Start),
                |_| path_a.clone(),
            );
            assert!(
                out_a.sequence().is_some(),
                "TouchpadSwipe Start must mint and report an InputSequenceId"
            );
            let _ = binding.dispatch_pointer_on(
                surface_b,
                &swipe_event(1, TouchpadSwipePhase::Start),
                |_| path_b.clone(),
            );
            let _ = binding.dispatch_pointer_on(
                surface_b,
                &swipe_event(1, TouchpadSwipePhase::End),
                |_| HitTestResult::new(),
            );
        });

        assert_eq!(
            *events_log.borrow(),
            [
                ("a", "swipe(start)"),
                ("a", "swipe(cancelled)"),
                ("b", "swipe(start)"),
                ("b", "swipe(end)"),
            ],
            "displaced cross-surface swipe must cancel BEFORE new swipe opens"
        );
        assert_eq!(member_a.rejected.get(), 1);
        assert_eq!(member_b.accepted.get(), 1);
    }

    // Subcase B: Reentrant `End` + replacement `Down` inside `TouchpadSwipe(Start)` must NOT have
    // the replacement's open arena closed by outer `Start`; and `withdraw_surface` must abandon a
    // held touchpad swipe arena contest after `End`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let InputSurface::Embedded(surface_a) = binding.embed_surface().expect("surface a") else {
            unreachable!("embed_surface returns Embedded");
        };
        let replacement_member = ArenaClaimant::new();
        let rep_arena = binding.arena().clone();
        let rep_m = Rc::clone(&replacement_member);
        let binding_cb = Rc::clone(&binding);
        let nested_ran = Rc::new(Cell::new(false));
        let nested_cb = Rc::clone(&nested_ran);

        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start
                    ) && !nested_cb.replace(true)
                    {
                        // End the swipe reentrantly, then open an unclosed arena contest on pid(1).
                        let _ = binding_cb.dispatch_pointer_on(
                            InputSurface::Embedded(surface_a),
                            &swipe_event(1, TouchpadSwipePhase::End),
                            |_| HitTestResult::new(),
                        );
                        let _ = rep_arena.add(pid(1), &rep_m);
                    }
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));

        lane.enter(|| {
            let _ = binding.dispatch_pointer_on(
                InputSurface::Embedded(surface_a),
                &swipe_event(1, TouchpadSwipePhase::Start),
                |_| path.clone(),
            );
            binding.drain_deferred_arena_resolutions();
        });
        assert_eq!(
            replacement_member.accepted.get(),
            0,
            "outer TouchpadSwipe Start must not close a replacement contest opened after reentrant End"
        );
        binding.arena().abandon(pid(1));

        // Held touchpad swipe contest must be tracked by `surface_a` so `withdraw_surface` abandons it.
        let held_member = ArenaClaimant::new();
        let held_entry: Rc<RefCell<Option<GestureArenaEntry>>> = Rc::default();
        let held_entry_cb = Rc::clone(&held_entry);
        let held_arena = binding.arena().clone();
        let hm_cb = Rc::clone(&held_member);
        let target_hold = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start
                    ) {
                        let e = held_arena.add(pid(2), &hm_cb);
                        e.hold();
                        *held_entry_cb.borrow_mut() = Some(e);
                    }
                })
                .expect("target hold")
        });
        let mut hold_path = HitTestResult::new();
        hold_path.add(HitTestEntry::new(RenderId::new(2)).pointer_target(target_hold));

        lane.enter(|| {
            let _ = binding.dispatch_pointer_on(
                InputSurface::Embedded(surface_a),
                &swipe_event(2, TouchpadSwipePhase::Start),
                |_| hold_path.clone(),
            );
            let _ = binding.dispatch_pointer_on(
                InputSurface::Embedded(surface_a),
                &swipe_event(2, TouchpadSwipePhase::End),
                |_| HitTestResult::new(),
            );
            assert_eq!(held_member.rejected.get(), 0, "still held after End");
            binding.withdraw_surface(surface_a);
        });
        assert_eq!(
            held_member.rejected.get(),
            1,
            "withdraw_surface must abandon a held TouchpadSwipe contest owned by that surface"
        );
    }

    // Subcase C: `TouchpadSwipe(Start)` callback ends the swipe reentrantly (making Start's local
    // `path` the sole owner of two panicking metadata entries) AND panics `"callback-first"` ->
    // `path.retire_metadata` must retire both entries without replacing `"callback-first"`.
    {
        struct DropTracker {
            drops: Rc<Cell<u32>>,
            panic_msg: Option<&'static str>,
        }
        impl Drop for DropTracker {
            fn drop(&mut self) {
                self.drops.set(self.drops.get() + 1);
                if let Some(msg) = self.panic_msg {
                    panic!("{msg}");
                }
            }
        }

        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let drops = Rc::new(Cell::new(0_u32));
        let drops_cb = Rc::clone(&drops);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start
                    ) {
                        binding_cb
                            .handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::End), |_| {
                                HitTestResult::new()
                            });
                        panic!("swipe-start-callback-first");
                    }
                })
                .expect("target")
        });
        let failure = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| {
                    let mut p = HitTestResult::new();
                    p.add(
                        HitTestEntry::new(RenderId::new(1))
                            .pointer_target(target.clone())
                            .metadata(HitMetadata::new(DropTracker {
                                drops: Rc::clone(&drops_cb),
                                panic_msg: Some("swipe-meta-first"),
                            })),
                    );
                    p.add(
                        HitTestEntry::new(RenderId::new(2)).metadata(HitMetadata::new(
                            DropTracker {
                                drops: Rc::clone(&drops_cb),
                                panic_msg: Some("swipe-meta-second"),
                            },
                        )),
                    );
                    p
                });
            }))
        });
        let err = failure.expect_err("first callback panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("swipe-start-callback-first"),
            "Start local path metadata drop panic must not replace earlier callback panic"
        );
        assert_eq!(
            drops.get(),
            2,
            "OpenSwipe::path must retire every metadata entry via retire_metadata without aborting"
        );
    }

    // Subcase D: Closing inside `TouchpadSwipe(Start)` or replacing the swipe inside `Start`
    // skips `arena.close(pointer)` for stale/closed contests; closing inside `TouchpadSwipe(End)`
    // or `PointerEvent::Up` defers detached arena settlement; reentrant displacement beyond two
    // passes and `MAX_SIMULTANEOUS_POINTERS` refuse admission without overwriting open swipes;
    // orphan `Update`/`End` report `sequence() == None`; and unused `hit_test_fn` drops stay
    // contained behind earlier callback panics.
    {
        // D1a: Closing inside `TouchpadSwipe(Start)` does not accept or reject the member.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let member = ArenaClaimant::new();
        let arena_cb = binding.arena().clone();
        let member_cb = Rc::clone(&member);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start
                    ) {
                        let _ = arena_cb.add(pid(1), &member_cb);
                        close_gestures(&binding_cb, CloseMode::PreservingFailure);
                    }
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        lane.enter(|| {
            binding
                .handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| path.clone());
        });
        assert_eq!(
            member.accepted.get(),
            0,
            "TouchpadSwipe Start must not resolve member after closing binding"
        );
        assert_eq!(member.rejected.get(), 0);
    }
    {
        // D1b: Ending the swipe inside `TouchpadSwipe(Start)` and opening a fresh arena contest on
        // the same pointer means `is_current` is false, so outer `Start` must not call
        // `arena.close(pointer)` on the fresh contest.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let fresh_member = ArenaClaimant::new();
        let arena_cb = binding.arena().clone();
        let fresh_cb = Rc::clone(&fresh_member);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start
                    ) {
                        binding_cb
                            .handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::End), |_| {
                                HitTestResult::new()
                            });
                        let _ = arena_cb.add(pid(1), &fresh_cb);
                    }
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        lane.enter(|| {
            binding
                .handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| path.clone());
        });
        assert_eq!(
            fresh_member.accepted.get(),
            0,
            "outer TouchpadSwipe Start must not close a fresh arena contest after sequence changed"
        );
    }
    {
        // D2a: Reentrant displacement beyond two passes refuses admission rather than overwriting
        // the active reentrant swipe on the same pointer.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let swipe2_hits = Rc::new(Cell::new(0_u32));
        let swipe4_updates = Rc::new(Cell::new(0_u32));
        let binding_1 = Rc::clone(&binding);
        let binding_3 = Rc::clone(&binding);
        let swipe2_cb = Rc::clone(&swipe2_hits);
        let swipe4_cb = Rc::clone(&swipe4_updates);

        let (path1, path2) = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let t4 = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s)
                            if matches!(s.phase, TouchpadSwipePhase::Update(_))
                    ) {
                        swipe4_cb.set(swipe4_cb.get() + 1);
                    }
                })
                .expect("t4");
            let mut p4 = HitTestResult::new();
            p4.add(HitTestEntry::new(RenderId::new(4)).pointer_target(t4));

            let t3 = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Cancelled
                    ) {
                        binding_3.handle_pointer_event(
                            &swipe_event(1, TouchpadSwipePhase::Start),
                            |_| p4.clone(),
                        );
                    }
                })
                .expect("t3");
            let mut p3 = HitTestResult::new();
            p3.add(HitTestEntry::new(RenderId::new(3)).pointer_target(t3));

            let t1 = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Cancelled
                    ) {
                        binding_1.handle_pointer_event(
                            &swipe_event(1, TouchpadSwipePhase::Start),
                            |_| p3.clone(),
                        );
                    }
                })
                .expect("t1");
            let mut p1 = HitTestResult::new();
            p1.add(HitTestEntry::new(RenderId::new(1)).pointer_target(t1));

            let t2 = handle
                .register_pointer(move |_| {
                    swipe2_cb.set(swipe2_cb.get() + 1);
                })
                .expect("t2");
            let mut p2 = HitTestResult::new();
            p2.add(HitTestEntry::new(RenderId::new(2)).pointer_target(t2));
            (p1, p2)
        });

        lane.enter(|| {
            binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| {
                path1.clone()
            });
            // Swipe 2 triggers pass 1 (cancels 1 -> opens 3) and pass 2 (cancels 3 -> opens 4),
            // then sees `contains_pointer(1)` is still true and refuses admission.
            binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| {
                path2.clone()
            });
            binding.handle_pointer_event(
                &swipe_event(
                    1,
                    TouchpadSwipePhase::Update(
                        SwipeOffset::try_new(Offset::new(3.0, 0.0)).expect("swipe offset"),
                    ),
                ),
                |_| HitTestResult::new(),
            );
            binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::End), |_| {
                HitTestResult::new()
            });
        });
        assert_eq!(
            swipe2_hits.get(),
            0,
            "displacing Start must be refused when reentrancy still leaves pointer occupied"
        );
        assert_eq!(
            swipe4_updates.get(),
            1,
            "refused Start must not overwrite the reentrantly opened swipe on the same pointer"
        );
    }
    {
        // D2b: When `MAX_SIMULTANEOUS_POINTERS` (32) swipes are open and both evicted swipes
        // reentrantly refill the table to 32, the incoming `Start` sees `len() >= 32` after
        // `displaced_after` and refuses admission without exceeding the cap.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let overflow_hits = Rc::new(Cell::new(0_u32));
        let overflow_cb = Rc::clone(&overflow_hits);
        let binding_101 = Rc::clone(&binding);
        let binding_102 = Rc::clone(&binding);
        let (path_101, path_102, overflow_path) = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let t101 = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Cancelled
                    ) {
                        binding_101.handle_pointer_event(
                            &swipe_event(133, TouchpadSwipePhase::Start),
                            |_| HitTestResult::new(),
                        );
                    }
                })
                .expect("t101");
            let mut p101 = HitTestResult::new();
            p101.add(HitTestEntry::new(RenderId::new(101)).pointer_target(t101));

            let t102 = handle
                .register_pointer(move |dispatch| {
                    if matches!(
                        dispatch.local,
                        PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Cancelled
                    ) {
                        binding_102.handle_pointer_event(
                            &swipe_event(134, TouchpadSwipePhase::Start),
                            |_| HitTestResult::new(),
                        );
                    }
                })
                .expect("t102");
            let mut p102 = HitTestResult::new();
            p102.add(HitTestEntry::new(RenderId::new(102)).pointer_target(t102));

            let t = handle
                .register_pointer(move |_| {
                    overflow_cb.set(overflow_cb.get() + 1);
                })
                .expect("overflow target");
            let mut p = HitTestResult::new();
            p.add(HitTestEntry::new(RenderId::new(99)).pointer_target(t));
            (p101, p102, p)
        });

        let (end_200, end_134) = lane.enter(|| {
            binding.handle_pointer_event(&swipe_event(101, TouchpadSwipePhase::Start), |_| {
                path_101.clone()
            });
            binding.handle_pointer_event(&swipe_event(102, TouchpadSwipePhase::Start), |_| {
                path_102.clone()
            });
            for id in 103_u64..=132 {
                binding.handle_pointer_event(&swipe_event(id, TouchpadSwipePhase::Start), |_| {
                    HitTestResult::new()
                });
            }
            binding.handle_pointer_event(&swipe_event(200, TouchpadSwipePhase::Start), |_| {
                overflow_path.clone()
            });
            let end_200 = binding.dispatch_pointer_on(
                InputSurface::Window,
                &swipe_event(200, TouchpadSwipePhase::End),
                |_| HitTestResult::new(),
            );
            let end_134 = binding.dispatch_pointer_on(
                InputSurface::Window,
                &swipe_event(134, TouchpadSwipePhase::End),
                |_| HitTestResult::new(),
            );
            (end_200, end_134)
        });
        assert_eq!(
            overflow_hits.get(),
            0,
            "TouchpadSwipe Start must be refused when reentrant eviction refills MAX_SIMULTANEOUS_POINTERS"
        );
        assert_eq!(end_200.sequence(), None);
        assert!(
            end_134.sequence().is_some(),
            "reentrantly opened swipe filling the cap must remain open"
        );
    }
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let member = ArenaClaimant::new();
        let arena_cb = binding.arena().clone();
        let member_cb = Rc::clone(&member);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::Start => {
                        let _ = arena_cb.add(pid(1), &member_cb);
                    }
                    PointerEvent::TouchpadSwipe(s) if s.phase == TouchpadSwipePhase::End => {
                        close_gestures(&binding_cb, CloseMode::PreservingFailure);
                    }
                    _ => {}
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        lane.enter(|| {
            binding
                .handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| path.clone());
            binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::End), |_| {
                HitTestResult::new()
            });
        });
        assert_eq!(
            member.accepted.get(),
            0,
            "TouchpadSwipe End must defer detached arena contest when callback closed binding"
        );
        assert_eq!(
            member.rejected.get(),
            0,
            "PreservingFailure close must not reject deferred detached contest"
        );
    }
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let member = ArenaClaimant::new();
        let arena_cb = binding.arena().clone();
        let member_cb = Rc::clone(&member);
        let binding_cb = Rc::clone(&binding);
        let target = lane.enter(|| {
            lane.dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.local {
                    PointerEvent::Down(_) => {
                        let _ = arena_cb.add(pid(1), &member_cb);
                    }
                    PointerEvent::Up(_) => {
                        close_gestures(&binding_cb, CloseMode::PreservingFailure);
                    }
                    _ => {}
                })
                .expect("target")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| path.clone());
            binding.handle_pointer_event(&up(1, Offset::new(5.0, 5.0)), |_| HitTestResult::new());
        });
        assert_eq!(
            member.accepted.get(),
            0,
            "finish_terminal_sequence must defer detached arena contest when Up closed binding"
        );
        assert_eq!(member.rejected.get(), 0);
    }
    {
        // D3a: Orphan `TouchpadSwipe(Update)` and `TouchpadSwipe(End)` sharing a `PointerId` with
        // an active contact both report `sequence() == None`.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let (update_outcome, end_outcome) = lane.enter(|| {
            let down_out = binding.dispatch_pointer_on(
                InputSurface::Window,
                &down(1, Offset::new(5.0, 5.0)),
                |_| HitTestResult::new(),
            );
            assert!(down_out.sequence().is_some());
            let upd = binding.dispatch_pointer_on(
                InputSurface::Window,
                &swipe_event(
                    1,
                    TouchpadSwipePhase::Update(
                        SwipeOffset::try_new(Offset::new(2.0, 0.0)).expect("swipe offset"),
                    ),
                ),
                |_| HitTestResult::new(),
            );
            let end = binding.dispatch_pointer_on(
                InputSurface::Window,
                &swipe_event(1, TouchpadSwipePhase::End),
                |_| HitTestResult::new(),
            );
            (upd, end)
        });
        assert_eq!(
            update_outcome.sequence(),
            None,
            "orphan TouchpadSwipe Update must not report an active contact's InputSequenceId"
        );
        assert_eq!(
            end_outcome.sequence(),
            None,
            "orphan TouchpadSwipe End must not report an active contact's InputSequenceId"
        );
    }
    {
        // D3b: Unused `hit_test_fn` whose `Drop` panics on `TouchpadSwipe(Update)` and
        // `TouchpadSwipe(End)` stays contained behind an earlier callback panic without aborting.
        struct PanicOnDrop(&'static str);
        impl Drop for PanicOnDrop {
            fn drop(&mut self) {
                panic!("{}", self.0);
            }
        }

        for phase in [
            TouchpadSwipePhase::Update(
                SwipeOffset::try_new(Offset::new(4.0, 0.0)).expect("swipe offset"),
            ),
            TouchpadSwipePhase::End,
        ] {
            let lane = InteractionLane::try_new().expect("lane");
            let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
            let target = lane.enter(|| {
                lane.dispatch_handle()
                    .register_pointer(move |dispatch| {
                        assert!(
                            matches!(
                                dispatch.local,
                                PointerEvent::TouchpadSwipe(s)
                                    if s.phase == TouchpadSwipePhase::Start
                            ),
                            "swipe-callback-first"
                        );
                    })
                    .expect("target")
            });
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            let failure = lane.enter(|| {
                binding.handle_pointer_event(&swipe_event(1, TouchpadSwipePhase::Start), |_| {
                    path.clone()
                });
                let guard = PanicOnDrop("unused-hittest-drop");
                catch_unwind(AssertUnwindSafe(move || {
                    binding.handle_pointer_event(&swipe_event(1, phase), move |_| {
                        let _ = &guard;
                        HitTestResult::new()
                    });
                }))
            });
            let err = failure.expect_err("earlier swipe callback panic must propagate");
            assert_eq!(
                payload_text(err.as_ref()),
                Some("swipe-callback-first"),
                "panicking drop of unused hit_test_fn on {phase:?} must stay contained"
            );
        }
    }
}

#[test]
fn refused_tail_suppresses_button_change_pressed_released_and_subsequent_move() {
    use flui_platform::input::pointer::{
        ButtonChange, PointerButton, PointerPress, PointerRelease, PointerRole,
    };

    let binding = GestureBinding::new();
    let pointer = PointerSource::new(
        PointerId::try_from(1_u64).expect("nonzero pointer"),
        PointerKind::Mouse,
    )
    .with_device(DeviceId::try_from(1_u64).expect("nonzero device"))
    .with_role(PointerRole::Primary);
    let primary = PointerButtons::only(PointerButton::PRIMARY);
    let both = primary.with(PointerButton::SECONDARY);
    let pos = PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite");

    let down = PointerEvent::Down(PointerPress::new(
        pointer,
        PointerButton::PRIMARY,
        primary,
        PointerSample::new(EventTime::from_nanos(1_000), pos),
    ));
    binding.handle_pointer_event(&down, |_| HitTestResult::new());
    assert_eq!(binding.active_pointer_count(), 1);

    // Put the active pointer contact into `refused_tail` (as OS focus loss does).
    binding.cancel_active_pointers();

    let hit_tests = Rc::new(Cell::new(0_u32));
    let router_hits = Rc::new(Cell::new(0_u32));
    let router_hits_cb = Rc::clone(&router_hits);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |_| {
            router_hits_cb.set(router_hits_cb.get() + 1);
        }));

    let pressed = PointerEvent::ButtonChange(ButtonChange::Pressed(PointerPress::new(
        pointer,
        PointerButton::SECONDARY,
        both,
        PointerSample::new(EventTime::from_nanos(2_000), pos),
    )));
    let released = PointerEvent::ButtonChange(ButtonChange::Released(PointerRelease::new(
        pointer,
        PointerButton::SECONDARY,
        primary,
        PointerSample::new(EventTime::from_nanos(3_000), pos),
    )));
    let held_move = PointerEvent::Move(PointerMove::new(
        pointer,
        primary,
        PointerSample::new(EventTime::from_nanos(4_000), pos),
    ));

    for event in [&pressed, &released, &held_move] {
        let hit_tests_cb = Rc::clone(&hit_tests);
        binding.handle_pointer_event(event, |_| {
            hit_tests_cb.set(hit_tests_cb.get() + 1);
            HitTestResult::new()
        });
    }

    assert_eq!(
        hit_tests.get(),
        0,
        "ButtonChange (Pressed/Released) and held Move on refused_tail must not hit-test"
    );
    assert_eq!(
        router_hits.get(),
        0,
        "ButtonChange (Pressed/Released) and held Move on refused_tail must not reach PointerRouter"
    );
}
