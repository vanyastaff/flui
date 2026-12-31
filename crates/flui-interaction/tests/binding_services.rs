//! `GestureBinding`'s services through the public binding: keyed by
//! `InputSurface`, and drained only after the dispatch that closed them
//! (ADR-0217 §2, ADR-0207 §5 and §8).

use flui_interaction::gesture::GestureContest;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use flui_foundation::geometry::Offset;
use flui_interaction::__runtime::{CloseMode, close_gestures};
use flui_interaction::events::{
    PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id, make_scroll_event,
    make_up_event_for_id,
};
use flui_interaction::{
    binding::{ContactlessSource, GestureBinding},
    gesture::GestureArenaMember,
    ids::{InputSurface, PointerId},
    pointer::{
        EventPropagation, HitTestEntry, HitTestResult, InteractionLane, PointerRouteHandler,
        RenderId,
    },
};
use flui_platform::input::pointer::ScrollPhase;
use static_assertions::{assert_impl_all, assert_not_impl_any};

assert_not_impl_any!(GestureBinding: Send, Sync);
assert_impl_all!(InputSurface: Copy, Send, Sync);

fn run_rows(rows: &[(&str, fn())]) {
    for &(name, row) in rows {
        if let Err(payload) = std::panic::catch_unwind(row) {
            eprintln!("row `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

fn pointer(id: u64) -> PointerId {
    PointerId::try_from(id).expect("nonzero pointer id")
}

fn hover(id: u64, at: Offset<f64>) -> PointerEvent {
    make_move_event_for_id(pointer(id), at, PointerKind::Mouse).expect("finite hover")
}

fn wheel(phase: ScrollPhase) -> PointerEvent {
    let PointerEvent::Scroll(mut scroll) =
        make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
    else {
        unreachable!("a scroll helper builds a scroll")
    };
    scroll.phase = Some(phase);
    PointerEvent::Scroll(scroll)
}

/// Count every Move the binding's pointer router delivers.
fn count_router_moves(binding: &GestureBinding) -> Rc<Cell<usize>> {
    let moves = Rc::new(Cell::new(0));
    let seen = Rc::clone(&moves);
    let handler: PointerRouteHandler = Rc::new(move |event| {
        if matches!(event, PointerEvent::Move(_)) {
            seen.set(seen.get() + 1);
        }
    });
    binding.pointer_router().add_global_handler(handler);
    moves
}

#[test]
fn binding_services_are_keyed_by_surface() {
    run_rows(&[
        (
            "hover_moves_on_two_surfaces_coalesce_apart",
            hover_moves_on_two_surfaces_coalesce_apart,
        ),
        (
            "hover_position_is_kept_per_surface",
            hover_position_is_kept_per_surface,
        ),
        (
            "a_wheel_latch_stays_on_its_surface",
            a_wheel_latch_stays_on_its_surface,
        ),
        (
            "a_contact_stays_with_the_surface_that_admitted_it",
            a_contact_stays_with_the_surface_that_admitted_it,
        ),
        (
            "embedded_surfaces_are_distinct",
            embedded_surfaces_are_distinct,
        ),
        (
            "withdrawing_a_surface_ends_what_it_has_open",
            withdrawing_a_surface_ends_what_it_has_open,
        ),
    ]);
}

fn hover_moves_on_two_surfaces_coalesce_apart() {
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let moves = count_router_moves(&binding);
    binding.handle_pointer_event(&hover(1, Offset::new(1.0, 1.0)), |_| HitTestResult::new());
    let _ = binding.dispatch_pointer_on(embedded, &hover(1, Offset::new(2.0, 2.0)), |_| {
        HitTestResult::new()
    });
    assert_eq!(
        binding.pending_move_count(),
        2,
        "one queued move per surface"
    );
    assert_eq!(binding.flush_pending_moves(), 2);
    assert_eq!(
        moves.get(),
        2,
        "neither surface's last hover replaced the other's"
    );
}

fn hover_position_is_kept_per_surface() {
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let PointerEvent::Move(update) = hover(1, Offset::new(5.0, 5.0)) else {
        unreachable!("a move helper builds a move")
    };
    let _ = binding.dispatch_pointer_on(embedded, &PointerEvent::Move(update.clone()), |_| {
        HitTestResult::new()
    });
    assert_eq!(
        binding.mouse_tracker().source_position(&update.pointer),
        None,
        "hovering an embedded surface leaves the window's hover untouched"
    );
    binding.handle_pointer_event(&hover(1, Offset::new(7.0, 7.0)), |_| HitTestResult::new());
    assert_eq!(
        binding.mouse_tracker().source_position(&update.pointer),
        Some(Offset::new(7.0, 7.0))
    );
}

fn a_wheel_latch_stays_on_its_surface() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let window_consumed = Rc::new(Cell::new(0));
    let embedded_consumed = Rc::new(Cell::new(0));
    lane.enter(|| {
        let path_for = |counter: &Rc<Cell<usize>>, id| {
            let calls = Rc::clone(counter);
            let target = handle
                .register_scroll(move |_| {
                    calls.set(calls.get() + 1);
                    EventPropagation::Stop
                })
                .expect("scroll consumer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(id)).scroll_target(target));
            path
        };
        let window_path = path_for(&window_consumed, 1);
        let embedded_path = path_for(&embedded_consumed, 2);
        binding.handle_pointer_event(&wheel(ScrollPhase::Began), |_| window_path.clone());
        let _ = binding.dispatch_pointer_on(embedded, &wheel(ScrollPhase::Changed), |_| {
            embedded_path.clone()
        });
        binding.handle_pointer_event(&wheel(ScrollPhase::Changed), |_| embedded_path.clone());
    });
    assert_eq!(
        (window_consumed.get(), embedded_consumed.get()),
        (2, 1),
        "the window's latch neither captures the embedded surface nor yields to it"
    );
}

fn a_contact_stays_with_the_surface_that_admitted_it() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let log = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let seen = Rc::clone(&log);
        let target = handle
            .register_pointer(move |dispatch| {
                seen.borrow_mut().push(match dispatch.global {
                    PointerEvent::Down(_) => "down",
                    PointerEvent::Move(_) => "move",
                    PointerEvent::Up(_) => "up",
                    _ => "other",
                });
            })
            .expect("window target");
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        let id = pointer(3);
        binding.handle_pointer_event(
            &make_down_event_for_id(id, Offset::ZERO, PointerKind::Touch).expect("down"),
            |_| path.clone(),
        );
        // The drag left the window: the embedded surface reports its tail.
        let _ = binding.dispatch_pointer_on(
            embedded,
            &make_move_event_for_id(id, Offset::new(4.0, 0.0), PointerKind::Touch).expect("move"),
            |_| -> HitTestResult { panic!("a captured touch contact is not hit-tested") },
        );
        assert_eq!(binding.flush_pending_moves(), 1);
        let _ = binding.dispatch_pointer_on(
            embedded,
            &make_up_event_for_id(id, Offset::new(4.0, 0.0), PointerKind::Touch).expect("up"),
            |_| -> HitTestResult { panic!("a terminal is not hit-tested") },
        );
    });
    assert_eq!(*log.borrow(), ["down", "move", "up"]);
    assert_eq!(binding.active_pointer_count(), 0);
}

fn embedded_surfaces_are_distinct() {
    let binding = GestureBinding::new();
    let first = binding.embed_surface().expect("first surface");
    let second = binding.embed_surface().expect("second surface");
    assert_ne!(first, second);
    assert_ne!(first, InputSurface::Window);
}

/// Withdrawing an embedded surface cancels its contacts and refuses their
/// tail, and ends its wheel latch, so the next packet is routed afresh; the
/// window's contact goes on.
fn withdrawing_a_surface_ends_what_it_has_open() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let InputSurface::Embedded(id) = embedded else {
        panic!("embed_surface mints an embedded surface")
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let (latched, fresh) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    lane.enter(|| {
        let contact_path = |name: &'static str, id| {
            let seen = Rc::clone(&log);
            let target = handle
                .register_pointer(move |dispatch| {
                    seen.borrow_mut().push(match dispatch.global {
                        PointerEvent::Down(_) => format!("{name} down"),
                        PointerEvent::Up(_) => format!("{name} up"),
                        PointerEvent::Cancel(_) => format!("{name} cancel"),
                        _ => format!("{name} other"),
                    });
                })
                .expect("pointer target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(id)).pointer_target(target));
            path
        };
        let wheel_path = |counter: &Rc<Cell<usize>>, id| {
            let calls = Rc::clone(counter);
            let target = handle
                .register_scroll(move |_| {
                    calls.set(calls.get() + 1);
                    EventPropagation::Stop
                })
                .expect("scroll consumer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(id)).scroll_target(target));
            path
        };
        let window = contact_path("window", 1);
        let surface = contact_path("surface", 2);
        let old_wheel = wheel_path(&latched, 3);
        let new_wheel = wheel_path(&fresh, 4);
        binding.handle_pointer_event(
            &make_down_event_for_id(pointer(4), Offset::ZERO, PointerKind::Touch).expect("down"),
            |_| window.clone(),
        );
        let _ = binding.dispatch_pointer_on(
            embedded,
            &make_down_event_for_id(pointer(3), Offset::ZERO, PointerKind::Touch).expect("down"),
            |_| surface.clone(),
        );
        let _ = binding
            .dispatch_pointer_on(embedded, &wheel(ScrollPhase::Began), |_| old_wheel.clone());

        binding.withdraw_surface(id);

        let _ = binding.dispatch_pointer_on(embedded, &wheel(ScrollPhase::Changed), |_| {
            new_wheel.clone()
        });
        let _ = binding.dispatch_pointer_on(
            embedded,
            &make_up_event_for_id(pointer(3), Offset::ZERO, PointerKind::Touch).expect("up"),
            |_| surface.clone(),
        );
        binding.handle_pointer_event(
            &make_up_event_for_id(pointer(4), Offset::ZERO, PointerKind::Touch).expect("up"),
            |_| window.clone(),
        );
    });
    assert_eq!(
        *log.borrow(),
        ["window down", "surface down", "surface cancel", "window up"],
        "the surface's contact is cancelled and its Up refused; the window's ends as usual"
    );
    assert_eq!(
        (latched.get(), fresh.get()),
        (1, 1),
        "the wheel packet after the withdrawal is routed afresh"
    );
    assert_eq!(binding.active_pointer_count(), 0);
}

// ----------------------------------------------------------------------------
// Close during dispatch
// ----------------------------------------------------------------------------

/// An arena member that logs its rejection and may run `on_reject` then.
struct LoggingMember {
    log: Rc<RefCell<Vec<&'static str>>>,
    on_reject: Box<dyn Fn()>,
}

impl GestureArenaMember for LoggingMember {
    fn accept_gesture(&self, _: GestureContest) {
        self.log.borrow_mut().push("accept");
    }

    fn reject_gesture(&self, _: GestureContest) {
        self.log.borrow_mut().push("reject");
        (self.on_reject)();
    }
}

/// A binding whose first global router handler closes it on Down, and whose
/// arena holds a member for another, still-open contact.
struct ClosingBinding {
    binding: Rc<GestureBinding>,
    log: Rc<RefCell<Vec<&'static str>>>,
    _member: Rc<LoggingMember>,
}

impl ClosingBinding {
    /// Press a fresh contact, then log that the dispatch returned.
    fn press(&self) {
        self.binding.handle_pointer_event(
            &make_down_event_for_id(pointer(1), Offset::ZERO, PointerKind::Touch).expect("down"),
            |_| HitTestResult::new(),
        );
        self.log.borrow_mut().push("returned");
    }

    fn log(&self) -> Vec<&'static str> {
        self.log.borrow().clone()
    }
}

fn closing_binding(on_reject: impl Fn(&Weak<GestureBinding>) + 'static) -> ClosingBinding {
    closing_binding_then(|| {}, on_reject)
}

/// [`closing_binding`] whose closing handler runs `after_close` once it closed.
fn closing_binding_then(
    after_close: impl Fn() + 'static,
    on_reject: impl Fn(&Weak<GestureBinding>) + 'static,
) -> ClosingBinding {
    let binding = Rc::new(GestureBinding::new());
    let log = Rc::new(RefCell::new(Vec::new()));
    let weak = Rc::downgrade(&binding);
    let member = Rc::new(LoggingMember {
        log: Rc::clone(&log),
        on_reject: Box::new(move || on_reject(&weak)),
    });
    let _entry = binding.arena().add(pointer(9), &member);
    let closer_log = Rc::clone(&log);
    let closer_binding = Rc::downgrade(&binding);
    let closer: PointerRouteHandler = Rc::new(move |event| {
        if matches!(event, PointerEvent::Down(_)) {
            let binding = closer_binding.upgrade().expect("binding");
            close_gestures(&binding, CloseMode::Ordinary);
            closer_log.borrow_mut().push("closed");
            after_close();
        }
    });
    binding.pointer_router().add_global_handler(closer);
    let later_log = Rc::clone(&log);
    let later: PointerRouteHandler = Rc::new(move |_| later_log.borrow_mut().push("later"));
    binding.pointer_router().add_global_handler(later);
    ClosingBinding {
        binding,
        log,
        _member: member,
    }
}

#[test]
fn a_closed_binding_drains_services_after_dispatch() {
    run_rows(&[
        (
            "a_close_from_a_callback_retires_after_the_dispatch",
            a_close_from_a_callback_retires_after_the_dispatch,
        ),
        (
            "a_close_from_a_contactless_dispatch_retires_after_it",
            a_close_from_a_contactless_dispatch_retires_after_it,
        ),
        (
            "a_drain_callback_that_dispatches_is_refused",
            a_drain_callback_that_dispatches_is_refused,
        ),
        (
            "a_drain_callback_that_closes_again_settles_once",
            a_drain_callback_that_closes_again_settles_once,
        ),
        (
            "a_callback_that_closes_then_panics_retires_preserving_its_failure",
            a_callback_that_closes_then_panics_retires_preserving_its_failure,
        ),
    ]);
}

fn a_callback_that_closes_then_panics_retires_preserving_its_failure() {
    let fixture = closing_binding_then(
        || std::panic::panic_any("closer failed"),
        |_| panic!("a preserving retirement runs no rejection"),
    );
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fixture.press()))
        .expect_err("the callback's failure reaches the dispatch's caller");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"closer failed"),
        "the first failure is the callback's, not the retirement's"
    );
    assert_eq!(
        fixture.log(),
        ["closed"],
        "neither the later handler nor the arena member ran after the failure"
    );
    let binding = &fixture.binding;
    assert_eq!(binding.active_pointer_count(), 0);
    assert!(binding.arena().is_empty(), "the arena retired its members");
    binding.handle_pointer_event(
        &make_down_event_for_id(pointer(2), Offset::ZERO, PointerKind::Touch).expect("down"),
        |_| panic!("a closed binding hit-tests nothing"),
    );
}

fn a_close_from_a_callback_retires_after_the_dispatch() {
    let fixture = closing_binding(|_| {});
    fixture.press();
    let binding = &fixture.binding;
    assert_eq!(
        fixture.log(),
        ["closed", "reject", "returned"],
        "the close withdrew the router at once and rejected the arena only after its handler returned"
    );
    assert_eq!(binding.active_pointer_count(), 0);
    assert!(binding.arena().is_empty());
}

fn a_close_from_a_contactless_dispatch_retires_after_it() {
    let fixture = closing_binding(|_| {});
    let binding = &fixture.binding;
    let action = binding
        .begin_contactless(ContactlessSource::Assistive)
        .expect("an id to issue");
    binding.dispatch_contactless(action.id, || {
        close_gestures(binding, CloseMode::Ordinary);
        fixture.log.borrow_mut().push("closed");
    });
    fixture.log.borrow_mut().push("returned");
    assert_eq!(
        fixture.log(),
        ["closed", "reject", "returned"],
        "an assistive action's close rejects the arena only after the action returned"
    );
}

fn a_drain_callback_that_dispatches_is_refused() {
    let fixture = closing_binding(|binding| {
        let binding = binding.upgrade().expect("binding");
        binding.handle_pointer_event(
            &make_down_event_for_id(pointer(2), Offset::ZERO, PointerKind::Touch).expect("down"),
            |_| panic!("a closed binding hit-tests nothing"),
        );
        assert_eq!(binding.flush_pending_moves(), 0);
    });
    fixture.press();
    assert_eq!(fixture.log(), ["closed", "reject", "returned"]);
    assert_eq!(fixture.binding.active_pointer_count(), 0);
}

fn a_drain_callback_that_closes_again_settles_once() {
    let fixture = closing_binding(|binding| {
        let binding = binding.upgrade().expect("binding");
        close_gestures(&binding, CloseMode::Ordinary);
    });
    fixture.press();
    assert_eq!(
        fixture.log(),
        ["closed", "reject", "returned"],
        "the reentrant close is settled after the drain, without a second rejection"
    );
    assert!(fixture.binding.arena().is_empty());
}

// ----------------------------------------------------------------------------
// Nested dispatch
// ----------------------------------------------------------------------------

type Heard = Rc<RefCell<Vec<&'static str>>>;

fn heard_name(event: &PointerEvent) -> &'static str {
    use flui_platform::input::pointer::CancelReason;
    match event {
        PointerEvent::Down(_) => "down",
        PointerEvent::Move(_) => "move",
        PointerEvent::Up(_) => "up",
        PointerEvent::Cancel(cancel) if cancel.reason == CancelReason::Claimed => "claimed",
        PointerEvent::Cancel(_) => "cancel",
        _ => "other",
    }
}

/// A route whose leaf feeds a horizontal drag and runs `after` on each event
/// it hears, and whose parent feeds a vertical rival and logs what it
/// hears: a horizontal Move makes the drag claim the contact. The caller keeps
/// the returned recognizers alive for as long as the route is used.
fn claiming_route(
    lane: &InteractionLane,
    binding: &GestureBinding,
    after: impl Fn(&PointerEvent) + 'static,
) -> (HitTestResult, Heard, Box<dyn std::any::Any>) {
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, RecognizerSet};
    let winner =
        DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal).build();
    let loser = DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Vertical).build();
    let heard = Heard::default();
    let route = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let mut set = RecognizerSet::default();
        set.attach(&winner);
        let inner = handle
            .register_pointer(move |dispatch| {
                set.dispatch(dispatch);
                after(dispatch.local);
            })
            .expect("winner target");
        let log = Rc::clone(&heard);
        let mut rival = RecognizerSet::default();
        rival.attach(&loser);
        let outer = handle
            .register_pointer(move |dispatch| {
                log.borrow_mut().push(heard_name(dispatch.local));
                rival.dispatch(dispatch);
            })
            .expect("rival target");
        let mut route = HitTestResult::new();
        route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
        route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(outer));
        route
    });
    (route, heard, Box::new((winner, loser)))
}

fn touch_down(id: u64) -> PointerEvent {
    make_down_event_for_id(pointer(id), Offset::ZERO, PointerKind::Touch).expect("down")
}

fn touch_move(id: u64, x: f64) -> PointerEvent {
    make_move_event_for_id(pointer(id), Offset::new(x, 0.0), PointerKind::Touch).expect("move")
}

fn touch_up(id: u64, x: f64) -> PointerEvent {
    make_up_event_for_id(pointer(id), Offset::new(x, 0.0), PointerKind::Touch).expect("up")
}

/// The rest of a claimed contact's route hears one `Cancel(Claimed)` after
/// the claiming packet reached it, whatever the winner's callback dispatches.
#[test]
fn a_nested_dispatch_settles_each_claim_once_its_packet_is_delivered() {
    run_rows(&[
        (
            "a_nested_dispatch_leaves_the_outer_claim_to_the_outer_dispatch",
            a_nested_dispatch_leaves_the_outer_claim_to_the_outer_dispatch,
        ),
        (
            "a_contact_claimed_and_ended_in_a_nested_dispatch_cancels_its_rival",
            a_contact_claimed_and_ended_in_a_nested_dispatch_cancels_its_rival,
        ),
    ]);
}

fn a_nested_dispatch_leaves_the_outer_claim_to_the_outer_dispatch() {
    let lane = InteractionLane::try_new().expect("lane");
    let binding = Rc::new(GestureBinding::new());
    let nested = Rc::downgrade(&binding);
    // A hover of another mouse, dispatched from the winner's callback.
    let (route, heard, _recognizers) = claiming_route(&lane, &binding, move |event| {
        if matches!(event, PointerEvent::Move(_)) {
            let binding = nested.upgrade().expect("binding");
            binding.handle_pointer_event(&hover(9, Offset::ZERO), |_| HitTestResult::new());
        }
    });
    let send = |event: PointerEvent| {
        lane.enter(|| {
            binding.handle_pointer_event(&event, |_| route.clone());
            binding.flush_pending_moves();
            binding.drain_deferred_arena_resolutions();
        });
    };
    send(touch_down(4));
    send(touch_move(4, 60.0));
    send(touch_up(4, 60.0));
    assert_eq!(
        *heard.borrow(),
        ["down", "move", "claimed"],
        "the rival heard the claiming Move before its Cancel(Claimed)"
    );
}

fn a_contact_claimed_and_ended_in_a_nested_dispatch_cancels_its_rival() {
    let lane = InteractionLane::try_new().expect("lane");
    let binding = Rc::new(GestureBinding::new());
    let (claimed, heard, _claimed_recognizers) = claiming_route(&lane, &binding, |_| {});
    // Another contact's Down callback delivers the claiming Move of the
    // first contact and lifts it, before the Down's dispatch returns.
    let nested = Rc::downgrade(&binding);
    let (driver, _, _driver_recognizers) = claiming_route(&lane, &binding, move |event| {
        if !matches!(event, PointerEvent::Down(_)) {
            return;
        }
        let binding = nested.upgrade().expect("binding");
        binding.handle_pointer_event(&touch_move(5, 60.0), |_| HitTestResult::new());
        binding.flush_pending_moves();
        binding.handle_pointer_event(&touch_up(5, 60.0), |_| HitTestResult::new());
    });
    let send = |event: PointerEvent, route: &HitTestResult| {
        lane.enter(|| {
            binding.handle_pointer_event(&event, |_| route.clone());
            binding.flush_pending_moves();
            binding.drain_deferred_arena_resolutions();
        });
    };
    send(touch_down(5), &claimed);
    send(touch_down(3), &driver);
    assert_eq!(
        binding.active_pointer_count(),
        1,
        "the nested Up ended its contact"
    );
    assert_eq!(
        *heard.borrow(),
        ["down", "move", "claimed"],
        "the claimed contact's rival heard its Cancel(Claimed) before the contact ended"
    );
}

/// A Down whose hit test panics still closes the contact's arena before the
/// panic resumes, so a recognizer that joined the arena earlier is not left
/// waiting on a contest nobody will close.
#[test]
fn a_down_whose_hit_test_panics_still_closes_the_arena() {
    use flui_interaction::gesture::GestureRecognizer as _;

    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let contact = pointer(1);
    // A tap that reports taps joins the contact's arena.
    let recognizer =
        flui_interaction::gesture::TapGestureRecognizer::builder(binding.arena().clone())
            .on_tap(|_| {})
            .build();
    let down =
        make_down_event_for_id(contact, Offset::new(4.0, 7.0), PointerKind::Touch).expect("down");
    recognizer.add_pointer(flui_interaction::pointer::PointerDispatch::at_root(&down));
    assert!(binding.arena().is_open(contact));

    let unwind = lane.enter(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            binding.handle_pointer_event(&down, |_| panic!("route panic"));
        }))
    });

    let payload = unwind.expect_err("the hit-test panic propagates");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"route panic"));
    assert!(
        !binding.arena().is_open(contact),
        "Down must close the arena before the hit-test panic resumes"
    );
}

#[test]
fn a_binding_created_with_settings_reports_them_as_its_defaults() {
    let held = flui_interaction::gesture::GestureSettings::default()
        .with_long_press_timeout(std::time::Duration::from_millis(1300));
    let profiles = flui_interaction::gesture::GestureProfiles::uniform(
        flui_interaction::gesture::GestureSettings::default(),
    )
    .with_kind(PointerKind::Mouse, held);
    let binding = GestureBinding::with_settings(profiles.clone());
    assert_eq!(binding.default_profiles(), profiles);
    assert_ne!(
        binding.default_profiles(),
        GestureBinding::new().default_profiles(),
        "the profiles differ from the defaults, so the read shows which ones the binding kept"
    );
}

#[test]
fn ordinary_close_during_up_defers_terminal_arena_settlement() {
    for panics_after_close in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = Rc::new(GestureBinding::new());
        let log = Rc::new(RefCell::new(Vec::new()));
        let member = Rc::new(LoggingMember {
            log: Rc::clone(&log),
            on_reject: Box::new(|| {}),
        });
        let entry: Rc<RefCell<Option<flui_interaction::gesture::GestureArenaEntry>>> =
            Rc::new(RefCell::new(None));

        let weak_binding = Rc::downgrade(&binding);
        let member_cb = Rc::clone(&member);
        let entry_cb = Rc::clone(&entry);
        let route = lane.enter(|| {
            let target = handle
                .register_pointer(move |dispatch| {
                    let binding = weak_binding.upgrade().expect("binding");
                    match dispatch.global {
                        PointerEvent::Down(down) => {
                            *entry_cb.borrow_mut() =
                                Some(binding.arena().add(down.pointer.id, &member_cb));
                        }
                        PointerEvent::Up(_) => {
                            close_gestures(&binding, CloseMode::Ordinary);
                            if panics_after_close {
                                std::panic::panic_any("up closer failed");
                            }
                        }
                        _ => {}
                    }
                })
                .expect("target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            path
        });

        let down =
            make_down_event_for_id(pointer(7), Offset::ZERO, PointerKind::Touch).expect("down");
        let up = make_up_event_for_id(pointer(7), Offset::ZERO, PointerKind::Touch).expect("up");
        lane.enter(|| {
            binding.handle_pointer_event(&down, |_| route.clone());
        });

        let result = lane.enter(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                binding.handle_pointer_event(&up, |_| route.clone());
            }))
        });

        if panics_after_close {
            let payload = result.expect_err("panic after Ordinary close must resume");
            assert_eq!(payload.downcast_ref::<&str>(), Some(&"up closer failed"));
            assert!(
                log.borrow().is_empty(),
                "preserving retirement must run neither accept nor reject: {:?}",
                log.borrow()
            );
        } else {
            result.expect("Ordinary close without panic succeeds");
            assert_eq!(
                *log.borrow(),
                ["reject"],
                "Ordinary close during Up must reject via deferred retirement, never accept"
            );
        }
    }

    // Panic during `retire_closed(Ordinary)` -> `drain_capture_losses(None)` -> `finish_terminal_sequence`:
    // once the queued `Move` panics on a closed binding, subsequent terminal `Cancel` delivery and
    // arena settlement must be suppressed under preserving escalation.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = Rc::new(GestureBinding::new());
        let log = Rc::new(RefCell::new(Vec::new()));
        let member = Rc::new(LoggingMember {
            log: Rc::clone(&log),
            on_reject: Box::new(|| {}),
        });
        let entry: Rc<RefCell<Option<flui_interaction::gesture::GestureArenaEntry>>> =
            Rc::new(RefCell::new(None));
        let capture: Rc<RefCell<Option<flui_interaction::pointer::PointerCapture>>> =
            Rc::new(RefCell::new(None));

        let weak_binding = Rc::downgrade(&binding);
        let member_cb = Rc::clone(&member);
        let entry_cb = Rc::clone(&entry);
        let capture_cb = Rc::clone(&capture);
        let log_cb = Rc::clone(&log);
        let route = lane.enter(|| {
            let target = handle
                .register_pointer(move |dispatch| {
                    let binding = weak_binding.upgrade().expect("binding");
                    match dispatch.global {
                        PointerEvent::Down(down) => {
                            *entry_cb.borrow_mut() =
                                Some(binding.arena().add(down.pointer.id, &member_cb));
                            *capture_cb.borrow_mut() = dispatch.capture().ok();
                        }
                        PointerEvent::Move(_) => {
                            log_cb.borrow_mut().push("move");
                            std::panic::panic_any("close drain move failed");
                        }
                        PointerEvent::Cancel(_) => {
                            log_cb.borrow_mut().push("cancel");
                        }
                        _ => {}
                    }
                })
                .expect("target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            path
        });

        let down =
            make_down_event_for_id(pointer(8), Offset::ZERO, PointerKind::Touch).expect("down");
        let moved = make_move_event_for_id(pointer(8), Offset::new(4.0, 0.0), PointerKind::Touch)
            .expect("move");
        lane.enter(|| {
            binding.handle_pointer_event(&down, |_| route.clone());
            // Queue a Move without flushing so `finish_terminal_sequence` flushes it on capture loss.
            binding.handle_pointer_event(&moved, |_| route.clone());
            // Release capture so `retire_closed(Ordinary)` enters `drain_capture_losses(None)`.
            drop(capture.borrow_mut().take());
        });

        let payload = lane
            .enter(|| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    close_gestures(&binding, CloseMode::Ordinary);
                }))
            })
            .expect_err("panic during close drain must resume");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"close drain move failed")
        );
        assert_eq!(
            *log.borrow(),
            ["move"],
            "panic during Ordinary close drain must suppress subsequent Cancel dispatch and arena reject"
        );
    }
}
