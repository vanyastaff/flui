//! Public-contract tests for the inert ADR-0027 owner-local interaction lane.

use flui_interaction::gesture::GestureContest;
use flui_interaction::pointer::MouseRegionTarget;
use flui_interaction::pointer::{
    HitMetadata, HitTestEntry, InteractionDispatchError, InteractionDispatchHandle,
    InteractionLane, PointerTarget, RenderId, ResolvedRouteToken,
};
use static_assertions::{assert_impl_all, assert_not_impl_any};

/// A transform-less hit entry addressing `target`, for resolver tests.
fn hit_entry(target: PointerTarget) -> HitTestEntry {
    HitTestEntry::new(RenderId::new(1)).pointer_target(target)
}

fn router_registration_reentry_keeps_fresh_work_for_the_next_event() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_move_event_for_id};
    use flui_interaction::{
        ids::PointerId,
        pointer::{PointerRouteHandler, PointerRouter},
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };
    for global in [false, true] {
        for fails in [false, true] {
            let router = Rc::new(PointerRouter::new());
            let pointer = PointerId::try_from(1_u64).expect("pointer");
            let log = Rc::new(RefCell::new(Vec::new()));
            let later_log = Rc::clone(&log);
            let later: PointerRouteHandler = Rc::new(move |_| later_log.borrow_mut().push("later"));
            let weak_router = Rc::downgrade(&router);
            let later_registration = Rc::clone(&later);
            let first_log = Rc::clone(&log);
            let changed = Cell::new(false);
            let first: PointerRouteHandler = Rc::new(move |_| {
                first_log.borrow_mut().push("first");
                if !changed.replace(true) {
                    let router = weak_router.upgrade().expect("router");
                    if global {
                        assert!(router.remove_global_handler(&later_registration));
                        router.add_global_handler(Rc::clone(&later_registration));
                        router.add_global_handler(Rc::clone(&later_registration));
                    } else {
                        assert!(router.remove_route(pointer, &later_registration));
                        router.add_route(pointer, Rc::clone(&later_registration));
                        router.add_route(pointer, Rc::clone(&later_registration));
                    }
                    assert!(!fails, "router replacement first failure");
                }
            });
            let healthy_log = Rc::clone(&log);
            let healthy: PointerRouteHandler =
                Rc::new(move |_| healthy_log.borrow_mut().push("healthy"));
            for handler in [first, Rc::clone(&later), later, healthy] {
                if global {
                    router.add_global_handler(handler);
                } else {
                    router.add_route(pointer, handler);
                }
            }
            let event =
                make_move_event_for_id(pointer, Offset::ZERO, PointerKind::Touch).expect("motion");
            let result = catch_unwind(AssertUnwindSafe(|| router.route(&event)));
            if fails {
                assert_eq!(
                    result
                        .expect_err("first callback failure")
                        .downcast_ref::<&str>(),
                    Some(&"router replacement first failure")
                );
            } else {
                assert!(result.is_ok());
            }
            assert_eq!(
                *log.borrow(),
                ["first", "healthy"],
                "old duplicate registrations were removed, not revived"
            );
            log.borrow_mut().clear();
            router.route(&event);
            assert_eq!(
                *log.borrow(),
                ["first", "healthy", "later", "later"],
                "new duplicates are independent admitted registrations"
            );
        }
    }
}

thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static ROUTER_DIAGNOSTIC: std::cell::RefCell<Option<std::rc::Rc<flui_interaction::pointer::PointerRouter>>> = const { std::cell::RefCell::new(None) };
}

struct RouterDiagnosticRead;

impl tracing::Subscriber for RouterDiagnosticRead {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().ends_with("::pointer_router")
            && *metadata.level() == tracing::Level::TRACE
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        let router = ROUTER_DIAGNOSTIC.with(|slot| slot.borrow().as_ref().cloned());
        if let Some(router) = router {
            let pointer = flui_interaction::ids::PointerId::try_from(1_u64).expect("pointer");
            let _ = router.pointer_count();
            router.route(
                &flui_interaction::events::make_move_event_for_id(
                    pointer,
                    flui_foundation::geometry::Offset::ZERO,
                    flui_interaction::events::PointerKind::Touch,
                )
                .expect("motion"),
            );
        }
    }
}

fn router_mutation_diagnostics_observe_committed_unborrowed_state() {
    use flui_interaction::{
        ids::PointerId,
        pointer::{PointerRouteHandler, PointerRouter},
    };
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };
    for global in [false, true] {
        let router = Rc::new(PointerRouter::new());
        let pointer = PointerId::try_from(1_u64).expect("pointer");
        let handler: PointerRouteHandler = Rc::new(|_| {});
        ROUTER_DIAGNOSTIC.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&router)));
        let result = tracing::subscriber::with_default(RouterDiagnosticRead, || {
            catch_unwind(AssertUnwindSafe(|| {
                if global {
                    router.add_global_handler(Rc::clone(&handler));
                    assert!(router.remove_global_handler(&handler));
                } else {
                    router.add_route(pointer, Rc::clone(&handler));
                    assert!(router.remove_route(pointer, &handler));
                }
            }))
        });
        ROUTER_DIAGNOSTIC.with(|slot| *slot.borrow_mut() = None);
        assert!(
            result.is_ok(),
            "diagnostic reentry cannot meet a mutation borrow"
        );
        assert_eq!(router.route_count(pointer), 0);
        router.add_route(pointer, handler);
        assert_eq!(
            router.route_count(pointer),
            1,
            "later admission recovers normally"
        );
    }
}

/// A target that contends for a press in the left half of its own space.
struct ClaimsLeftHalf;

impl flui_interaction::pointer::PointerTargetHandler for ClaimsLeftHalf {
    fn deliver(&self, _: flui_interaction::pointer::PointerDispatch<'_>) {}

    fn claims_press(&self, down: flui_interaction::pointer::PointerDispatch<'_>) -> bool {
        use flui_interaction::events::PointerEventExt;
        down.local
            .position()
            .is_some_and(|position| position.dx < 50.0)
    }
}

/// A press probe asks each target's own handler about a Down, in the
/// target's own space, outside the UI runtime's scope (a platform asks
/// between owner turns): a closure registered as a handler only observes and
/// claims nothing, an unregistered target claims nothing, and once the lane
/// is gone the probe refuses instead of answering.
///
/// Fails with the Down left in the root's space for a transformed entry, with
/// the probe requiring the runtime's scope, and with a question after the
/// lane is dropped answered as "nothing claims it".
#[test]
fn a_press_probe_asks_each_targets_own_handler() {
    use flui_foundation::geometry::{Matrix4, Offset};
    use flui_interaction::events::PointerKind;

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let (observing, left_half, gone) = lane.enter(|| {
        let observing = handle.register_pointer(|_| {}).expect("target");
        let left_half = handle
            .register_pointer_handler(ClaimsLeftHalf)
            .expect("target");
        let gone = handle
            .register_pointer_handler(ClaimsLeftHalf)
            .expect("target");
        handle
            .unregister_pointer(gone.clone())
            .expect("unregistered");
        (observing, left_half, gone)
    });
    let probe = handle.press_probe();
    let at = |x: f64| Offset::new(x, 10.0);
    let touch = PointerKind::Touch;
    let claims = |entry: &HitTestEntry, x: f64| {
        probe
            .claims_press_on(entry, at(x), touch)
            .expect("the owner thread is answered")
    };
    assert!(
        claims(&hit_entry(left_half.clone()), 10.0),
        "inside what it claims"
    );
    assert!(!claims(&hit_entry(left_half.clone()), 60.0), "outside it");
    let mut shifted = hit_entry(left_half.clone());
    shifted.transform = Some(Matrix4::translation(-50.0, 0.0, 0.0));
    assert!(claims(&shifted, 60.0), "asked in the target's own space");
    assert!(
        !claims(&hit_entry(observing), 10.0),
        "a closure only observes"
    );
    assert!(!claims(&hit_entry(gone), 10.0), "an unregistered target");

    drop(lane);
    assert_eq!(
        probe.claims_press_on(&hit_entry(left_half), Offset::new(10.0, 10.0), touch),
        Err(InteractionDispatchError::OwnerGone),
        "once its lane is gone the probe refuses"
    );
}

/// A probe answers only for targets its own lane minted: target ids are
/// minted per lane, so lane B holds a target with lane A's first target id,
/// and B's probe asked about A's target refuses instead of consulting it.
///
/// Fails when the probe compares ids without the lane's identity, which makes
/// it answer with lane B's own claiming handler.
#[test]
fn a_press_probe_refuses_a_target_of_another_lane() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::PointerKind;

    let lane_a = InteractionLane::try_new().expect("lane a");
    let lane_b = InteractionLane::try_new().expect("lane b");
    let handle_a = lane_a.dispatch_handle();
    let handle_b = lane_b.dispatch_handle();
    let target_a = lane_a.enter(|| {
        handle_a
            .register_pointer_handler(ClaimsLeftHalf)
            .expect("a")
    });
    let target_b = lane_b.enter(|| {
        handle_b
            .register_pointer_handler(ClaimsLeftHalf)
            .expect("b")
    });
    let (probe_a, probe_b) = (handle_a.press_probe(), handle_b.press_probe());
    let at = Offset::new(10.0, 10.0);
    let touch = PointerKind::Touch;

    assert_eq!(
        probe_a.claims_press_on(&hit_entry(target_a.clone()), at, touch),
        Ok(true),
        "the owning lane's own handler claims the press"
    );
    assert_eq!(
        probe_b.claims_press_on(&hit_entry(target_b.clone()), at, touch),
        Ok(true),
        "so does the other lane's"
    );
    assert_eq!(
        probe_b.claims_press_on(&hit_entry(target_a), at, touch),
        Ok(false),
        "a target another lane registered is not consulted"
    );
    assert_eq!(
        probe_a.claims_press_on(&hit_entry(target_b), at, touch),
        Ok(false),
        "in either direction"
    );
}

/// Counts its own drops.
struct DropFlag(std::rc::Rc<std::cell::Cell<bool>>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

/// Withdrawing a presentation's dispatch owner through the physical lane
/// hands back its custody, which holds the owner's captured handlers until it
/// retires; closing through the lane retires them at once.
///
/// Fails when the withdrawal hands back nothing: the handlers then stay on
/// the lane, undropped, after the owner closed.
#[test]
fn withdrawing_a_dispatch_owner_in_its_lane_hands_back_its_captures() {
    use flui_interaction::__runtime::{
        CloseMode, close_dispatch_in, presentation_dispatch, retire_dispatch, withdraw_dispatch_in,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    let register = |flag: &Rc<Cell<bool>>| {
        let capture = DropFlag(Rc::clone(flag));
        lane.enter(|| {
            owner
                .register_pointer(move |_| {
                    let _ = &capture;
                })
                .expect("target")
        });
    };

    let withdrawn = Rc::new(Cell::new(false));
    register(&withdrawn);
    let custody = withdraw_dispatch_in(&lane, &owner, CloseMode::Ordinary)
        .expect("a presentation's owner hands back its custody");
    assert!(!withdrawn.get(), "the custody holds the capture");
    retire_dispatch(custody, CloseMode::Ordinary);
    assert!(withdrawn.get(), "retiring the custody drops the capture");

    let closed = Rc::new(Cell::new(false));
    let second = presentation_dispatch(&lane.dispatch_handle());
    let capture = DropFlag(Rc::clone(&closed));
    lane.enter(|| {
        second
            .register_pointer(move |_| {
                let _ = &capture;
            })
            .expect("target")
    });
    close_dispatch_in(&lane, &second, CloseMode::Ordinary);
    assert!(closed.get(), "closing through the lane drops the capture");
}

/// Registers one target of every kind, and the axis of the scroll target, each
/// with a clone of `captured` in what it holds. Answers how many hold one.
fn register_every_kind(
    owner: &InteractionDispatchHandle,
    captured: &std::rc::Rc<()>,
) -> Result<usize, InteractionDispatchError> {
    let before = std::rc::Rc::strong_count(captured);
    register_each_kind(owner, || std::rc::Rc::<()>::clone(captured))?;
    Ok(std::rc::Rc::strong_count(captured) - before)
}

/// Registers one target of every kind, and the axis of the scroll target, each
/// with an answer of `capture` in what it holds. An owner that closes destroys
/// them in this order.
fn register_each_kind(
    owner: &InteractionDispatchHandle,
    mut capture: impl FnMut() -> std::rc::Rc<dyn std::any::Any>,
) -> Result<(), InteractionDispatchError> {
    use flui_foundation::geometry::Axis;
    use flui_interaction::pointer::{EventPropagation, MouseRegionCallbacks};
    use std::rc::Rc;

    let held = capture();
    owner.register_pointer(move |_| {
        let _ = &held;
    })?;
    let held = capture();
    let callbacks = MouseRegionCallbacks {
        on_enter: Some(Rc::new(move |_, _| {
            let _ = &held;
        })),
        ..MouseRegionCallbacks::default()
    };
    owner.register_mouse_region(callbacks)?;
    let held = capture();
    let scroll = owner.register_scroll(move |_| {
        let _ = &held;
        EventPropagation::Continue
    })?;
    let held = capture();
    owner.declare_scroll_target_axis(scroll, Axis::Vertical, move || {
        let _ = &held;
        true
    })?;
    let held = capture();
    owner.register_pan_zoom(move |_| {
        let _ = &held;
        EventPropagation::Continue
    })?;
    let held = capture();
    owner.register_smart_zoom(move |_| {
        let _ = &held;
        EventPropagation::Continue
    })?;
    let held = capture();
    owner.register_path_clipper(move |_| {
        let _ = &held;
        flui_painting::paint::Path::new()
    })?;
    let held = capture();
    owner.register_shader_mask(move |_| {
        let _ = &held;
        unreachable!("no mask is resolved")
    })?;
    owner.register_local_payload(capture())?;
    Ok(())
}

/// Tells which capture was destroyed, and then panics if it is told to.
struct TellsOnDrop {
    name: usize,
    panics: bool,
    destroyed: std::rc::Rc<std::cell::RefCell<Vec<usize>>>,
}

impl Drop for TellsOnDrop {
    fn drop(&mut self) {
        self.destroyed.borrow_mut().push(self.name);
        assert!(!self.panics, "capture {} cannot be dropped", self.name);
    }
}

/// Whichever captures panic when they are dropped, each of what an owner
/// registered is destroyed, once and in order, and the first panic goes on.
#[test]
fn captures_are_destroyed_in_order_whichever_of_them_panics() {
    use flui_interaction::__runtime::presentation_dispatch;
    use std::rc::Rc;

    const KINDS: usize = 9;
    // The last round has them all panic.
    for round in 0..=KINDS {
        let lane = InteractionLane::try_new().expect("lane");
        let owner = presentation_dispatch(&lane.dispatch_handle());
        let destroyed = Rc::default();
        lane.enter(|| {
            let mark = owner.target_mark().expect("the lane lives");
            let mut names = 0..;
            register_each_kind(&owner, || {
                let name = names.next().expect("there are more names");
                Rc::new(TellsOnDrop {
                    name,
                    panics: round == KINDS || round == name,
                    destroyed: Rc::clone(&destroyed),
                })
            })
            .expect("the lane is entered");
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                owner.withdraw_targets_since(mark);
            }))
            .expect_err("the panic goes on");
            assert_eq!(
                flui_foundation::panic::payload_text(payload.as_ref()),
                Some(format!("capture {} cannot be dropped", round % KINDS).as_str())
            );
            assert_eq!(*destroyed.borrow(), Vec::from_iter(0..KINDS), "{round}");
        });
    }
}

/// An owner that closes destroys what its handlers captured in the order they
/// were registered in, however many there are.
#[test]
fn a_closing_owner_destroys_its_captures_in_registration_order() {
    use flui_interaction::__runtime::{CloseMode, close_dispatch_in, presentation_dispatch};
    use std::rc::Rc;

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    let destroyed = Rc::default();
    lane.enter(|| {
        for name in 0..64 {
            let captured = TellsOnDrop {
                name,
                panics: false,
                destroyed: Rc::clone(&destroyed),
            };
            owner
                .register_pointer(move |_| {
                    let _ = &captured;
                })
                .expect("target");
        }
    });
    close_dispatch_in(&lane, &owner, CloseMode::Ordinary);
    assert_eq!(*destroyed.borrow(), Vec::from_iter(0..64));
}

/// The close of an owner whose lane is gone lasts until its custody retires, as any close does: a
/// handler offered meanwhile is destroyed behind the failure the close preserves.
#[test]
fn a_close_without_a_lane_lasts_until_its_custody_retires() {
    use flui_interaction::__runtime::{
        CloseMode, presentation_dispatch, retire_dispatch, withdraw_dispatch,
    };
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    drop(lane);
    let offer = || {
        let captured = TellsOnDrop {
            name: 0,
            panics: true,
            destroyed: std::rc::Rc::default(),
        };
        catch_unwind(AssertUnwindSafe(|| {
            owner
                .register_pointer(move |_| {
                    let _ = &captured;
                })
                .map(|_| ())
        }))
    };
    let custody = withdraw_dispatch(&owner, CloseMode::PreservingFailure)
        .expect("a close without a lane has a custody");
    assert_eq!(
        offer().expect("the failure of the close stands before that of the handler"),
        Err(InteractionDispatchError::OwnerGone)
    );
    retire_dispatch(custody, CloseMode::PreservingFailure);
    offer().expect_err("after the close, the panic of a refused handler goes on");
}

/// What tells the axis of a scroll target goes when the target takes it back,
/// and nothing is declared for a target that was withdrawn.
#[test]
fn a_withdrawn_declaration_is_destroyed_and_a_withdrawn_target_takes_none() {
    use flui_foundation::geometry::Axis;
    use flui_interaction::__runtime::presentation_dispatch;
    use flui_interaction::pointer::EventPropagation;
    use std::rc::Rc;

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    let captured = Rc::new(());
    lane.enter(|| {
        let mark = owner.target_mark().expect("the lane lives");
        let pointer = owner.register_pointer(|_| {}).expect("target");
        let scroll = owner
            .register_scroll(|_| EventPropagation::Continue)
            .expect("target");
        let declare = || {
            let held = Rc::clone(&captured);
            let told = move || Rc::strong_count(&held) > 0;
            owner.declare_scroll_target_axis(scroll.clone(), Axis::Vertical, told)
        };
        assert_eq!(declare(), Ok(()));
        assert_eq!(Rc::strong_count(&captured), 2);
        assert_eq!(owner.withdraw_scroll_target_axis(scroll.clone()), Ok(()));
        assert_eq!(Rc::strong_count(&captured), 1);

        owner.withdraw_targets_since(mark);
        assert_eq!(declare(), Err(InteractionDispatchError::TargetGone));
        assert_eq!(
            owner.declare_scroll_contact_feed(pointer),
            Err(InteractionDispatchError::TargetGone)
        );
    });
}

/// What an owner registered since a mark leaves the lane, whatever a destructor
/// among it does: every kind of target, and what tells a scroll target's axis.
/// What it registered before, and what another presentation's owner registered
/// meanwhile, stays.
#[test]
fn a_mark_withdraws_what_its_owner_registered_since() {
    use flui_interaction::__runtime::presentation_dispatch;
    use std::rc::Rc;

    struct PanicsWhenDropped;
    impl Drop for PanicsWhenDropped {
        fn drop(&mut self) {
            panic!("the capture cannot be dropped");
        }
    }

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    let other = presentation_dispatch(&lane.dispatch_handle());
    let [before, since, beside]: [Rc<()>; 3] = std::array::from_fn(|_| Rc::default());
    lane.enter(|| {
        let kinds = register_every_kind(&owner, &before).expect("the lane is entered");
        assert_eq!(kinds, 9);
        let mark = owner.target_mark().expect("the lane lives");
        let capture = PanicsWhenDropped;
        owner
            .register_pointer(move |_| {
                let _ = &capture;
            })
            .expect("target");
        for (owner, captured) in [(&other, &beside), (&owner, &since)] {
            let registered = register_every_kind(owner, captured);
            assert_eq!(registered, Ok(kinds));
        }

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.withdraw_targets_since(mark);
        }))
        .expect_err("the panic goes on");
        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some("the capture cannot be dropped")
        );

        assert_eq!(Rc::strong_count(&since) - 1, 0);
        assert_eq!(Rc::strong_count(&before) - 1, kinds);
        assert_eq!(Rc::strong_count(&beside) - 1, kinds);
        owner.withdraw_targets_since(mark);
        assert_eq!(Rc::strong_count(&beside) - 1, kinds);
    });
    drop(lane);
    assert!(owner.target_mark().is_none(), "nothing registers there");
}

/// Asks its probe about its target from its `Drop`, which runs while the
/// lane that holds it is being dropped, and records the answer.
struct AsksOnDrop {
    probe: flui_interaction::pointer::PressProbe,
    target: std::rc::Rc<std::cell::RefCell<Option<PointerTarget>>>,
    answer: std::rc::Rc<std::cell::RefCell<Option<Result<bool, InteractionDispatchError>>>>,
}

impl Drop for AsksOnDrop {
    fn drop(&mut self) {
        let target = self
            .target
            .borrow_mut()
            .take()
            .expect("the target was registered");
        let answer = self.probe.claims_press_on(
            &hit_entry(target),
            flui_foundation::geometry::Offset::new(10.0, 10.0),
            flui_interaction::events::PointerKind::Touch,
        );
        *self.answer.borrow_mut() = Some(answer);
    }
}

/// A probe asked while its lane is being dropped, from the `Drop` of a value
/// a handler on that lane captured, refuses: the lane's storage is still
/// allocated, but its drop has begun and no target can answer any more.
///
/// Fails with the probe resolving the lane while its storage is alive and
/// answering from the emptied target table that nothing claims the press.
#[test]
fn a_press_probe_asked_during_its_lanes_drop_refuses() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let target = Rc::new(RefCell::new(None));
    let answer = Rc::new(RefCell::new(None));
    let asks = AsksOnDrop {
        probe: handle.press_probe(),
        target: Rc::clone(&target),
        answer: Rc::clone(&answer),
    };
    let registered = lane.enter(|| {
        handle
            .register_pointer(move |_| {
                let _ = &asks;
            })
            .expect("target")
    });
    *target.borrow_mut() = Some(registered);

    drop(lane);
    assert_eq!(
        answer.borrow_mut().take(),
        Some(Err(InteractionDispatchError::OwnerGone)),
        "a probe asked during its lane's drop refuses"
    );
}

#[test]
fn explicit_pointer_capture_contract() {
    let rows: &[(&str, fn())] = &[
        ("implicit_route", capture_keeps_the_full_implicit_down_route),
        (
            "exclusive_route",
            capture_selects_one_target_after_the_down_round,
        ),
        (
            "first_claim",
            capture_cannot_be_stolen_by_a_later_down_target,
        ),
        (
            "drop_loss",
            capture_drop_defers_exactly_one_loss_to_owner_entry,
        ),
        (
            "release_loss",
            capture_release_defers_exactly_one_loss_to_owner_entry,
        ),
        (
            "native_terminal",
            capture_native_terminal_invalidates_the_token,
        ),
        (
            "reused_identity",
            capture_old_token_cannot_cancel_a_replacement_down,
        ),
        (
            "callback_release",
            capture_release_inside_motion_defers_loss_until_next_entry,
        ),
        (
            "loss_failure",
            capture_loss_callback_failure_still_retires_contact,
        ),
        (
            "competing_loss_failure",
            capture_loss_preserves_first_failure_and_next_contact,
        ),
        (
            "owner_close",
            capture_owner_close_invalidates_retained_token,
        ),
        (
            "device_removal",
            capture_device_removal_invalidates_retained_token,
        ),
        (
            "accepted_motion",
            capture_release_delivers_accepted_motion_before_loss,
        ),
        (
            "released_tail",
            capture_released_tail_waits_for_a_fresh_down,
        ),
        ("wake_failure", capture_wake_failure_preserves_release_debt),
        (
            "wake_during_unwind",
            capture_wake_during_unwind_preserves_the_earlier_failure,
        ),
        (
            "committed_frame_release",
            capture_release_keeps_another_pointers_committed_frame_motion,
        ),
        (
            "released_device_identity",
            capture_release_refuses_only_its_own_device_tail,
        ),
    ];
    for &(name, row) in rows {
        if let Err(payload) = std::panic::catch_unwind(row) {
            eprintln!("capture contract row `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureCase {
    Implicit,
    Exclusive,
    FirstClaim,
    Drop,
    Release,
    NativeLoss,
    ReusedId,
    CallbackRelease,
    LossFailure,
    CompetingLossFailure,
    OwnerClose,
    DeviceRemoval,
    QueuedRelease,
    ReleasedTail,
}

fn capture_keeps_the_full_implicit_down_route() {
    assert_capture_route(CaptureCase::Implicit);
}
fn capture_selects_one_target_after_the_down_round() {
    assert_capture_route(CaptureCase::Exclusive);
}
fn capture_cannot_be_stolen_by_a_later_down_target() {
    assert_capture_route(CaptureCase::FirstClaim);
}
fn capture_drop_defers_exactly_one_loss_to_owner_entry() {
    assert_capture_route(CaptureCase::Drop);
}
fn capture_release_defers_exactly_one_loss_to_owner_entry() {
    assert_capture_route(CaptureCase::Release);
}
fn capture_native_terminal_invalidates_the_token() {
    assert_capture_route(CaptureCase::NativeLoss);
}
fn capture_old_token_cannot_cancel_a_replacement_down() {
    assert_capture_route(CaptureCase::ReusedId);
}
fn capture_release_inside_motion_defers_loss_until_next_entry() {
    assert_capture_route(CaptureCase::CallbackRelease);
}
fn capture_loss_callback_failure_still_retires_contact() {
    assert_capture_route(CaptureCase::LossFailure);
}
fn capture_loss_preserves_first_failure_and_next_contact() {
    assert_capture_route(CaptureCase::CompetingLossFailure);
}
fn capture_owner_close_invalidates_retained_token() {
    assert_capture_route(CaptureCase::OwnerClose);
}
fn capture_device_removal_invalidates_retained_token() {
    assert_capture_route(CaptureCase::DeviceRemoval);
}
fn capture_release_delivers_accepted_motion_before_loss() {
    assert_capture_route(CaptureCase::QueuedRelease);
}
fn capture_released_tail_waits_for_a_fresh_down() {
    assert_capture_route(CaptureCase::ReleasedTail);
}

fn capture_release_keeps_another_pointers_committed_frame_motion() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
        make_up_event_for_id,
    };
    use flui_interaction::{
        binding::GestureBinding,
        ids::PointerId,
        pointer::{HitTestResult, PointerCapture},
    };
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("lane");
    let binding = Rc::new(GestureBinding::new());
    let first = PointerId::try_from(11_u64).expect("first");
    let second = PointerId::try_from(12_u64).expect("second");
    let held = Rc::new(RefCell::new(rustc_hash::FxHashMap::<
        PointerId,
        PointerCapture,
    >::default()));
    let tokens = held.clone();
    let owner = Rc::downgrade(&binding);
    let log = Rc::new(RefCell::new(Vec::new()));
    let observed = log.clone();
    lane.enter(|| {
        let target = lane.dispatch_handle().register_pointer(move |dispatch| match dispatch.global {
            PointerEvent::Down(press) => {
                let capture = dispatch.capture().expect("real Down");
                tokens.borrow_mut().insert(press.pointer.id, capture);
            }
            PointerEvent::Move(motion) => {
                observed.borrow_mut().push((motion.pointer.id, "move", motion.current().position.get().x));
                if motion.pointer.id == first {
                    let token = tokens.borrow_mut().remove(&second).expect("other pointer capture");
                    drop(token);
                    let newer = make_move_event_for_id(second, Offset::new(300.0, 0.0), PointerKind::Touch).expect("post-release motion");
                    owner.upgrade().expect("live owner").handle_pointer_event(&newer, |_| panic!("released contact cannot become hover"));
                }
            }
            PointerEvent::Cancel(cancel) => {
                assert_eq!(cancel.reason, flui_platform::input::pointer::CancelReason::CaptureLost);
                observed.borrow_mut().push((cancel.pointer.id, "lost", 0.0));
            }
            _ => {}
        }).expect("target");
        for pointer in [first, second] {
            let down = make_down_event_for_id(pointer, Offset::ZERO, PointerKind::Touch).expect("down");
            let down_target = target.clone();
            binding.handle_pointer_event(&down, move |_| {
                let mut path = HitTestResult::new();
                path.add(hit_entry(down_target));
                path
            });
        }
        for (pointer, x) in [(first, 10.0), (second, 20.0)] {
            let movement = make_move_event_for_id(pointer, Offset::new(x, 0.0), PointerKind::Touch).expect("accepted motion");
            binding.handle_pointer_event(&movement, |_| panic!("contact retains route"));
        }
        binding.flush_pending_moves();
        assert_eq!(&*log.borrow(), &[(first, "move", 10.0), (second, "move", 20.0), (second, "lost", 0.0)], "committed frame motion survives release from an earlier callback; new motion is refused");
        binding.flush_pending_moves();
        assert_eq!(log.borrow().len(), 3, "no duplicate loss or post-release frame tail");
        let up = make_up_event_for_id(first, Offset::ZERO, PointerKind::Touch).expect("up");
        binding.handle_pointer_event(&up, |_| panic!("captured terminal"));
        let token = held.borrow_mut().remove(&first).expect("remaining token");
        drop(token);
        assert_eq!(binding.active_pointer_count(), 0);
    });
}

fn capture_release_refuses_only_its_own_device_tail() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        DeviceId, PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
    };
    use flui_interaction::{
        binding::GestureBinding,
        ids::PointerId,
        pointer::{HitTestResult, PointerCapture},
    };
    use std::{cell::RefCell, rc::Rc};
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let id = PointerId::try_from(1_u64).expect("primary contact");
    let first = DeviceId::try_from(17_u64).expect("first device");
    let other = DeviceId::try_from(18_u64).expect("other device");
    let held = Rc::new(RefCell::new(None::<PointerCapture>));
    let store = held.clone();
    let devices = Rc::new(RefCell::new(Vec::new()));
    let observed = devices.clone();
    lane.enter(|| {
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| match dispatch.global {
                PointerEvent::Down(_) => {
                    *store.borrow_mut() = Some(dispatch.capture().expect("real Down"));
                }
                PointerEvent::Move(motion) => observed.borrow_mut().push(motion.pointer.device),
                _ => {}
            })
            .expect("target");
        let path = || {
            let mut result = HitTestResult::new();
            result.add(hit_entry(target.clone()));
            result
        };
        let mut down = make_down_event_for_id(id, Offset::ZERO, PointerKind::Mouse).expect("down");
        let PointerEvent::Down(press) = &mut down else {
            unreachable!()
        };
        press.pointer = press.pointer.with_device(first);
        binding.handle_pointer_event(&down, |_| path());
        let token = held.borrow_mut().take().expect("capture");
        drop(token);
        binding.flush_pending_moves();
        for device in [first, other] {
            let mut movement =
                make_move_event_for_id(id, Offset::new(20.0, 20.0), PointerKind::Mouse)
                    .expect("motion");
            let PointerEvent::Move(motion) = &mut movement else {
                unreachable!()
            };
            motion.pointer = motion.pointer.with_device(device);
            if device == other {
                *motion = flui_platform::input::pointer::PointerMove::new(
                    motion.pointer,
                    flui_platform::input::pointer::PointerButtons::NONE,
                    *motion.current(),
                );
            }
            binding.handle_pointer_event(&movement, |_| {
                assert_eq!(device, other, "released device tail cannot hit-test");
                path()
            });
            binding.flush_pending_moves();
        }
        assert_eq!(
            &*devices.borrow(),
            &[Some(other)],
            "released contact identity cannot suppress another device's hover"
        );
    });
}

fn capture_wake_failure_preserves_release_debt() {
    assert_capture_wake_failure(false);
}
fn capture_wake_during_unwind_preserves_the_earlier_failure() {
    assert_capture_wake_failure(true);
}

fn assert_capture_wake_failure(active_unwind: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, PointerKind, make_down_event};
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{HitTestResult, PointerCapture},
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    // A wake that fails: the window counts the request, then panics.
    let window = Rc::new(
        flui_platform::testing::MockWindow::new()
            .with_size(80.0, 80.0)
            .focused(true)
            .with_redraw_hook(|| panic!("capture wake failure")),
    );
    let wake_window = Rc::clone(&window);
    let capability: Rc<dyn Fn()> =
        Rc::new(move || flui_platform::PlatformWindow::request_redraw(&*wake_window));
    flui_interaction::__runtime::set_pointer_capture_wake(&binding, Rc::downgrade(&capability));
    let held = Rc::new(RefCell::new(None::<PointerCapture>));
    let store = held.clone();
    let lost = Rc::new(Cell::new(0));
    let callbacks = lost.clone();
    lane.enter(|| {
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| match dispatch.global {
                PointerEvent::Down(_) => {
                    *store.borrow_mut() = Some(dispatch.capture().expect("real Down"));
                }
                PointerEvent::Cancel(cancel) => {
                    assert_eq!(
                        cancel.reason,
                        flui_platform::input::pointer::CancelReason::CaptureLost
                    );
                    callbacks.set(callbacks.get() + 1);
                }
                _ => {}
            })
            .expect("target");
        let down = make_down_event(Offset::new(5.0, 5.0), PointerKind::Touch).expect("down");
        binding.handle_pointer_event(&down, |_| {
            let mut path = HitTestResult::new();
            path.add(hit_entry(target));
            path
        });
        let token = held.borrow_mut().take().expect("retained token");
        let failed = catch_unwind(AssertUnwindSafe(|| {
            if active_unwind {
                let _capture = token;
                panic!("earlier capture failure");
            }
            drop(token);
        }))
        .expect_err("wake failure or earlier unwind propagates");
        assert_eq!(
            flui_foundation::panic::payload_text(&*failed),
            Some(if active_unwind {
                "earlier capture failure"
            } else {
                "capture wake failure"
            })
        );
        assert_eq!(
            window.redraw_requests(),
            1,
            "release attempts the owning presentation wake once"
        );
        assert_eq!(
            lost.get(),
            0,
            "wake failure does not invoke event callbacks from token Drop"
        );
        binding.flush_pending_moves();
        binding.flush_pending_moves();
        assert_eq!(
            lost.get(),
            1,
            "committed loss remains deliverable after failed wake"
        );
        assert_eq!(binding.active_pointer_count(), 0);
        assert!(binding.arena().is_empty());
    });
}

fn assert_capture_route(case: CaptureCase) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_down_event, make_move_event, make_up_event,
    };
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{HitTestResult, PointerCapture, PointerCaptureError, PointerDispatch},
    };
    use flui_platform::input::pointer::CancelReason;
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let tokens = Rc::new(RefCell::new(Vec::<PointerCapture>::new()));
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut down = make_down_event(Offset::new(5.0, 5.0), PointerKind::Touch).expect("down");
    let device = flui_platform::input::pointer::DeviceId::try_from(17_u64).expect("nonzero device");
    if case == CaptureCase::DeviceRemoval {
        let PointerEvent::Down(press) = &mut down else {
            unreachable!()
        };
        press.pointer = press.pointer.with_device(device);
    }
    assert!(
        matches!(
            PointerDispatch::at_root(&down).capture(),
            Err(PointerCaptureError::Unavailable)
        ),
        "synthetic dispatch has no capture authority"
    );
    let fails = matches!(
        case,
        CaptureCase::LossFailure | CaptureCase::CompetingLossFailure
    );
    lane.enter(|| {
        if case == CaptureCase::CompetingLossFailure {
            binding
                .pointer_router()
                .add_global_handler(Rc::new(|event| {
                    assert!(
                        !matches!(event, PointerEvent::Cancel(_)),
                        "second capture loss failure"
                    );
                }));
        }
        let held = tokens.clone();
        let first_log = log.clone();
        let first = handle
            .register_pointer(move |dispatch| {
                first_log.borrow_mut().push((
                    1,
                    match dispatch.global {
                        PointerEvent::Down(_) => "down",
                        PointerEvent::Move(_) => "move",
                        PointerEvent::Up(_) => "up",
                        PointerEvent::Cancel(cancel) => {
                            if case == CaptureCase::DeviceRemoval {
                                assert_eq!(cancel.reason, CancelReason::DeviceRemoved);
                                "removed"
                            } else if cancel.reason == CancelReason::Superseded {
                                // The reused identity's Down ends the old contact.
                                assert!(case == CaptureCase::ReusedId);
                                "superseded"
                            } else {
                                assert_eq!(cancel.reason, CancelReason::CaptureLost);
                                "lost"
                            }
                        }
                        _ => "other",
                    },
                ));
                assert!(
                    !(fails && matches!(dispatch.global, PointerEvent::Cancel(_))),
                    "first capture loss failure"
                );
                if case != CaptureCase::Implicit && matches!(dispatch.global, PointerEvent::Down(_))
                {
                    let token = dispatch.capture().expect("real Down target can capture");
                    held.borrow_mut().push(token);
                } else if matches!(dispatch.global, PointerEvent::Move(_)) {
                    assert!(
                        matches!(dispatch.capture(), Err(PointerCaptureError::NotDown)),
                        "Move cannot mint capture authority"
                    );
                    if case == CaptureCase::CallbackRelease {
                        let token = held.borrow_mut().pop().expect("callback owns capture");
                        drop(token);
                        assert_eq!(
                            first_log.borrow().last(),
                            Some(&(1, "move")),
                            "release within delivery invokes no nested cancellation"
                        );
                    }
                }
            })
            .expect("first target");
        let later_log = log.clone();
        let second = handle
            .register_pointer(move |dispatch| {
                later_log.borrow_mut().push((
                    2,
                    match dispatch.global {
                        PointerEvent::Down(_) => "down",
                        PointerEvent::Move(_) => "move",
                        PointerEvent::Up(_) => "up",
                        PointerEvent::Cancel(cancel)
                            if cancel.reason == CancelReason::Superseded =>
                        {
                            "superseded"
                        }
                        PointerEvent::Cancel(_) => "lost",
                        _ => "other",
                    },
                ));
                if case == CaptureCase::FirstClaim
                    && matches!(dispatch.global, PointerEvent::Down(_))
                {
                    assert!(
                        matches!(dispatch.capture(), Err(PointerCaptureError::AlreadyClaimed)),
                        "first claimant keeps exclusive authority"
                    );
                }
            })
            .expect("second target");
        let path = || {
            let mut result = HitTestResult::new();
            result.add(hit_entry(first.clone()));
            result.add(hit_entry(second.clone()));
            result
        };
        binding.handle_pointer_event(&down, |_| path());
        assert_eq!(
            &*log.borrow(),
            &[(1, "down"), (2, "down")],
            "capture does not truncate the committed Down round"
        );
        if matches!(case, CaptureCase::OwnerClose | CaptureCase::DeviceRemoval) {
            if case == CaptureCase::OwnerClose {
                flui_interaction::__runtime::close_gestures(
                    &binding,
                    flui_interaction::__runtime::CloseMode::Ordinary,
                );
            } else {
                let removed = PointerEvent::DeviceRemoved(
                    flui_platform::input::pointer::PointerDeviceChange::new(
                        device,
                        PointerKind::Touch,
                        flui_platform::EventTime::from_nanos(1),
                    ),
                );
                binding
                    .handle_pointer_event(&removed, |_| panic!("device removal does not hit-test"));
            }
            let before_drop = log.borrow().clone();
            let token = tokens
                .borrow_mut()
                .pop()
                .expect("retained closed-owner token");
            drop(token);
            binding.flush_pending_moves();
            assert_eq!(
                &*log.borrow(),
                &before_drop,
                "closed owner/device invalidates token before callbacks"
            );
            assert_eq!(binding.active_pointer_count(), 0);
            assert!(binding.arena().is_empty());
            return;
        }
        if case == CaptureCase::ReusedId {
            binding.handle_pointer_event(&down, |_| path());
            let stale = tokens.borrow_mut().remove(0);
            drop(stale);
        }
        if matches!(
            case,
            CaptureCase::Drop
                | CaptureCase::Release
                | CaptureCase::QueuedRelease
                | CaptureCase::ReleasedTail
        ) || fails
        {
            if case == CaptureCase::QueuedRelease {
                let accepted = make_move_event(Offset::new(20.0, 20.0), PointerKind::Touch)
                    .expect("accepted move");
                binding
                    .handle_pointer_event(&accepted, |_| panic!("accepted contact retains route"));
            }
            let token = tokens.borrow_mut().pop().expect("retained token");
            if case == CaptureCase::Release {
                token.release();
            } else {
                drop(token);
            }
            assert_eq!(
                log.borrow().last(),
                Some(&(2, "down")),
                "release runs no event callback inline"
            );
            let drained = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                binding.flush_pending_moves()
            }));
            if fails {
                let payload = drained.expect_err("loss failure propagates after mandatory cleanup");
                assert_eq!(
                    flui_foundation::panic::payload_text(&*payload),
                    Some("first capture loss failure")
                );
            } else {
                drained.expect("healthy release");
            }
            assert_eq!(log.borrow().last(), Some(&(1, "lost")));
            if case == CaptureCase::QueuedRelease {
                assert!(
                    log.borrow().ends_with(&[(1, "move"), (1, "lost")]),
                    "accepted motion precedes loss on its frozen capture route"
                );
            }
            assert_eq!(binding.active_pointer_count(), 0);
            binding.flush_pending_moves();
            assert_eq!(
                log.borrow()
                    .iter()
                    .filter(|(_, event)| *event == "lost")
                    .count(),
                1
            );
            assert!(binding.arena().is_empty());
            if case == CaptureCase::ReleasedTail {
                let tail = make_move_event(Offset::new(30.0, 30.0), PointerKind::Touch)
                    .expect("released tail");
                binding.handle_pointer_event(&tail, |_| {
                    panic!("released contact tail cannot become hover")
                });
                binding.flush_pending_moves();
                assert_eq!(
                    log.borrow().last(),
                    Some(&(1, "lost")),
                    "unadmitted post-release motion is refused"
                );
            }
            if fails || case == CaptureCase::ReleasedTail {
                binding.handle_pointer_event(&down, |_| path());
                let up =
                    make_up_event(Offset::new(5.0, 5.0), PointerKind::Touch).expect("healthy up");
                binding.handle_pointer_event(&up, |_| panic!("healthy terminal retains route"));
                let token = tokens
                    .borrow_mut()
                    .pop()
                    .expect("replacement contact capture");
                drop(token);
                binding.flush_pending_moves();
                assert_eq!(
                    log.borrow().last(),
                    Some(&(1, "up")),
                    "next contact completes after containment"
                );
            }
            return;
        }
        let movement =
            make_move_event(Offset::new(200.0, 200.0), PointerKind::Touch).expect("outside move");
        binding.handle_pointer_event(&movement, |_| {
            panic!("touch contact retains its Down route")
        });
        binding.flush_pending_moves();
        let terminal = if case == CaptureCase::NativeLoss {
            let PointerEvent::Down(press) = &down else {
                unreachable!()
            };
            PointerEvent::Cancel(flui_platform::input::pointer::PointerCancel::new(
                press.pointer,
                flui_platform::EventTime::from_nanos(1),
                CancelReason::CaptureLost,
            ))
        } else {
            make_up_event(Offset::new(200.0, 200.0), PointerKind::Touch).expect("up")
        };
        binding.handle_pointer_event(&terminal, |_| panic!("terminal retains its Down route"));
        let loses = matches!(case, CaptureCase::NativeLoss | CaptureCase::CallbackRelease);
        let tail = if case == CaptureCase::Implicit {
            vec![(1, "move"), (2, "move"), (1, "up"), (2, "up")]
        } else if loses {
            vec![(1, "move"), (1, "lost")]
        } else {
            vec![(1, "move"), (1, "up")]
        };
        assert!(
            log.borrow().ends_with(&tail),
            "later delivery uses the claimed target, or the entire implicit route"
        );
        tokens.borrow_mut().clear();
        binding.flush_pending_moves();
        assert_eq!(
            log.borrow()
                .iter()
                .filter(|(_, event)| *event == "lost")
                .count(),
            usize::from(loses),
            "native terminal and stale tokens cannot add cancellation"
        );
        assert_eq!(binding.active_pointer_count(), 0);
    });
}

#[test]
fn binding_input_contract_matrix() {
    if let Ok(mode) = std::env::var("FLUI_HOVER_METADATA_WORKER") {
        match mode.as_str() {
            "replacement" => assert_queued_hover_retirement(false, 2),
            "mismatch" => assert_queued_hover_retirement(true, 2),
            _ => assert_hover_path_retirement(mode != "metadata-only", 2),
        }
        return;
    }
    let cases: &[(&str, fn())] = &[
        (
            "router_registration_reentry",
            router_registration_reentry_keeps_fresh_work_for_the_next_event,
        ),
        (
            "router_diagnostic_reentry",
            router_mutation_diagnostics_observe_committed_unborrowed_state,
        ),
        (
            "queued_hover_healthy_retirement",
            queued_hover_healthy_retirement,
        ),
        (
            "queued_hover_failed_retirement",
            queued_hover_failed_retirement,
        ),
        (
            "queued_hover_competing_retirement",
            queued_hover_competing_retirement,
        ),
        (
            "mismatched_hover_healthy_retirement_and_reentry",
            mismatched_hover_healthy_retirement_and_reentry,
        ),
        (
            "mismatched_hover_failed_retirement_and_reentry",
            mismatched_hover_failed_retirement_and_reentry,
        ),
        (
            "mismatched_hover_competing_retirement",
            mismatched_hover_competing_retirement,
        ),
        (
            "hover_healthy_metadata_retirement",
            hover_healthy_metadata_retirement,
        ),
        (
            "hover_callback_destroys_metadata",
            hover_callback_failure_destroys_metadata,
        ),
        (
            "hover_callback_first_before_metadata_drop",
            hover_callback_failure_stays_first_before_metadata_drop,
        ),
        (
            "hover_competing_metadata_drop",
            hover_competing_metadata_retirement_is_contained,
        ),
        (
            "hover_metadata_failure_alone",
            hover_metadata_retirement_failure_alone,
        ),
        (
            "hover_metadata_failures_compete_without_body_failure",
            hover_metadata_retirement_failures_compete_without_body_failure,
        ),
        (
            "non_finite_hover_move_is_refused",
            non_finite_hover_move_is_refused,
        ),
        (
            "non_finite_contact_move_is_refused",
            non_finite_contact_move_is_refused,
        ),
        (
            "non_finite_wheel_position_is_refused",
            non_finite_wheel_position_is_refused,
        ),
        (
            "non_finite_pinch_position_is_refused",
            non_finite_pinch_position_is_refused,
        ),
        (
            "non_finite_pinch_during_contact_is_refused",
            non_finite_pinch_during_contact_is_refused,
        ),
        (
            "frame_coalescing_preserves_hardware_history",
            frame_coalescing_preserves_hardware_history,
        ),
        (
            "frame_coalesced_history_reaches_drag_velocity",
            frame_coalesced_history_reaches_drag_velocity,
        ),
        (
            "frame_coalesced_history_reaches_multi_drag_velocity",
            frame_coalesced_history_reaches_multi_drag_velocity,
        ),
        (
            "frame_coalesced_history_reaches_scale_velocity",
            frame_coalesced_history_reaches_scale_velocity,
        ),
        (
            "frame_coalesced_history_reaches_tap_drag_velocity",
            frame_coalesced_history_reaches_tap_drag_velocity,
        ),
        (
            "focus_loss_cancellation_refuses_the_contact_tail",
            focus_loss_cancellation_refuses_the_contact_tail,
        ),
        (
            "window_leave_drops_queued_hover_moves",
            window_leave_drops_queued_hover_moves,
        ),
        (
            "device_removal_preserves_a_reentrant_replacement",
            device_removal_preserves_a_reentrant_replacement,
        ),
        (
            "device_removal_preserves_replacement_after_competing_failures",
            device_removal_preserves_replacement_after_competing_failures,
        ),
        (
            "focus_loss_preserves_a_reentrant_replacement",
            focus_loss_preserves_a_reentrant_replacement,
        ),
        (
            "focus_loss_preserves_replacement_after_competing_failures",
            focus_loss_preserves_replacement_after_competing_failures,
        ),
        (
            "checked_down_refuses_non_finite_position",
            checked_down_refuses_non_finite_position,
        ),
        (
            "contact_limit_supersedes_the_oldest_contact",
            contact_limit_supersedes_the_oldest_contact,
        ),
        (
            "superseding_down_cancels_the_old_contact_once",
            superseding_down_cancels_the_old_contact_once,
        ),
        (
            "pressed_move_without_contact_reaches_only_the_router",
            pressed_move_without_contact_reaches_only_the_router,
        ),
        (
            "unregistered_target_hears_only_its_contacts_end",
            unregistered_target_hears_only_its_contacts_end,
        ),
        (
            "refused_mouse_hovers_once_its_buttons_are_up",
            refused_mouse_hovers_once_its_buttons_are_up,
        ),
        (
            "refusal_saturation_preserves_admitted_contacts_and_resets_with_lifecycle",
            refusal_saturation_preserves_admitted_contacts_and_resets_with_lifecycle,
        ),
        (
            "wheel_listener_failure_keeps_claim_delivery",
            wheel_listener_failure_keeps_claim_delivery,
        ),
        (
            "scroll_selected_failure",
            scroll_selected_failure_keeps_lease,
        ),
        (
            "scroll_competing_failure",
            scroll_observer_failure_stays_first,
        ),
        (
            "scroll_retired_target",
            scroll_retired_target_does_not_chain,
        ),
        (
            "scroll_terminal_reentry",
            scroll_terminal_reentry_keeps_new_lease,
        ),
        ("scroll_claim_reentry", scroll_claim_reentry_keeps_new_lease),
        ("scroll_focus_loss", scroll_focus_loss_releases_lease),
        ("scroll_kind_metadata", scroll_kind_metadata_keeps_lease),
        ("scroll_role_metadata", scroll_role_metadata_keeps_lease),
        (
            "native_selected_failure",
            native_selected_failure_keeps_lease,
        ),
        (
            "native_competing_failure",
            native_observer_failure_stays_first,
        ),
        (
            "native_retired_target",
            native_retired_target_does_not_chain,
        ),
        (
            "native_terminal_reentry",
            native_terminal_reentry_keeps_new_lease,
        ),
        ("native_claim_reentry", native_claim_reentry_keeps_new_lease),
        (
            "native_staged_generation",
            native_staged_generation_survives_geometry_and_reentry,
        ),
        (
            "native_staged_retirement_failure",
            native_staged_retirement_preserves_delivery_and_failure,
        ),
        (
            "native_claim_prior_observation_failure",
            native_claim_prior_observation_failure_destroys_captures,
        ),
        (
            "native_staged_owner_cleanup",
            native_staged_owner_cleanup_is_exact,
        ),
        (
            "native_terminal_observation_failure",
            native_terminal_observation_failure_keeps_owned_delivery,
        ),
        (
            "native_close_retirement_failure",
            native_close_preserves_retirement_ownership,
        ),
        (
            "native_same_actor_terminal_reentry",
            native_same_actor_terminal_reentry_preserves_new_generation,
        ),
        (
            "native_cached_start_hit_test_reentry",
            native_cached_start_hit_test_reentry,
        ),
        (
            "native_cached_start_observer_reentry",
            native_cached_start_observer_reentry,
        ),
        (
            "native_cached_update_hit_test_reentry",
            native_cached_update_hit_test_reentry,
        ),
        (
            "native_cached_update_observer_reentry",
            native_cached_update_observer_reentry,
        ),
        (
            "native_cancellation_prior_capture_failure",
            native_cancellation_destroys_captures_after_prior_capture_failure,
        ),
        ("native_focus_loss", native_focus_loss_releases_lease),
        (
            "native_claim_retirement",
            native_claim_survives_capture_retirement,
        ),
        (
            "native_competing_retirement",
            native_first_failure_survives_capture_retirement,
        ),
        (
            "native_repeated_start_owner",
            native_repeated_start_keeps_selected_owner,
        ),
        (
            "scroll_batch_reentry",
            scroll_owner_batch_preserves_reentrant_admission,
        ),
        (
            "scroll_device_batch_reentry",
            scroll_device_batch_preserves_reentrant_admission,
        ),
        (
            "native_focus_batch_reentry",
            native_focus_batch_preserves_reentrant_admission,
        ),
        (
            "native_device_batch_reentry",
            native_device_batch_preserves_reentrant_admission,
        ),
        (
            "scroll_first_terminal_delta",
            scroll_first_terminal_delta_remains_deliverable,
        ),
        (
            "scroll_claim_retirement",
            scroll_claim_survives_capture_retirement,
        ),
        (
            "scroll_competing_retirement",
            scroll_first_failure_survives_capture_retirement,
        ),
        (
            "wheel_first_failure_survives_claim_failure",
            wheel_first_failure_survives_claim_failure,
        ),
        (
            "pinch_listener_failure_keeps_claim_delivery",
            pinch_listener_failure_keeps_claim_delivery,
        ),
        (
            "pinch_first_failure_survives_claim_failure",
            pinch_first_failure_survives_claim_failure,
        ),
        (
            "captured_pinch_listener_failure_keeps_claim_delivery",
            captured_pinch_listener_failure_keeps_claim_delivery,
        ),
        (
            "captured_pinch_first_failure_survives_claim_failure",
            captured_pinch_first_failure_survives_claim_failure,
        ),
    ];
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            failures.push(format!(
                "{name}: {}",
                flui_foundation::panic::payload_text(&*payload).unwrap_or("unknown failure")
            ));
        }
    }
    assert!(failures.is_empty(), "failed rows:\n{}", failures.join("\n"));
}

fn assert_hover_path_retirement(callback_fails: bool, failing_metadata: usize) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_move_event, make_move_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    struct MetadataCapture {
        drops: Arc<AtomicUsize>,
        panic_on_drop: bool,
    }
    impl Drop for MetadataCapture {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            assert!(
                !self.panic_on_drop,
                "later hover metadata retirement failure"
            );
        }
    }
    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let entries = failing_metadata.max(1);
    let external: Rc<RefCell<Vec<HitMetadata>>> = Rc::new(RefCell::new(
        (0..entries)
            .map(|index| {
                HitMetadata::new(MetadataCapture {
                    drops: Arc::clone(&drops),
                    panic_on_drop: index < failing_metadata,
                })
            })
            .collect(),
    ));
    let owner = Rc::clone(&external);
    let calls = Rc::new(Cell::new(0));
    let observed = Rc::clone(&calls);
    let peer_calls = Rc::new(Cell::new(0));
    let peer = Rc::clone(&peer_calls);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            if let PointerEvent::Move(motion) = event {
                if motion.pointer.id == PointerId::try_from(2_u64).expect("peer identity") {
                    peer.set(peer.get() + 1);
                    return;
                }
                observed.set(observed.get() + 1);
                // The accepted hover path is now each payload's last owner. This
                // retirement is safe before failure because that path still owns it.
                let released = owner.borrow_mut().drain(..).collect::<Vec<_>>();
                drop(released);
                assert!(!callback_fails, "first hover callback failure");
            }
        }));
    let movement =
        make_move_event(Offset::new(20.0, 20.0), PointerKind::Mouse).expect("finite hover");
    let PointerEvent::Move(motion) = movement else {
        unreachable!()
    };
    let movement = PointerEvent::Move(flui_platform::input::pointer::PointerMove::new(
        motion.pointer,
        flui_platform::input::pointer::PointerButtons::NONE,
        *motion.current(),
    ));
    lane.enter(|| {
        binding.handle_pointer_event(&movement, |_| {
            let mut path = HitTestResult::new();
            for (index, metadata) in external.borrow().iter().enumerate() {
                path.add(HitTestEntry::new(RenderId::new(index + 1)).metadata(metadata.clone()));
            }
            path
        });
        let peer_movement = make_move_event_for_id(
            PointerId::try_from(2_u64).expect("peer identity"),
            Offset::new(30.0, 30.0),
            PointerKind::Mouse,
        )
        .expect("finite peer hover");
        let PointerEvent::Move(peer_motion) = peer_movement else {
            unreachable!()
        };
        let peer_movement = PointerEvent::Move(flui_platform::input::pointer::PointerMove::new(
            peer_motion.pointer,
            flui_platform::input::pointer::PointerButtons::NONE,
            *peer_motion.current(),
        ));
        binding.handle_pointer_event(&peer_movement, |_| HitTestResult::new());
        assert_eq!(
            calls.get(),
            0,
            "hover delivery is queued until the owner frame"
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        let outcome = catch_unwind(AssertUnwindSafe(|| binding.flush_pending_moves()));
        if callback_fails {
            let first = outcome.expect_err("the public callback failed");
            assert_eq!(
                first.downcast_ref::<&str>().copied(),
                Some("first hover callback failure")
            );
            assert_eq!(
                drops.load(Ordering::SeqCst),
                entries,
                "failed delivery destroys last-owner opaque metadata after the callback failure"
            );
        } else if failing_metadata != 0 {
            let first = outcome.expect_err("metadata retirement failed after healthy delivery");
            assert_eq!(
                first.downcast_ref::<&str>().copied(),
                Some("later hover metadata retirement failure")
            );
            assert_eq!(
                drops.load(Ordering::SeqCst),
                entries,
                "the first failed metadata retirement still destroys later entries"
            );
        } else {
            assert_eq!(outcome.expect("healthy hover delivery"), 2);
            assert_eq!(
                drops.load(Ordering::SeqCst),
                1,
                "healthy last-owner metadata is destroyed"
            );
        }
        assert!(
            external.borrow().is_empty(),
            "callback released its independent metadata owners"
        );
        assert_eq!(calls.get(), 1);
        assert_eq!(
            peer_calls.get(),
            1,
            "metadata retirement cannot discard the remaining accepted frame peer"
        );
        binding.pointer_router().clear();
        let healthy_calls = Rc::new(Cell::new(0));
        let healthy = Rc::clone(&healthy_calls);
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |_| healthy.set(healthy.get() + 1)));
        binding.handle_pointer_event(&movement, |_| HitTestResult::new());
        assert_eq!(
            binding.flush_pending_moves(),
            1,
            "next accepted hover remains deliverable"
        );
        assert_eq!(healthy_calls.get(), 1);
        assert_eq!(binding.flush_pending_moves(), 0);
        binding.pointer_router().clear();
    });
}

fn hover_healthy_metadata_retirement() {
    assert_hover_path_retirement(false, 0);
}
fn hover_callback_failure_destroys_metadata() {
    assert_hover_path_retirement(true, 0);
}
fn hover_callback_failure_stays_first_before_metadata_drop() {
    assert_hover_path_retirement(true, 1);
}
fn hover_competing_metadata_retirement_is_contained() {
    assert_isolated_hover_metadata_retirement("competing");
}

fn hover_metadata_retirement_failure_alone() {
    assert_hover_path_retirement(false, 1);
}

fn hover_metadata_retirement_failures_compete_without_body_failure() {
    assert_isolated_hover_metadata_retirement("metadata-only");
}

fn assert_isolated_hover_metadata_retirement(mode: &str) {
    // Two ordinary metadata destructors can abort a default path Vec Drop.
    // Isolate that baseline failure; no panic payload has a hostile destructor.
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "interaction_lane::binding_input_contract_matrix",
            "--nocapture",
        ])
        .env("FLUI_HOVER_METADATA_WORKER", mode)
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("isolated hover metadata worker");
    assert!(
        output.status.success(),
        "competing hover metadata worker failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_queued_hover_retirement(mismatch: bool, failing_metadata: usize) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, PointerKind, make_move_event};
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::input::pointer::{PointerButtons, PointerMove, PointerRole};
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    struct Metadata {
        drops: Arc<AtomicUsize>,
        fails: bool,
    }
    impl Drop for Metadata {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            assert!(!self.fails, "queued hover metadata retirement failure");
        }
    }
    let packet = |x: f64, changed: bool| {
        let PointerEvent::Move(mut motion) =
            make_move_event(Offset::new(x, 20.0), PointerKind::Mouse).expect("finite hover")
        else {
            unreachable!()
        };
        if changed {
            // Synthetic motion is already Primary; Additional is a genuine
            // full-PointerSource boundary for try_coalesce_from.
            motion.pointer.role = PointerRole::Additional;
        }
        PointerEvent::Move(PointerMove::new(
            motion.pointer,
            PointerButtons::NONE,
            *motion.current(),
        ))
    };
    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = Rc::new(GestureBinding::new());
    let drops = Arc::new(AtomicUsize::new(0));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let reentered = Rc::new(Cell::new(false));
    let observed = Rc::clone(&calls);
    let entered = Rc::clone(&reentered);
    let owner = Rc::downgrade(&binding);
    let newest = packet(40.0, mismatch);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            if let PointerEvent::Move(motion) = event {
                observed
                    .borrow_mut()
                    .push(motion.current().position.get().x);
                if mismatch && !entered.replace(true) {
                    // The newer packet was admitted before this older source's callback.
                    // Reentrant replacement must stay pending after outgoing retirement.
                    owner
                        .upgrade()
                        .expect("live binding")
                        .handle_pointer_event(&newest, |_| HitTestResult::new());
                }
            }
        }));
    lane.enter(|| {
        binding.handle_pointer_event(&packet(20.0, false), |_| {
            let mut path = HitTestResult::new();
            for index in 0..2 {
                path.add(
                    HitTestEntry::new(RenderId::new(index + 1)).metadata(HitMetadata::new(
                        Metadata {
                            drops: Arc::clone(&drops),
                            fails: index < failing_metadata,
                        },
                    )),
                );
            }
            path
        });
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            binding.handle_pointer_event(&packet(30.0, mismatch), |_| HitTestResult::new());
        }));
        if failing_metadata == 0 {
            outcome.expect("healthy outgoing path retirement");
            assert_eq!(drops.load(Ordering::SeqCst), 2);
        } else {
            let first = outcome.expect_err("outgoing metadata retirement failed");
            assert_eq!(
                first.downcast_ref::<&str>().copied(),
                Some("queued hover metadata retirement failure")
            );
            assert_eq!(
                drops.load(Ordering::SeqCst),
                2,
                "later opaque metadata is destroyed after the first failure"
            );
        }
        assert_eq!(
            calls.borrow().as_slice(),
            if mismatch { &[20.0][..] } else { &[][..] }
        );
        assert_eq!(
            binding.flush_pending_moves(),
            1,
            "accepted replacement survives outgoing retirement"
        );
        assert_eq!(
            calls.borrow().as_slice(),
            if mismatch {
                &[20.0, 40.0][..]
            } else {
                &[30.0][..]
            }
        );
        binding.handle_pointer_event(&packet(50.0, mismatch), |_| HitTestResult::new());
        assert_eq!(
            binding.flush_pending_moves(),
            1,
            "fresh work recovers after retirement failure"
        );
        assert_eq!(calls.borrow().last().copied(), Some(50.0));
        assert_eq!(binding.flush_pending_moves(), 0);
        binding.pointer_router().clear();
    });
}

fn queued_hover_healthy_retirement() {
    assert_queued_hover_retirement(false, 0);
}
fn queued_hover_failed_retirement() {
    assert_queued_hover_retirement(false, 1);
}
fn queued_hover_competing_retirement() {
    assert_isolated_hover_metadata_retirement("replacement");
}
fn mismatched_hover_healthy_retirement_and_reentry() {
    assert_queued_hover_retirement(true, 0);
}
fn mismatched_hover_failed_retirement_and_reentry() {
    assert_queued_hover_retirement(true, 1);
}
fn mismatched_hover_competing_retirement() {
    assert_isolated_hover_metadata_retirement("mismatch");
}

/// A hover move queued for the frame, then the pointer leaves: the window,
/// through the pointer's own `Leave`, or with its device. The frame flush
/// delivers no hover move after the leave; with no leave it delivers one.
fn window_leave_drops_queued_hover_moves() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{DeviceId, PointerEvent, PointerKind, make_move_event};
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{PointerDeviceChange, PointerSignal},
    };
    use std::{cell::Cell, rc::Rc};

    #[derive(Clone, Copy, Debug)]
    enum Leaves {
        Not,
        Window,
        Pointer,
        Device,
    }
    let device = DeviceId::try_from(7_u64).expect("device");
    let delivered_after = |leaves: Leaves| {
        let lane = InteractionLane::try_new().expect("owner lane");
        let binding = GestureBinding::new();
        let moves = Rc::new(Cell::new(0));
        let seen = Rc::clone(&moves);
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |event| {
                if matches!(event, PointerEvent::Move(_)) {
                    seen.set(seen.get() + 1);
                }
            }));
        let PointerEvent::Move(mut hover) =
            make_move_event(Offset::new(20.0, 20.0), PointerKind::Mouse).expect("finite hover")
        else {
            unreachable!("a move fixture")
        };
        hover.pointer = hover.pointer.with_device(device);
        let pointer = hover.pointer;
        lane.enter(|| {
            binding.handle_pointer_event(&PointerEvent::Move(hover), |_| HitTestResult::new());
            match leaves {
                Leaves::Not => {}
                Leaves::Window => binding.handle_pointer_left_window(),
                Leaves::Pointer => binding.handle_pointer_event(
                    &PointerEvent::Leave(PointerSignal::new(pointer, EventTime::from_nanos(1))),
                    |_| HitTestResult::new(),
                ),
                Leaves::Device => binding.handle_pointer_event(
                    &PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                        device,
                        PointerKind::Mouse,
                        EventTime::from_nanos(1),
                    )),
                    |_| HitTestResult::new(),
                ),
            }
            binding.flush_pending_moves();
        });
        moves.get()
    };
    let delivered: Vec<_> = [Leaves::Not, Leaves::Window, Leaves::Pointer, Leaves::Device]
        .into_iter()
        .map(|leaves| (leaves, delivered_after(leaves)))
        .collect();
    assert_eq!(
        format!("{delivered:?}"),
        "[(Not, 1), (Window, 0), (Pointer, 0), (Device, 0)]",
        "only a pointer still in the window hovers at the flush"
    );
}

/// Focus loss cancels a contact whose pointer is still pressed: the moves and
/// release the platform still reports for it reach no listener, and the
/// pointer's next Down is admitted.
fn focus_loss_cancellation_refuses_the_contact_tail() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
        make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&seen);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            log.borrow_mut().push(match event {
                PointerEvent::Down(_) => "down",
                PointerEvent::Move(_) => "move",
                PointerEvent::Up(_) => "up",
                PointerEvent::Cancel(_) => "cancel",
                _ => "other",
            });
        }));
    let finger = PointerId::try_from(2_u64).expect("pointer");
    let touch = PointerKind::Touch;
    let send = |event: PointerEvent| {
        binding.handle_pointer_event(&event, |_| HitTestResult::new());
        binding.flush_pending_moves();
    };
    lane.enter(|| {
        send(make_down_event_for_id(finger, Offset::ZERO, touch).expect("down"));
        binding.cancel_active_pointers();
        for x in [10.0, 20.0] {
            send(make_move_event_for_id(finger, Offset::new(x, 0.0), touch).expect("move"));
        }
        send(make_up_event_for_id(finger, Offset::new(20.0, 0.0), touch).expect("up"));
        send(make_down_event_for_id(finger, Offset::ZERO, touch).expect("down"));
    });
    assert_eq!(
        *seen.borrow(),
        ["down", "cancel", "down"],
        "the cancelled contact's tail reaches nobody; the next contact is admitted"
    );
}

fn device_removal_preserves_a_reentrant_replacement() {
    assert_lifecycle_snapshot_preserves_replacement(true, false);
}

fn device_removal_preserves_replacement_after_competing_failures() {
    assert_lifecycle_snapshot_preserves_replacement(true, true);
}

fn focus_loss_preserves_a_reentrant_replacement() {
    assert_lifecycle_snapshot_preserves_replacement(false, false);
}

fn focus_loss_preserves_replacement_after_competing_failures() {
    assert_lifecycle_snapshot_preserves_replacement(false, true);
}

fn assert_lifecycle_snapshot_preserves_replacement(device_removed: bool, competing: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        DeviceId, PointerEvent, PointerKind, make_down_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use flui_platform::{EventTime, input::pointer::PointerDeviceChange};
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    fn contact_event(pointer: PointerId, device: DeviceId, up: bool, time: u64) -> PointerEvent {
        let mut event = if up {
            make_up_event_for_id(pointer, Offset::ZERO, PointerKind::Mouse)
        } else {
            make_down_event_for_id(pointer, Offset::ZERO, PointerKind::Mouse)
        }
        .expect("finite measured contact");
        match &mut event {
            PointerEvent::Down(data) => {
                data.pointer = data.pointer.with_device(device);
                data.sample.time = EventTime::from_nanos(time);
            }
            PointerEvent::Up(data) => {
                data.pointer = data.pointer.with_device(device);
                data.sample.time = EventTime::from_nanos(time);
            }
            _ => unreachable!(),
        }
        event
    }

    let binding = Rc::new(GestureBinding::new());
    let first = PointerId::try_from(1_u64).expect("contact");
    let second = PointerId::try_from(2_u64).expect("contact");
    let third = PointerId::try_from(3_u64).expect("contact");
    let old_device = DeviceId::try_from(1_u64).expect("device");
    let new_device = DeviceId::try_from(2_u64).expect("device");
    let replaced = Rc::new(Cell::new(false));
    let replacement_cancels = Rc::new(Cell::new(0));
    let replacement_ups = Rc::new(Cell::new(0));
    let later_cancels = Rc::new(Cell::new(0));
    let owner = Rc::downgrade(&binding);
    let did_replace = Rc::clone(&replaced);
    let cancels = Rc::clone(&replacement_cancels);
    let ups = Rc::clone(&replacement_ups);
    let later = Rc::clone(&later_cancels);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| match event {
            PointerEvent::Cancel(data)
                if data.pointer.id == first && !did_replace.replace(true) =>
            {
                let binding = owner.upgrade().expect("live binding");
                binding.handle_pointer_event(
                    &contact_event(second, new_device, false, 20_000_000),
                    |_| HitTestResult::new(),
                );
                assert!(!competing, "first lifecycle cancellation failure");
            }
            // The re-admitted Down supersedes the old contact of that id,
            // which hears its own end; only a lifecycle cancellation of the
            // replacement would be wrong.
            PointerEvent::Cancel(data)
                if data.pointer.id == second
                    && did_replace.get()
                    && data.reason != flui_platform::input::pointer::CancelReason::Superseded =>
            {
                cancels.set(cancels.get() + 1);
            }
            PointerEvent::Cancel(data) if data.pointer.id == third => {
                later.set(later.get() + 1);
                assert!(!competing, "later lifecycle cancellation second failure");
            }
            PointerEvent::Up(data) if data.pointer.id == second && did_replace.get() => {
                ups.set(ups.get() + 1);
            }
            _ => {}
        }));
    binding.handle_pointer_event(&contact_event(first, old_device, false, 0), |_| {
        HitTestResult::new()
    });
    binding.handle_pointer_event(
        &contact_event(second, old_device, false, 10_000_000),
        |_| HitTestResult::new(),
    );
    binding.handle_pointer_event(&contact_event(third, old_device, false, 15_000_000), |_| {
        HitTestResult::new()
    });
    let result = catch_unwind(AssertUnwindSafe(|| {
        if device_removed {
            let event = PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                old_device,
                PointerKind::Mouse,
                EventTime::from_nanos(30_000_000),
            ));
            binding.handle_pointer_event(&event, |_| panic!("device lifecycle must not hit-test"));
        } else {
            binding.cancel_active_pointers();
        }
    }));
    if competing {
        let payload = result.expect_err("first cancellation failure propagates after cleanup");
        assert_eq!(
            flui_foundation::panic::payload_text(&*payload),
            Some("first lifecycle cancellation failure")
        );
    } else {
        result.expect("healthy lifecycle cleanup");
    }
    assert!(
        replaced.get(),
        "first contact cancellation re-admitted the competing identity"
    );
    assert!(
        !binding.has_hit_test(first),
        "original first contact retired"
    );
    assert_eq!(
        later_cancels.get(),
        1,
        "later accepted cancellation remains deliverable after first failure"
    );
    assert!(
        !binding.has_hit_test(third),
        "later original contact retired"
    );
    assert_eq!(
        replacement_cancels.get(),
        0,
        "snapshot cancellation must not reach a newer admitted sequence"
    );
    assert!(
        binding.has_hit_test(second),
        "replacement retains its terminal delivery obligation"
    );
    binding.handle_pointer_event(&contact_event(second, new_device, true, 40_000_000), |_| {
        panic!("captured Up must not hit-test")
    });
    assert_eq!(
        replacement_ups.get(),
        1,
        "replacement delivers its own healthy Up after containment"
    );
    assert_eq!(binding.active_pointer_count(), 0);
    assert!(binding.arena().is_empty());
    binding.handle_pointer_event(&contact_event(first, new_device, false, 50_000_000), |_| {
        HitTestResult::new()
    });
    binding.handle_pointer_event(&contact_event(first, new_device, true, 60_000_000), |_| {
        HitTestResult::new()
    });
    assert_eq!(
        binding.active_pointer_count(),
        0,
        "later independent contact remains healthy"
    );
}

fn checked_down_refuses_non_finite_position() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::Cell, rc::Rc};
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for position in [Offset::new(bad, 0.0), Offset::new(0.0, bad)] {
            let binding = GestureBinding::new();
            let hits = Cell::new(0);
            let deliveries = Rc::new(Cell::new(0));
            let log = Rc::clone(&deliveries);
            binding
                .pointer_router()
                .add_global_handler(Rc::new(move |_| log.set(log.get() + 1)));
            let pointer = PointerId::try_from(2).expect("nonzero pointer");
            assert!(
                make_down_event_for_id(pointer, position, PointerKind::Touch).is_err(),
                "checked vocabulary refuses invalid Down before binding admission"
            );
            assert_eq!(hits.get(), 0);
            assert_eq!(deliveries.get(), 0);
            let route = |_| {
                hits.set(hits.get() + 1);
                HitTestResult::new()
            };
            binding.handle_pointer_event(
                &make_down_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                    .expect("finite input"),
                route,
            );
            binding.handle_pointer_event(
                &make_up_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                    .expect("finite input"),
                route,
            );
            assert_eq!(
                hits.get(),
                1,
                "healthy contact can be admitted after constructor refusal"
            );
            assert_eq!(
                deliveries.get(),
                2,
                "healthy contact and terminal event are delivered"
            );
        }
    }
}

#[derive(Clone, Copy)]
enum NonFiniteInput {
    HoverMove,
    ContactMove,
    Wheel,
    Pinch,
    PinchDuringContact,
}

fn assert_non_finite_motion_or_signal_is_refused(input: NonFiniteInput) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id as checked_move,
        make_pinch_gesture_event as checked_pinch, make_scroll_event as checked_scroll,
        make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::Cell, rc::Rc};

    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for position in [Offset::new(bad, 0.0), Offset::new(0.0, bad)] {
            let binding = GestureBinding::new();
            let hits = Cell::new(0);
            let deliveries = Rc::new(Cell::new(0));
            let log = Rc::clone(&deliveries);
            binding
                .pointer_router()
                .add_global_handler(Rc::new(move |_| log.set(log.get() + 1)));
            // Native PanZoom uses its own virtual contact identity; it cannot
            // reuse the live touch contact that is kept captured here.
            let pointer = PointerId::new(core::num::NonZeroU64::MIN);
            let route = |_| {
                hits.set(hits.get() + 1);
                HitTestResult::new()
            };
            let captured = matches!(
                input,
                NonFiniteInput::ContactMove | NonFiniteInput::PinchDuringContact
            );
            if captured {
                binding.handle_pointer_event(
                    &make_down_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                        .expect("finite input"),
                    route,
                );
                assert_eq!(deliveries.get(), 1, "healthy contact was admitted");
            }
            hits.set(0);
            deliveries.set(0);
            let event = |position| match input {
                // A hover is a mouse with every button up.
                NonFiniteInput::HoverMove => checked_move(pointer, position, PointerKind::Mouse)
                    .map(|mut event| {
                        if let flui_interaction::events::PointerEvent::Move(motion) = &mut event {
                            motion.buttons = flui_interaction::events::PointerButtons::NONE;
                        }
                        event
                    }),
                NonFiniteInput::ContactMove => checked_move(pointer, position, PointerKind::Touch),
                NonFiniteInput::Wheel => checked_scroll(position, Offset::new(0.0, 10.0)),
                NonFiniteInput::Pinch | NonFiniteInput::PinchDuringContact => {
                    checked_pinch(position, 0.1)
                }
            };
            assert!(
                event(position).is_err(),
                "checked position refuses invalid input before delivery"
            );
            binding.flush_pending_moves();
            assert_eq!(hits.get(), 0, "invalid position must not reach hit testing");
            assert_eq!(
                deliveries.get(),
                0,
                "invalid position must not reach pointer consumers"
            );

            binding
                .handle_pointer_event(&event(Offset::new(2.0, 0.0)).expect("finite input"), route);
            binding.flush_pending_moves();
            assert_eq!(deliveries.get(), 1, "healthy input follows refused input");
            if captured {
                let expected_hits =
                    usize::from(matches!(input, NonFiniteInput::PinchDuringContact));
                assert_eq!(
                    hits.get(),
                    expected_hits,
                    "native gestures hit-test independently while contact motion retains its route"
                );
                binding.handle_pointer_event(
                    &make_up_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                        .expect("finite input"),
                    route,
                );
                assert_eq!(
                    deliveries.get(),
                    2,
                    "the admitted contact still delivers its terminal event"
                );
                assert_eq!(
                    hits.get(),
                    expected_hits,
                    "touch Up retains its captured route"
                );
            } else {
                assert_eq!(hits.get(), 1, "healthy input performs a fresh hit test");
            }
        }
    }
}

fn non_finite_hover_move_is_refused() {
    assert_non_finite_motion_or_signal_is_refused(NonFiniteInput::HoverMove);
}
fn non_finite_contact_move_is_refused() {
    assert_non_finite_motion_or_signal_is_refused(NonFiniteInput::ContactMove);
}
fn non_finite_wheel_position_is_refused() {
    assert_non_finite_motion_or_signal_is_refused(NonFiniteInput::Wheel);
}
fn non_finite_pinch_position_is_refused() {
    assert_non_finite_motion_or_signal_is_refused(NonFiniteInput::Pinch);
}
fn non_finite_pinch_during_contact_is_refused() {
    assert_non_finite_motion_or_signal_is_refused(NonFiniteInput::PinchDuringContact);
}

fn hardware_trace_event(
    mut event: flui_interaction::events::PointerEvent,
    nanos: u64,
) -> flui_interaction::events::PointerEvent {
    use flui_interaction::events::PointerEvent;
    match &mut event {
        PointerEvent::Down(data) => {
            data.sample.time = flui_platform::EventTime::from_nanos(nanos);
        }
        PointerEvent::Up(data) => {
            data.sample.time = flui_platform::EventTime::from_nanos(nanos);
        }
        PointerEvent::Move(data) => {
            let mut sample = *data.current();
            sample.time = flui_platform::EventTime::from_nanos(nanos);
            *data = flui_interaction::events::PointerMove::new(data.pointer, data.buttons, sample)
                .with_modifiers(data.modifiers)
                .with_coalesced(data.coalesced().to_vec())
                .with_predicted(data.predicted().to_vec());
        }
        _ => {}
    }
    event
}

fn curved_hardware_moves() -> Vec<flui_interaction::events::PointerEvent> {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        events::{PointerEvent, PointerKind, make_move_event_for_id},
        ids::PointerId,
    };
    // x = 20_000 t², in logical pixels and seconds. The hardware's last
    // velocity is 2_000 px/s; retaining only the endpoints loses the curvature.
    let mut moves: Vec<_> = [(20_u64, 8.0), (30, 18.0), (40, 32.0), (50, 50.0)]
        .into_iter()
        .map(|(millis, x)| {
            hardware_trace_event(
                make_move_event_for_id(
                    PointerId::new(core::num::NonZeroU64::MIN),
                    Offset::new(x, 0.0),
                    PointerKind::Touch,
                )
                .expect("finite input"),
                1_000_000_000 + millis * 1_000_000,
            )
        })
        .collect();
    let earlier = hardware_trace_event(
        make_move_event_for_id(
            PointerId::new(core::num::NonZeroU64::MIN),
            Offset::new(2.0, 0.0),
            PointerKind::Touch,
        )
        .expect("finite input"),
        1_010_000_000,
    );
    if let (PointerEvent::Move(first), PointerEvent::Move(earlier)) = (&mut moves[0], earlier) {
        *first = first.clone().with_coalesced(vec![*earlier.current()]);
    }
    moves
}

fn frame_coalescing_preserves_hardware_history() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        binding::GestureBinding,
        events::{PointerEvent, PointerKind, make_down_event_for_id, make_up_event_for_id},
        ids::PointerId,
        pointer::HitTestResult,
    };
    use std::{cell::RefCell, rc::Rc};
    let binding = GestureBinding::new();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&observed);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            if let PointerEvent::Move(movement) = event {
                let history: Vec<_> = movement
                    .coalesced()
                    .iter()
                    .map(|sample| (sample.time.as_nanos(), sample.position.get().x))
                    .collect();
                log.borrow_mut().push((
                    movement.current().time.as_nanos(),
                    movement.current().position.get().x,
                    history,
                ));
            }
        }));
    for flush_each in [true, false, true] {
        observed.borrow_mut().clear();
        binding.handle_pointer_event(
            &hardware_trace_event(
                make_down_event_for_id(
                    PointerId::new(core::num::NonZeroU64::MIN),
                    Offset::ZERO,
                    PointerKind::Touch,
                )
                .expect("finite input"),
                1_000_000_000,
            ),
            |_| HitTestResult::new(),
        );
        for event in curved_hardware_moves() {
            binding.handle_pointer_event(&event, |_| HitTestResult::new());
            if flush_each {
                binding.flush_pending_moves();
            }
        }
        binding.flush_pending_moves();
        binding.handle_pointer_event(
            &hardware_trace_event(
                make_up_event_for_id(
                    PointerId::new(core::num::NonZeroU64::MIN),
                    Offset::new(50.0, 0.0),
                    PointerKind::Touch,
                )
                .expect("finite input"),
                1_050_000_000,
            ),
            |_| HitTestResult::new(),
        );
        let collected = observed.borrow();
        assert_eq!(
            collected.len(),
            if flush_each { 4 } else { 1 },
            "one dispatch per frame"
        );
        if flush_each {
            assert_eq!(
                collected[0].2,
                [(1_010_000_000, 2.0)],
                "backend history survives ordinary delivery"
            );
        } else {
            assert_eq!(collected[0].0, 1_050_000_000);
            assert_eq!(collected[0].1, 50.0);
            assert_eq!(
                collected[0].2,
                [
                    (1_010_000_000, 2.0),
                    (1_020_000_000, 8.0),
                    (1_030_000_000, 18.0),
                    (1_040_000_000, 32.0)
                ],
                "earlier hardware samples survive frame replacement in time order"
            );
        }
    }
}

#[derive(Clone, Copy)]
enum HardwareVelocityProducer {
    Drag,
    MultiDrag,
    Scale,
    TapDrag,
}

fn velocity_for_hardware_trace(producer: HardwareVelocityProducer, flush_each: bool) -> f64 {
    use flui_foundation::ManualClock;
    use flui_foundation::geometry::Offset;
    use flui_interaction::{
        binding::GestureBinding,
        events::{PointerEvent, PointerKind, make_down_event_for_id, make_up_event_for_id},
        gesture::{
            DragAxis, DragGestureRecognizer, GestureRecognizer, MultiDragAxis, MultiDragEndDetails,
            MultiDragGestureRecognizer, MultiDragHandle, MultiDragUpdateDetails,
            ScaleGestureRecognizer, TapAndDragGestureRecognizer,
        },
        ids::PointerId,
        pointer::{HitTestResult, PointerDispatch},
    };
    use std::{cell::RefCell, rc::Rc};
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let velocities = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&velocities);
    struct DragClient(Rc<RefCell<Vec<f64>>>);
    impl MultiDragHandle for DragClient {
        fn update(&self, _: MultiDragUpdateDetails) {}
        fn end(&self, details: MultiDragEndDetails) {
            self.0
                .borrow_mut()
                .push(details.velocity.pixels_per_second.dx);
        }
        fn cancel(&self) {}
    }
    let drag: Rc<dyn GestureRecognizer> = match producer {
        HardwareVelocityProducer::Drag => {
            DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                .on_end(move |details| log.borrow_mut().push(details.primary_velocity))
                .build()
        }
        HardwareVelocityProducer::MultiDrag => {
            MultiDragGestureRecognizer::builder(binding.arena().clone(), MultiDragAxis::Horizontal)
                .on_start(move |_, _| Some(Rc::new(DragClient(Rc::clone(&log)))))
                .build()
        }
        HardwareVelocityProducer::Scale => ScaleGestureRecognizer::builder(binding.arena().clone())
            .on_end(move |details| log.borrow_mut().push(details.velocity))
            .build(),
        HardwareVelocityProducer::TapDrag => {
            TapAndDragGestureRecognizer::builder(binding.arena().clone())
                .on_drag_end(move |details| {
                    log.borrow_mut().push(details.velocity.pixels_per_second.dx);
                })
                .build()
        }
    };
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| {
            let dispatch = PointerDispatch::at_root(event);
            if matches!(event, PointerEvent::Down(_)) {
                drag.add_pointer(dispatch);
            } else {
                drag.handle_event(dispatch);
            }
        }));
    binding.handle_pointer_event(
        &hardware_trace_event(
            make_down_event_for_id(
                PointerId::new(core::num::NonZeroU64::MIN),
                Offset::ZERO,
                PointerKind::Touch,
            )
            .expect("finite input"),
            1_000_000_000,
        ),
        |_| HitTestResult::new(),
    );
    let second_pointer = PointerId::try_from(2).expect("nonzero pointer");
    if matches!(producer, HardwareVelocityProducer::Scale) {
        binding.handle_pointer_event(
            &hardware_trace_event(
                make_down_event_for_id(second_pointer, Offset::new(100.0, 0.0), PointerKind::Touch)
                    .expect("finite input"),
                1_000_000_000,
            ),
            |_| HitTestResult::new(),
        );
    }
    for event in curved_hardware_moves() {
        binding.handle_pointer_event(&event, |_| HitTestResult::new());
        if flush_each {
            binding.flush_pending_moves();
        }
    }
    binding.flush_pending_moves();
    binding.handle_pointer_event(
        &hardware_trace_event(
            make_up_event_for_id(
                PointerId::new(core::num::NonZeroU64::MIN),
                Offset::new(50.0, 0.0),
                PointerKind::Touch,
            )
            .expect("finite input"),
            1_050_000_000,
        ),
        |_| HitTestResult::new(),
    );
    if matches!(producer, HardwareVelocityProducer::Scale) {
        binding.handle_pointer_event(
            &hardware_trace_event(
                make_up_event_for_id(second_pointer, Offset::new(100.0, 0.0), PointerKind::Touch)
                    .expect("finite input"),
                1_050_000_000,
            ),
            |_| HitTestResult::new(),
        );
    }
    let values = velocities.borrow();
    assert_eq!(values.len(), 1, "one healthy accepted drag ends");
    assert!(
        binding.arena().is_empty(),
        "terminal delivery retires the arena"
    );
    values[0]
}

fn frame_coalesced_history_reaches_drag_velocity() {
    assert_frame_coalesced_velocity(HardwareVelocityProducer::Drag, 2_000.0);
}

fn frame_coalesced_history_reaches_multi_drag_velocity() {
    assert_frame_coalesced_velocity(HardwareVelocityProducer::MultiDrag, 2_000.0);
}

fn frame_coalesced_history_reaches_scale_velocity() {
    assert_frame_coalesced_velocity(HardwareVelocityProducer::Scale, -20.0);
}

fn frame_coalesced_history_reaches_tap_drag_velocity() {
    assert_frame_coalesced_velocity(HardwareVelocityProducer::TapDrag, 2_000.0);
}

fn assert_frame_coalesced_velocity(producer: HardwareVelocityProducer, expected: f64) {
    let ordinary = velocity_for_hardware_trace(producer, true);
    let tolerance = expected.abs() * 0.01;
    assert!(
        ordinary.is_finite() && (ordinary - expected).abs() < tolerance,
        "ordinary producer proves the hardware curve: {ordinary}"
    );
    let batched = velocity_for_hardware_trace(producer, false);
    let later_ordinary = velocity_for_hardware_trace(producer, true);
    assert!(
        (later_ordinary - ordinary).abs() < 0.01,
        "healthy later dispatch remains reproducible"
    );
    assert!(
        batched.is_finite() && (batched - ordinary).abs() < tolerance,
        "same hardware samples must yield the same end velocity at frame cadence: ordinary={ordinary}, coalesced={batched}"
    );
}

/// A name for what a target or the router heard.
fn heard(event: &flui_interaction::events::PointerEvent) -> String {
    use flui_interaction::events::PointerEvent;
    let id =
        flui_interaction::events::PointerEventExt::pointer_id(event).map_or(0, |id| id.get().get());
    match event {
        PointerEvent::Down(_) => format!("down {id}"),
        PointerEvent::Move(_) => format!("move {id}"),
        PointerEvent::Up(_) => format!("up {id}"),
        PointerEvent::Cancel(cancel) => format!("cancel {id} {:?}", cancel.reason),
        _ => format!("other {id}"),
    }
}

/// A Down for a pointer whose earlier contact never ended: the old contact's
/// route hears one `Cancel(Superseded)` before the new Down, and the new
/// contact completes.
fn superseding_down_cancels_the_old_contact_once() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let targets = Rc::new(RefCell::new(Vec::new()));
    let router = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&router);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event| sink.borrow_mut().push(heard(event))));
    let finger = PointerId::try_from(1_u64).expect("pointer");
    lane.enter(|| {
        let sink = Rc::clone(&targets);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| sink.borrow_mut().push(heard(dispatch.global)))
            .expect("target");
        let path = || {
            let mut result = HitTestResult::new();
            result.add(hit_entry(target.clone()));
            result
        };
        let send = |event| {
            binding.handle_pointer_event(&event, |_| path());
            binding.flush_pending_moves();
        };
        send(make_down_event_for_id(finger, Offset::ZERO, PointerKind::Touch).expect("down"));
        send(
            make_move_event_for_id(finger, Offset::new(5.0, 0.0), PointerKind::Touch)
                .expect("move"),
        );
        // The platform lost the Up: the same pointer goes down again.
        send(make_down_event_for_id(finger, Offset::ZERO, PointerKind::Touch).expect("down"));
        send(make_up_event_for_id(finger, Offset::ZERO, PointerKind::Touch).expect("up"));
    });
    let expected = ["down 1", "move 1", "cancel 1 Superseded", "down 1", "up 1"];
    assert_eq!(
        *targets.borrow(),
        expected,
        "the old contact's route ends once"
    );
    assert_eq!(*router.borrow(), expected, "the router hears the same end");
    assert_eq!(binding.active_pointer_count(), 0);
}

/// At the simultaneous-contact limit a new Down cancels the oldest contact,
/// once, and is admitted: a backend that lost Ups cannot lock input out.
fn contact_limit_supersedes_the_oldest_contact() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let targets = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let sink = Rc::clone(&targets);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| sink.borrow_mut().push(heard(dispatch.global)))
            .expect("target");
        let path = || {
            let mut result = HitTestResult::new();
            result.add(hit_entry(target.clone()));
            result
        };
        let pointer = |raw: u64| PointerId::try_from(raw).expect("nonzero pointer");
        for raw in 1..=33 {
            binding.handle_pointer_event(
                &make_down_event_for_id(pointer(raw), Offset::ZERO, PointerKind::Touch)
                    .expect("down"),
                |_| path(),
            );
        }
        assert_eq!(binding.active_pointer_count(), 32, "the limit holds");
        assert_eq!(
            targets.borrow()[32..],
            ["cancel 1 Superseded".to_owned(), "down 33".to_owned()],
            "the oldest contact ends once, then the new one is admitted"
        );
        targets.borrow_mut().clear();
        // What the platform still reports of the cancelled contact belongs to
        // no contact: no target hears it.
        binding.handle_pointer_event(
            &make_move_event_for_id(pointer(1), Offset::new(5.0, 0.0), PointerKind::Touch)
                .expect("move"),
            |_| path(),
        );
        binding.flush_pending_moves();
        binding.handle_pointer_event(
            &make_up_event_for_id(pointer(33), Offset::ZERO, PointerKind::Touch).expect("up"),
            |_| path(),
        );
        assert_eq!(*targets.borrow(), ["up 33"]);
        binding.handle_lifecycle_pause();
    });
}

/// A pressed move with no contact (a drag begun outside the window) reaches
/// the router, never a target as a drag; hover still follows it.
fn pressed_move_without_contact_reaches_only_the_router() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_move_event_for_id};
    use flui_interaction::pointer::{MouseRegionCallbacks, MouseTrackerAnnotation};
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::RefCell, rc::Rc};

    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        let lane = InteractionLane::try_new().expect("owner lane");
        let binding = GestureBinding::new();
        let targets = Rc::new(RefCell::new(Vec::new()));
        let router = Rc::new(RefCell::new(Vec::new()));
        let entered = Rc::new(RefCell::new(0));
        let sink = Rc::clone(&router);
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |event| sink.borrow_mut().push(heard(event))));
        lane.enter(|| {
            let handle = lane.dispatch_handle();
            let sink = Rc::clone(&targets);
            let target = handle
                .register_pointer(move |dispatch| sink.borrow_mut().push(heard(dispatch.global)))
                .expect("target");
            let count = Rc::clone(&entered);
            let region = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| *count.borrow_mut() += 1)),
                    ..MouseRegionCallbacks::default()
                })
                .expect("region");
            let id = RenderId::new(2);
            let pressed = make_move_event_for_id(
                PointerId::try_from(4_u64).expect("pointer"),
                Offset::new(5.0, 0.0),
                kind,
            )
            .expect("pressed move");
            binding.handle_pointer_event(&pressed, |_| {
                let mut result = HitTestResult::new();
                result.add(hit_entry(target));
                result.add(
                    HitTestEntry::new(id).mouse_annotation(MouseTrackerAnnotation::new(id, region)),
                );
                result
            });
            binding.flush_pending_moves();
        });
        assert!(
            targets.borrow().is_empty(),
            "{kind:?}: no target hears a drag"
        );
        assert_eq!(
            *router.borrow(),
            ["move 4"],
            "{kind:?}: the router observes it"
        );
        assert_eq!(
            *entered.borrow(),
            usize::from(kind == PointerKind::Mouse),
            "{kind:?}: a mouse's hover follows it"
        );
    }
}

/// A target unregistered while its contact is down hears no more of that
/// contact's moves, and still hears the contact's end (ADR-0164).
fn unregistered_target_hears_only_its_contacts_end() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::{cell::RefCell, rc::Rc};

    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let targets = Rc::new(RefCell::new(Vec::new()));
    let finger = PointerId::try_from(1_u64).expect("pointer");
    lane.enter(|| {
        let handle = lane.dispatch_handle();
        let sink = Rc::clone(&targets);
        let target = handle
            .register_pointer(move |dispatch| sink.borrow_mut().push(heard(dispatch.global)))
            .expect("target");
        binding.handle_pointer_event(
            &make_down_event_for_id(finger, Offset::ZERO, PointerKind::Touch).expect("down"),
            {
                let down_target = target.clone();
                move |_| {
                    let mut result = HitTestResult::new();
                    result.add(hit_entry(down_target));
                    result
                }
            },
        );
        handle.unregister_pointer(target).expect("unregister");
        binding.handle_pointer_event(
            &make_move_event_for_id(finger, Offset::new(5.0, 0.0), PointerKind::Touch)
                .expect("move"),
            |_| panic!("a contact keeps its route"),
        );
        binding.flush_pending_moves();
        binding.handle_pointer_event(
            &make_up_event_for_id(finger, Offset::ZERO, PointerKind::Touch).expect("up"),
            |_| panic!("a contact keeps its route"),
        );
    });
    assert_eq!(*targets.borrow(), ["down 1", "up 1"]);
}

/// A mouse whose contact was refused (cancelled on focus loss while pressed,
/// or refused because the binding could admit nothing) hovers again once its
/// buttons are up.
fn refused_mouse_hovers_once_its_buttons_are_up() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerButtons, PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
    };
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};
    use std::cell::Cell;

    for saturated in [false, true] {
        let lane = InteractionLane::try_new().expect("owner lane");
        let binding = if saturated {
            // One identity left: every later Down is refused.
            GestureBinding::new().with_sequences_after(u64::MAX - 1)
        } else {
            GestureBinding::new()
        };
        let mouse = PointerId::try_from(1_u64).expect("pointer");
        let hits = Cell::new(0);
        let probe = |_| {
            hits.set(hits.get() + 1);
            HitTestResult::new()
        };
        lane.enter(|| {
            let down = |raw: u64| {
                make_down_event_for_id(
                    PointerId::try_from(raw).expect("pointer"),
                    Offset::ZERO,
                    PointerKind::Mouse,
                )
                .expect("down")
            };
            binding.handle_pointer_event(&down(1), probe);
            binding.cancel_active_pointers();
            if saturated {
                // Refusals past what the binding tracks suppress every
                // untracked tail.
                for raw in 2..=40 {
                    binding.handle_pointer_event(&down(raw), probe);
                }
            }
            hits.set(0);
            let mut pressed =
                make_move_event_for_id(mouse, Offset::new(5.0, 0.0), PointerKind::Mouse)
                    .expect("move");
            binding.handle_pointer_event(&pressed, probe);
            assert_eq!(
                hits.get(),
                0,
                "saturated={saturated}: the refused drag stays refused"
            );
            if let PointerEvent::Move(motion) = &mut pressed {
                motion.buttons = PointerButtons::NONE;
            }
            binding.handle_pointer_event(&pressed, probe);
            binding.flush_pending_moves();
            assert_eq!(
                hits.get(),
                1,
                "saturated={saturated}: the buttons-up move hovers"
            );
        });
    }
}

fn refusal_saturation_preserves_admitted_contacts_and_resets_with_lifecycle() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
        make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::{
        binding::GestureBinding,
        ids::PointerId,
        pointer::{HitTestResult, PointerCapture},
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::new();
    let delivered = Rc::new(Cell::new(0));
    let log = Rc::clone(&delivered);
    binding
        .pointer_router()
        .add_global_handler(Rc::new(move |_| log.set(log.get() + 1)));
    let tokens = Rc::new(RefCell::new(Vec::<PointerCapture>::new()));
    let pointer = |raw: u64| PointerId::try_from(raw).expect("nonzero pointer");
    lane.enter(|| {
        let held = Rc::clone(&tokens);
        let target = lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                if matches!(dispatch.global, PointerEvent::Down(_)) {
                    held.borrow_mut()
                        .push(dispatch.capture().expect("real Down"));
                }
            })
            .expect("target");
        let path = || {
            let mut result = HitTestResult::new();
            result.add(hit_entry(target.clone()));
            result
        };
        let send = |event: PointerEvent| {
            binding.handle_pointer_event(&event, |_| path());
            binding.flush_pending_moves();
        };
        let down = |raw| make_down_event_for_id(pointer(raw), Offset::ZERO, PointerKind::Touch);
        let moved = |raw| make_move_event_for_id(pointer(raw), Offset::ZERO, PointerKind::Touch);
        let up = |raw| make_up_event_for_id(pointer(raw), Offset::ZERO, PointerKind::Touch);
        // Focus loss refuses the tails of every pressed contact; one more
        // contact whose capture is then released fills the refusal table.
        for raw in 1..=32 {
            send(down(raw).expect("finite input"));
        }
        binding.cancel_active_pointers();
        tokens.borrow_mut().clear();
        send(down(33).expect("finite input"));
        tokens.borrow_mut().clear();
        binding.flush_pending_moves();
        assert_eq!(binding.active_pointer_count(), 0);

        send(down(34).expect("finite input"));
        delivered.set(0);
        send(moved(34).expect("finite input"));
        assert_eq!(
            delivered.get(),
            1,
            "saturation preserves an admitted contact's Move"
        );
        delivered.set(0);
        let unknown = 200;
        send(moved(unknown).expect("finite input"));
        send(up(unknown).expect("finite input"));
        send(make_cancel_event_for_id(
            pointer(unknown),
            PointerKind::Touch,
        ));
        assert_eq!(
            delivered.get(),
            0,
            "saturation suppresses every untracked tail"
        );
        send(up(34).expect("finite input"));
        send(down(unknown).expect("finite input"));
        send(moved(unknown).expect("finite input"));
        send(up(unknown).expect("finite input"));
        assert_eq!(
            delivered.get(),
            4,
            "saturation still admits a fresh Down and delivers its full sequence"
        );
        send(up(33).expect("finite input"));
        send(moved(unknown).expect("finite input"));
        assert_eq!(
            delivered.get(),
            4,
            "an unknown terminal event cannot lift saturation"
        );
        tokens.borrow_mut().clear();
        binding.handle_lifecycle_pause();
        send(moved(unknown).expect("finite input"));
        assert_eq!(
            delivered.get(),
            5,
            "lifecycle reset restores ordinary admission"
        );
    });
}

#[derive(Clone, Copy)]
enum SignalRoute {
    Wheel,
    Pinch,
    CapturedPinch,
}

fn assert_signal_claim_delivery(route: SignalRoute, competing: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_pinch_gesture_event,
        make_scroll_event, make_up_event_for_id,
    };
    use flui_interaction::{
        binding::GestureBinding,
        ids::PointerId,
        pointer::{EventPropagation, HitTestResult},
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let failing = Rc::new(Cell::new(true));
    let claims = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(0));
    lane.enter(|| {
        let fail = Rc::clone(&failing);
        let pointer = handle
            .register_pointer(move |dispatch| {
                if matches!(
                    dispatch.local,
                    PointerEvent::Scroll(_) | PointerEvent::PanZoom(_)
                ) && fail.get()
                {
                    panic!("pointer listener first failure");
                }
            })
            .expect("pointer target");
        let later = Rc::clone(&observed);
        let observer = handle
            .register_pointer(move |dispatch| {
                if matches!(
                    dispatch.local,
                    PointerEvent::Scroll(_) | PointerEvent::PanZoom(_)
                ) {
                    later.set(later.get() + 1);
                }
            })
            .expect("later pointer target");
        let calls = Rc::clone(&claims);
        let fail = Rc::clone(&failing);
        let claim = move || {
            calls.set(calls.get() + 1);
            assert!(!(competing && fail.get()), "claim handler second failure");
            EventPropagation::Stop
        };
        let entry = match route {
            SignalRoute::Wheel => hit_entry(pointer).scroll_target(
                handle
                    .register_scroll(move |_| claim())
                    .expect("scroll target"),
            ),
            SignalRoute::Pinch | SignalRoute::CapturedPinch => hit_entry(pointer).pan_zoom_target(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("pan-zoom target"),
            ),
        };
        let mut path = HitTestResult::new();
        path.add(entry);
        path.add(hit_entry(observer));
        let signal = match route {
            SignalRoute::Wheel => {
                make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite input")
            }
            SignalRoute::Pinch | SignalRoute::CapturedPinch => {
                make_pinch_gesture_event(Offset::ZERO, 0.1).expect("finite input")
            }
        };
        let pointer = PointerId::new(core::num::NonZeroU64::MIN);
        if matches!(route, SignalRoute::CapturedPinch) {
            binding.handle_pointer_event(
                &make_down_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                    .expect("finite input"),
                |_| path.clone(),
            );
        }
        let failure = catch_unwind(AssertUnwindSafe(|| {
            binding.handle_pointer_event(&signal, |_| path.clone());
        }))
        .expect_err("pointer listener failure propagates");
        assert_eq!(
            flui_foundation::panic::payload_text(&*failure),
            Some("pointer listener first failure"),
            "the first failure remains authoritative"
        );
        assert_eq!(observed.get(), 1, "the pointer observation round finishes");
        assert_eq!(
            claims.get(),
            1,
            "accepted signal reaches the claim walk after pointer failure"
        );
        failing.set(false);
        binding.handle_pointer_event(&signal, |_| path.clone());
        assert_eq!(observed.get(), 2, "healthy observation follows containment");
        assert_eq!(claims.get(), 2, "healthy claim follows containment");
        if matches!(route, SignalRoute::CapturedPinch) {
            binding.handle_pointer_event(
                &make_up_event_for_id(pointer, Offset::ZERO, PointerKind::Touch)
                    .expect("finite input"),
                |_| path.clone(),
            );
        }
    });
}

fn wheel_listener_failure_keeps_claim_delivery() {
    assert_signal_claim_delivery(SignalRoute::Wheel, false);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollLeaseCase {
    Failure,
    Competing,
    Retired,
    TerminalReentry,
    ClaimReentry,
    FocusLoss,
    KindMetadata,
    RoleMetadata,
    RepeatedStart,
}

fn scroll_selected_failure_keeps_lease() {
    assert_scroll_lease(ScrollLeaseCase::Failure);
}
fn scroll_observer_failure_stays_first() {
    assert_scroll_lease(ScrollLeaseCase::Competing);
}
fn scroll_retired_target_does_not_chain() {
    assert_scroll_lease(ScrollLeaseCase::Retired);
}
fn scroll_terminal_reentry_keeps_new_lease() {
    assert_scroll_lease(ScrollLeaseCase::TerminalReentry);
}
fn scroll_claim_reentry_keeps_new_lease() {
    assert_scroll_lease(ScrollLeaseCase::ClaimReentry);
}
fn scroll_focus_loss_releases_lease() {
    assert_scroll_lease(ScrollLeaseCase::FocusLoss);
}

fn scroll_kind_metadata_keeps_lease() {
    assert_scroll_lease(ScrollLeaseCase::KindMetadata);
}
fn scroll_role_metadata_keeps_lease() {
    assert_scroll_lease(ScrollLeaseCase::RoleMetadata);
}

fn scroll_owner_batch_preserves_reentrant_admission() {
    assert_signal_owner_batch(false, false);
}

fn scroll_device_batch_preserves_reentrant_admission() {
    assert_signal_owner_batch(true, false);
}

fn native_focus_batch_preserves_reentrant_admission() {
    assert_signal_owner_batch(false, true);
}
fn native_device_batch_preserves_reentrant_admission() {
    assert_signal_owner_batch(true, true);
}

fn assert_signal_owner_batch(device_removal: bool, native: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_scroll_event,
    };
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{EventPropagation, HitTestResult},
    };
    use flui_platform::{
        EventTime,
        input::pointer::{
            DeviceId, PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerDeviceChange, PointerId,
            PointerPosition, PointerSource, ScrollPhase,
        },
    };
    use std::{cell::Cell, rc::Rc};

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = Rc::new(GestureBinding::new());
    let selected_calls = Rc::new(Cell::new(0));
    let other_calls = Rc::new(Cell::new(0));
    let device = DeviceId::try_from(1_u64).expect("device");
    let first_pointer = PointerId::try_from(1_u64).expect("pointer");
    let packet = move |phase| {
        if native {
            let native_phase = match phase {
                ScrollPhase::Began => PanZoomPhase::Start,
                ScrollPhase::Changed => PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.2, 0.0).expect("native transform"),
                ),
                _ => unreachable!("batch fixture phase"),
            };
            return PointerEvent::PanZoom(PanZoomEvent::new(
                PointerSource::new(
                    PointerId::try_from(3_u64).expect("distinct native pointer"),
                    PointerKind::Trackpad,
                )
                .with_device(device),
                EventTime::from_nanos(0),
                PointerPosition::try_new(flui_foundation::geometry::Point::ZERO).expect("position"),
                native_phase,
            ));
        }
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
        else {
            unreachable!()
        };
        scroll.pointer.id = PointerId::try_from(3_u64).expect("distinct wheel pointer");
        scroll.pointer = scroll.pointer.with_device(device);
        scroll.phase = Some(phase);
        PointerEvent::Scroll(scroll)
    };
    lane.enter(|| {
        let calls = Rc::clone(&selected_calls);
        let claim = move || {
            calls.set(calls.get() + 1);
            EventPropagation::Stop
        };
        let selected_entry = if native {
            HitTestEntry::new(RenderId::new(1)).pan_zoom_target(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("reentrant consumer"),
            )
        } else {
            HitTestEntry::new(RenderId::new(1)).scroll_target(
                handle
                    .register_scroll(move |_| claim())
                    .expect("reentrant consumer"),
            )
        };
        let mut selected_path = HitTestResult::new();
        selected_path.add(selected_entry);
        let weak = Rc::downgrade(&binding);
        let observer = handle
            .register_pointer(move |dispatch| {
                if let PointerEvent::Cancel(cancel) = dispatch.local
                    && cancel.pointer.id == first_pointer
                {
                    weak.upgrade()
                        .expect("binding")
                        .handle_pointer_event(&packet(ScrollPhase::Began), |_| {
                            selected_path.clone()
                        });
                }
            })
            .expect("cancel observer");
        for id in [1_u64, 2] {
            let PointerEvent::Down(mut press) = make_down_event_for_id(
                PointerId::try_from(id).expect("pointer"),
                Offset::ZERO,
                PointerKind::Touch,
            )
            .expect("finite contact") else {
                unreachable!()
            };
            press.pointer = press.pointer.with_device(device);
            let down_observer = observer.clone();
            binding.handle_pointer_event(&PointerEvent::Down(press), move |_| {
                let mut path = HitTestResult::new();
                path.add(hit_entry(down_observer));
                path
            });
        }
        if device_removal {
            binding.handle_pointer_event(
                &PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                    device,
                    PointerKind::Touch,
                    EventTime::from_nanos(0),
                )),
                |_| panic!("device removal does not hit-test"),
            );
        } else {
            binding.cancel_active_pointers();
        }
        let calls = Rc::clone(&other_calls);
        let claim = move || {
            calls.set(calls.get() + 1);
            EventPropagation::Stop
        };
        let other_entry = if native {
            HitTestEntry::new(RenderId::new(2)).pan_zoom_target(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("other consumer"),
            )
        } else {
            HitTestEntry::new(RenderId::new(2)).scroll_target(
                handle
                    .register_scroll(move |_| claim())
                    .expect("other consumer"),
            )
        };
        binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| {
            let mut path = HitTestResult::new();
            path.add(other_entry);
            path
        });
        assert_eq!(
            selected_calls.get(),
            2,
            "an old cancellation batch cannot withdraw newly admitted scroll work"
        );
        assert_eq!(
            other_calls.get(),
            0,
            "reentrant source keeps exact consumption authority"
        );
    });
}

fn scroll_first_terminal_delta_remains_deliverable() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, make_scroll_event};
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{EventPropagation, HitTestResult},
    };
    use flui_platform::input::pointer::ScrollPhase;
    use std::{cell::Cell, rc::Rc};

    let packet = |phase| {
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
        else {
            unreachable!()
        };
        scroll.phase = Some(phase);
        PointerEvent::Scroll(scroll)
    };
    for prior_unconsumed in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();
        let first = Rc::new(Cell::new(0));
        let next = Rc::new(Cell::new(0));
        lane.enter(|| {
            let calls = Rc::clone(&first);
            let target = handle
                .register_scroll(move |_| {
                    calls.set(calls.get() + 1);
                    EventPropagation::Stop
                })
                .expect("terminal consumer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).scroll_target(target));
            if prior_unconsumed {
                binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| HitTestResult::new());
            }
            binding.handle_pointer_event(&packet(ScrollPhase::Ended), |_| path.clone());
            assert_eq!(
                first.get(),
                1,
                "first meaningful terminal delta is not discarded"
            );
            let calls = Rc::clone(&next);
            let target = handle
                .register_scroll(move |_| {
                    calls.set(calls.get() + 1);
                    EventPropagation::Stop
                })
                .expect("next consumer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(2)).scroll_target(target));
            binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| path.clone());
            assert_eq!(
                next.get(),
                1,
                "terminal consumption does not retain a scroll lease"
            );
        });
    }
}

fn scroll_claim_survives_capture_retirement() {
    assert_scroll_claim_retirement(false);
}

fn scroll_first_failure_survives_capture_retirement() {
    assert_scroll_claim_retirement(true);
}

fn assert_scroll_claim_retirement(competing: bool) {
    assert_signal_claim_retirement(competing, false);
}

fn native_claim_survives_capture_retirement() {
    assert_signal_claim_retirement(false, true);
}
fn native_first_failure_survives_capture_retirement() {
    assert_signal_claim_retirement(true, true);
}

fn assert_signal_claim_retirement(competing: bool, native: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, make_scroll_event};
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{EventPropagation, HitTestResult},
    };
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerId, PointerKind, PointerPosition,
            PointerSource, ScrollPhase,
        },
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    struct RetiredCapture;
    impl Drop for RetiredCapture {
        fn drop(&mut self) {
            panic!("consumed scroll capture retirement failure");
        }
    }
    let packet = move |phase| {
        if native {
            let native_phase = match phase {
                ScrollPhase::Began => PanZoomPhase::Start,
                ScrollPhase::Changed => PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.2, 0.0).expect("finite native transform"),
                ),
                ScrollPhase::Ended => PanZoomPhase::End,
                _ => unreachable!("fixture phase"),
            };
            return PointerEvent::PanZoom(PanZoomEvent::new(
                PointerSource::new(
                    PointerId::try_from(1_u64).expect("pointer"),
                    PointerKind::Trackpad,
                ),
                EventTime::from_nanos(0),
                PointerPosition::try_new(flui_foundation::geometry::Point::ZERO).expect("position"),
                native_phase,
            ));
        }
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
        else {
            unreachable!()
        };
        scroll.phase = Some(phase);
        PointerEvent::Scroll(scroll)
    };
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let selected_calls = Rc::new(Cell::new(0));
    let other_calls = Rc::new(Cell::new(0));
    #[derive(Clone)]
    enum Target {
        Wheel(flui_interaction::pointer::ScrollTarget),
        Native(flui_interaction::pointer::PanZoomTarget),
    }
    let entry = |id, target| match target {
        Target::Wheel(target) => HitTestEntry::new(RenderId::new(id)).scroll_target(target),
        Target::Native(target) => HitTestEntry::new(RenderId::new(id)).pan_zoom_target(target),
    };
    lane.enter(|| {
        let slot = Rc::new(std::cell::RefCell::new(None));
        let own_slot = Rc::clone(&slot);
        let own_handle = handle.clone();
        let calls = Rc::clone(&selected_calls);
        let capture = RetiredCapture;
        let claim = move || {
            let _ = &capture;
            calls.set(calls.get() + 1);
            let target = own_slot.borrow().clone().expect("published target");
            match target {
                Target::Wheel(target) => own_handle.unregister_scroll(target),
                Target::Native(target) => own_handle.unregister_pan_zoom(target),
            }
            .expect("withdraw callback ownership");
            EventPropagation::Stop
        };
        let selected = if native {
            Target::Native(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("selected target"),
            )
        } else {
            Target::Wheel(
                handle
                    .register_scroll(move |_| claim())
                    .expect("selected target"),
            )
        };
        *slot.borrow_mut() = Some(selected.clone());
        let observer = handle
            .register_pointer(move |_| {
                assert!(!competing, "scroll observer first failure");
            })
            .expect("observer");
        let mut selected_path = HitTestResult::new();
        selected_path.add(hit_entry(observer));
        selected_path.add(entry(1, selected));
        let payload = catch_unwind(AssertUnwindSafe(|| {
            binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| selected_path.clone());
        }))
        .expect_err("capture retirement propagates after consumption");
        assert_eq!(
            flui_foundation::panic::payload_text(&*payload),
            Some(if competing {
                "scroll observer first failure"
            } else {
                "consumed scroll capture retirement failure"
            })
        );
        assert_eq!(
            selected_calls.get(),
            1,
            "accepted claim runs despite earlier observer failure"
        );
        let calls = Rc::clone(&other_calls);
        let claim = move || {
            calls.set(calls.get() + 1);
            EventPropagation::Stop
        };
        let other = if native {
            Target::Native(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("healthy target"),
            )
        } else {
            Target::Wheel(
                handle
                    .register_scroll(move |_| claim())
                    .expect("healthy target"),
            )
        };
        let mut fresh_path = HitTestResult::new();
        fresh_path.add(entry(2, other));
        binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
        assert_eq!(
            other_calls.get(),
            0,
            "consumption stays latched even when its captures retire with a panic"
        );
        binding.handle_pointer_event(&packet(ScrollPhase::Ended), |_| fresh_path.clone());
        binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| fresh_path.clone());
        assert_eq!(
            other_calls.get(),
            1,
            "next sequence recovers after retirement containment"
        );
    });
}

fn assert_scroll_lease(case: ScrollLeaseCase) {
    assert_signal_lease(case, false);
}

fn native_selected_failure_keeps_lease() {
    assert_signal_lease(ScrollLeaseCase::Failure, true);
}
fn native_observer_failure_stays_first() {
    assert_signal_lease(ScrollLeaseCase::Competing, true);
}
fn native_retired_target_does_not_chain() {
    assert_signal_lease(ScrollLeaseCase::Retired, true);
}
fn native_terminal_reentry_keeps_new_lease() {
    assert_signal_lease(ScrollLeaseCase::TerminalReentry, true);
}
fn native_claim_reentry_keeps_new_lease() {
    assert_signal_lease(ScrollLeaseCase::ClaimReentry, true);
}
fn native_focus_loss_releases_lease() {
    assert_signal_lease(ScrollLeaseCase::FocusLoss, true);
}

fn native_repeated_start_keeps_selected_owner() {
    assert_signal_lease(ScrollLeaseCase::RepeatedStart, true);
}

fn native_staged_retirement_preserves_delivery_and_failure() {
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    for replacement in [false, true] {
        for competing in [false, true] {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = GestureBinding::new();
            let starts = Rc::new(Cell::new(0));
            let updates = Rc::new(Cell::new(0));
            let ends = Rc::new(Cell::new(0));
            let staged_starts = Rc::new(Cell::new(0));
            let retired = Rc::new(Cell::new(0));
            let fail_cleanup = Rc::new(Cell::new(true));
            let (started, updated, ended) = (starts.clone(), updates.clone(), ends.clone());
            let actor = ScaleGestureRecognizer::builder(binding.arena().clone())
                .on_start(move |_| {
                    started.set(started.get() + 1);
                    assert!(
                        !competing || started.get() != 1,
                        "winning native callback failure"
                    );
                })
                .on_update(move |_| updated.set(updated.get() + 1))
                .on_end(move |_| ended.set(ended.get() + 1))
                .build();
            let source = PointerSource::new(
                PointerId::try_from(810_u64).expect("source"),
                PointerKind::Trackpad,
            );
            let packet = |phase| {
                PointerEvent::PanZoom(PanZoomEvent::new(
                    source,
                    EventTime::from_nanos(0),
                    PointerPosition::try_new(Point::ZERO).expect("position"),
                    phase,
                ))
            };
            let update = || {
                packet(PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
                ))
            };
            lane.enter(|| {
                let owner = actor.clone();
                let winner = handle.register_pan_zoom(move |dispatch| {
                    if owner.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                        EventPropagation::Stop
                    } else { EventPropagation::Continue }
                }).expect("winner");
                let (begins, count, fail) = (staged_starts.clone(), retired.clone(), fail_cleanup.clone());
                let loser = handle.register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        begins.set(begins.get() + 1);
                        let (count, fail) = (count.clone(), fail.clone());
                        assert!(dispatch.on_retirement(move || {
                            count.set(count.get() + 1);
                            assert!(!fail.replace(false), "losing native retirement failure");
                        }), "binding Start supplies admitted retirement authority");
                    }
                    EventPropagation::Continue
                }).expect("loser");
                let mut path = HitTestResult::new();
                path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(winner));
                path.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(loser));
                binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| path.clone());
                let first = catch_unwind(AssertUnwindSafe(|| binding.handle_pointer_event(
                    &if replacement { packet(PanZoomPhase::Start) } else { update() }, |_| path.clone())));
                assert_eq!(first.expect_err("retirement failure").downcast_ref::<&str>(),
                    Some(&"losing native retirement failure"), "the earliest failure remains authoritative");
                if replacement {
                    assert_eq!(staged_starts.get(), 2,
                        "retirement of the replaced Start must not erase delivery of the new admitted Start");
                    let next = catch_unwind(AssertUnwindSafe(||
                        binding.handle_pointer_event(&update(), |_| path.clone())));
                    if competing {
                        assert_eq!(next.expect_err("winner failure").downcast_ref::<&str>(),
                            Some(&"winning native callback failure"));
                    } else { next.expect("new Start update"); }
                }
                assert_eq!((starts.get(), updates.get(), ends.get()), (1, 1, 0),
                    "accepted winning callbacks still run, and its source stays committed after a loser failure");
                binding.handle_pointer_event(&update(), |_| HitTestResult::new());
                assert_eq!(updates.get(), 2, "the committed winner recovers without fresh hit geometry");
                binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
                assert_eq!(ends.get(), 1);
                assert_eq!(retired.get(), if replacement { 2 } else { 1 });
            });
        }
    }
}

fn native_cancellation_destroys_captures_after_prior_capture_failure() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_interaction::events::make_down_event;
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            CancelReason, PanZoomEvent, PanZoomPhase, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    struct Capture(Rc<Cell<usize>>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    for cancel_all in [false, true] {
        for fail_capture in [false, true] {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = GestureBinding::new();
            let drops = Rc::new(Cell::new(0));
            let calls = Rc::new(Cell::new(0));
            let tokens = Rc::new(RefCell::new(Vec::new()));
            let fail = Rc::new(Cell::new(fail_capture));
            lane.enter(|| {
                let (retired, invoked) = (drops.clone(), calls.clone());
                let target = handle
                    .register_pan_zoom(move |dispatch| {
                        if dispatch.local.phase == PanZoomPhase::Start {
                            let capture = Capture(retired.clone());
                            let invoked = invoked.clone();
                            assert!(dispatch.on_retirement(move || {
                                let _keep = &capture;
                                invoked.set(invoked.get() + 1);
                            }));
                        }
                        EventPropagation::Continue
                    })
                    .expect("staged native owner");
                let mut native_path = HitTestResult::new();
                native_path.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(target));
                let start = PointerEvent::PanZoom(PanZoomEvent::new(
                    PointerSource::new(
                        PointerId::try_from(849_u64).expect("native source"),
                        PointerKind::Trackpad,
                    ),
                    EventTime::from_nanos(0),
                    PointerPosition::try_new(Point::ZERO).expect("position"),
                    PanZoomPhase::Start,
                ));
                binding.handle_pointer_event(&start, |_| native_path.clone());
                let (held, fails) = (tokens.clone(), fail.clone());
                let pointer = handle
                    .register_pointer(move |dispatch| match dispatch.local {
                        PointerEvent::Down(_) => held
                            .borrow_mut()
                            .push(dispatch.capture().expect("touch capture")),
                        PointerEvent::Cancel(cancel) => {
                            assert_eq!(cancel.reason, CancelReason::CaptureLost);
                            assert!(!fails.get(), "capture loss before native cancellation");
                        }
                        _ => {}
                    })
                    .expect("independent touch owner");
                let mut pointer_path = HitTestResult::new();
                pointer_path.add(hit_entry(pointer));
                binding.handle_pointer_event(
                    &make_down_event(Offset::ZERO, PointerKind::Touch).expect("touch Down"),
                    |_| pointer_path.clone(),
                );
                tokens.borrow_mut().clear();
                let cancel = || {
                    if cancel_all {
                        binding.cancel_all_pointer_sequences();
                    } else {
                        binding.cancel_active_pointers();
                    }
                };
                let result = catch_unwind(AssertUnwindSafe(cancel));
                if fail_capture {
                    assert_eq!(
                        result
                            .expect_err("earlier capture loss propagates")
                            .downcast_ref::<&str>(),
                        Some(&"capture loss before native cancellation")
                    );
                } else {
                    result.expect("healthy cancellation");
                }
                assert_eq!(
                    calls.get(),
                    1,
                    "accepted native cleanup still runs after prior capture failure"
                );
                assert_eq!(
                    drops.get(),
                    1,
                    "the native capture is destroyed once, after any prior capture failure"
                );
                fail.set(false);
                cancel();
                assert_eq!(calls.get(), 1, "retired admission is not delivered twice");
                binding.handle_pointer_event(&start, |_| native_path.clone());
                cancel();
                assert_eq!(
                    calls.get(),
                    2,
                    "fresh same-source admission still progresses"
                );
                assert_eq!(
                    drops.get(),
                    2,
                    "healthy recovery retires only its fresh capture"
                );
            });
        }
    }
}

fn native_claim_prior_observation_failure_destroys_captures() {
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    struct Capture(Rc<Cell<usize>>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    for (observer_failure, cleanup_failure, winner_failure) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();
        let drops = Rc::new(Cell::new(0));
        let cleanups = Rc::new(Cell::new(0));
        let starts = Rc::new(Cell::new(0));
        let updates = Rc::new(Cell::new(0));
        let ends = Rc::new(Cell::new(0));
        let (started, updated, ended) = (starts.clone(), updates.clone(), ends.clone());
        let actor = ScaleGestureRecognizer::builder(binding.arena().clone())
            .on_start(move |_| {
                started.set(started.get() + 1);
                assert!(
                    !winner_failure || started.get() != 1,
                    "native winner body failure"
                );
            })
            .on_update(move |_| updated.set(updated.get() + 1))
            .on_end(move |_| ended.set(ended.get() + 1))
            .build();
        let source = PointerSource::new(
            PointerId::try_from(860_u64).expect("source"),
            PointerKind::Trackpad,
        );
        let packet = |phase| {
            PointerEvent::PanZoom(PanZoomEvent::new(
                source,
                EventTime::from_nanos(0),
                PointerPosition::try_new(Point::ZERO).expect("position"),
                phase,
            ))
        };
        let update = || {
            packet(PanZoomPhase::Update(
                PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
            ))
        };
        lane.enter(|| {
            let owner = actor.clone();
            let winner = handle
                .register_pan_zoom(move |dispatch| {
                    if owner.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                        EventPropagation::Stop
                    } else {
                        EventPropagation::Continue
                    }
                })
                .expect("winner");
            let (retired, called) = (drops.clone(), cleanups.clone());
            let fail_cleanup = Cell::new(cleanup_failure);
            let loser = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let capture = Capture(retired.clone());
                        let called = called.clone();
                        let fail = fail_cleanup.replace(false);
                        assert!(dispatch.on_retirement(move || {
                            let _keep = &capture;
                            called.set(called.get() + 1);
                            assert!(!fail, "native losing cleanup failure");
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("loser");
            let fail_observer = Cell::new(observer_failure);
            let observer = handle
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::PanZoom(event)
                    if matches!(event.phase, PanZoomPhase::Update(_)))
                    {
                        assert!(
                            !fail_observer.replace(false),
                            "native observer first failure"
                        );
                    }
                })
                .expect("raw observer");
            let mut path = HitTestResult::new();
            path.add(
                HitTestEntry::new(RenderId::new(1))
                    .pan_zoom_target(winner)
                    .pointer_target(observer),
            );
            path.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(loser));
            binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| path.clone());
            let result = catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&update(), |_| path.clone());
            }));
            if observer_failure {
                assert_eq!(
                    result.expect_err("observer failure").downcast_ref::<&str>(),
                    Some(&"native observer first failure")
                );
            } else {
                result.expect("healthy native claim");
            }
            assert_eq!(
                (starts.get(), updates.get(), cleanups.get()),
                (1, 1, 1),
                "winning callbacks and losing quiescence remain deliverable"
            );
            assert_eq!(
                drops.get(),
                1,
                "opaque losing captures are destroyed after the earlier observation failure"
            );
            binding.handle_pointer_event(&update(), |_| HitTestResult::new());
            binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
            assert_eq!((updates.get(), ends.get()), (2, 1));
            binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| path.clone());
            binding.handle_pointer_event(&update(), |_| path.clone());
            binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
            assert_eq!(
                (starts.get(), updates.get(), ends.get(), cleanups.get()),
                (2, 3, 2, 2)
            );
            assert_eq!(
                drops.get(),
                2,
                "a fresh healthy claim destroys its capture normally"
            );
        });
    }
}

fn native_cached_start_hit_test_reentry() {
    native_cached_actor_reentry_preserves_new_generation(true, false);
}

fn native_cached_start_observer_reentry() {
    native_cached_actor_reentry_preserves_new_generation(true, true);
}

fn native_cached_update_hit_test_reentry() {
    native_cached_actor_reentry_preserves_new_generation(false, false);
}

fn native_cached_update_observer_reentry() {
    native_cached_actor_reentry_preserves_new_generation(false, true);
}

fn native_cached_actor_reentry_preserves_new_generation(
    repeated_start: bool,
    observer_reentry: bool,
) {
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    for fail in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = Rc::new(GestureBinding::new());
        let path = Rc::new(RefCell::new(HitTestResult::new()));
        let starts = Rc::new(Cell::new(0));
        let updates = Rc::new(Cell::new(0));
        let ends = Rc::new(Cell::new(0));
        let cancelled = Rc::new(Cell::new(0));
        let (started, updated, ended, cancels) = (
            starts.clone(),
            updates.clone(),
            ends.clone(),
            cancelled.clone(),
        );
        let actor = ScaleGestureRecognizer::builder(binding.arena().clone())
            .on_start(move |_| started.set(started.get() + 1))
            .on_update(move |_| updated.set(updated.get() + 1))
            .on_end(move |_| ended.set(ended.get() + 1))
            .on_cancel(move || cancels.set(cancels.get() + 1))
            .build();
        let source = PointerSource::new(
            PointerId::try_from(854_u64).expect("source"),
            PointerKind::Trackpad,
        );
        let packet = move |phase| {
            PointerEvent::PanZoom(PanZoomEvent::new(
                source,
                EventTime::from_nanos(0),
                PointerPosition::try_new(Point::ZERO).expect("position"),
                phase,
            ))
        };
        let update = || {
            packet(PanZoomPhase::Update(
                PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
            ))
        };
        let armed = Rc::new(Cell::new(false));
        lane.enter(|| {
            let owner = actor.clone();
            let native = handle.register_pan_zoom(move |dispatch| {
                if owner.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                    EventPropagation::Stop
                } else { EventPropagation::Continue }
            }).expect("same Scale actor");
            let weak = Rc::downgrade(&binding);
            let fresh = path.clone();
            let once = armed.clone();
            let observer = handle.register_pointer(move |dispatch| {
                if observer_reentry && matches!(dispatch.local, PointerEvent::PanZoom(_))
                    && once.replace(false) {
                    weak.upgrade().expect("binding").handle_pointer_event(
                        &packet(PanZoomPhase::Start), |_| fresh.borrow().clone());
                    assert!(!fail, "cached native observation reentry failure");
                }
            }).expect("raw observer");
            let mut geometry = HitTestResult::new();
            geometry.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(native).pointer_target(observer));
            *path.borrow_mut() = geometry.clone();
            binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| geometry.clone());
            binding.handle_pointer_event(&update(), |_| geometry.clone());
            assert_eq!((starts.get(), updates.get()), (1, 1), "cached consumer established");
            armed.set(true);
            let outer = if repeated_start { packet(PanZoomPhase::Start) } else { update() };
            let result = catch_unwind(AssertUnwindSafe(|| binding.handle_pointer_event(&outer, |_| {
                if !observer_reentry && armed.replace(false) {
                    binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| geometry.clone());
                    assert!(!fail, "cached native observation reentry failure");
                }
                geometry.clone()
            })));
            if fail {
                assert_eq!(result.expect_err("earlier reentry failure").downcast_ref::<&str>(),
                    Some(&"cached native observation reentry failure"));
            } else { result.expect("healthy reentry"); }
            assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (1, 1, 0, 1),
                "obsolete cached Start/Update must not mutate the replacement actor before its first Update");
            binding.handle_pointer_event(&update(), |_| geometry.clone());
            assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (2, 2, 0, 1),
                "new same-source same-time admission remains recognizable after stale outer dispatch");
            binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
            assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (2, 2, 1, 1),
                "replacement terminal owns only its generation");
        });
    }
}

fn native_same_actor_terminal_reentry_preserves_new_generation() {
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };
    for terminal in [PanZoomPhase::End, PanZoomPhase::Cancelled] {
        for recognized in [false, true] {
            for observer_reentry in [false, true] {
                for fail in [false, true] {
                    let lane = InteractionLane::try_new().expect("lane");
                    let handle = lane.dispatch_handle();
                    let binding = Rc::new(GestureBinding::new());
                    let path = Rc::new(RefCell::new(HitTestResult::new()));
                    let starts = Rc::new(Cell::new(0));
                    let updates = Rc::new(Cell::new(0));
                    let ends = Rc::new(Cell::new(0));
                    let cancelled = Rc::new(Cell::new(0));
                    let (started, updated, ended, cancels) = (
                        starts.clone(),
                        updates.clone(),
                        ends.clone(),
                        cancelled.clone(),
                    );
                    let actor = ScaleGestureRecognizer::builder(binding.arena().clone())
                        .on_start(move |_| started.set(started.get() + 1))
                        .on_update(move |_| updated.set(updated.get() + 1))
                        .on_end(move |_| ended.set(ended.get() + 1))
                        .on_cancel(move || cancels.set(cancels.get() + 1))
                        .build();
                    let source = PointerSource::new(
                        PointerId::try_from(850_u64).expect("source"),
                        PointerKind::Trackpad,
                    );
                    let packet = move |phase| {
                        PointerEvent::PanZoom(PanZoomEvent::new(
                            source,
                            EventTime::from_nanos(0),
                            PointerPosition::try_new(Point::ZERO).expect("position"),
                            phase,
                        ))
                    };
                    let update = || {
                        packet(PanZoomPhase::Update(
                            PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
                        ))
                    };
                    let armed = Rc::new(Cell::new(true));
                    lane.enter(|| {
                    let owner = actor.clone();
                    let native = handle.register_pan_zoom(move |dispatch| {
                        if owner.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                            EventPropagation::Stop
                        } else { EventPropagation::Continue }
                    }).expect("same Scale actor");
                    let weak = Rc::downgrade(&binding);
                    let fresh = path.clone();
                    let once = armed.clone();
                    let observer = handle.register_pointer(move |dispatch| {
                        if observer_reentry && matches!(dispatch.local,
                            PointerEvent::PanZoom(event) if event.phase == terminal) && once.replace(false) {
                            weak.upgrade().expect("binding").handle_pointer_event(
                                &packet(PanZoomPhase::Start), |_| fresh.borrow().clone());
                            assert!(!fail, "native terminal reentry failure");
                        }
                    }).expect("raw terminal observer");
                    let mut geometry = HitTestResult::new();
                    geometry.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(native).pointer_target(observer));
                    *path.borrow_mut() = geometry.clone();
                    binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| geometry.clone());
                    if recognized {
                        binding.handle_pointer_event(&update(), |_| geometry.clone());
                    }
                    let result = catch_unwind(AssertUnwindSafe(||
                        binding.handle_pointer_event(&packet(terminal), |_| {
                            if !observer_reentry && armed.replace(false) {
                                binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| geometry.clone());
                                assert!(!fail, "native terminal reentry failure");
                            }
                            geometry.clone()
                        })));
                    if fail {
                        assert_eq!(result.expect_err("reentry failure").downcast_ref::<&str>(),
                            Some(&"native terminal reentry failure"));
                    } else { result.expect("terminal reentry"); }
                    let prior = usize::from(recognized);
                    assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (prior, prior, 0, prior),
                        "new Start retires only the original recognized session");
                    binding.handle_pointer_event(&update(), |_| geometry.clone());
                    assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (prior + 1, prior + 1, 0, prior),
                        "outer old terminal must not consume the newer same-source, same-time actor generation");
                    binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
                    assert_eq!((starts.get(), updates.get(), ends.get(), cancelled.get()), (prior + 1, prior + 1, 1, prior));
                });
                }
            }
        }
    }
}

fn native_close_preserves_retirement_ownership() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_interaction::events::make_down_event_for_id;
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PointerEvent, PointerId, PointerKind, PointerPosition,
            PointerSource,
        },
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    struct Capture {
        drops: Rc<Cell<usize>>,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }
    for (preserving, prior_failure, callback_failure, tail_failure) in [
        (false, false, false, false),
        (false, false, true, false),
        (false, false, true, true),
        (false, true, false, true),
        (true, false, false, true),
    ] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();
        let first_drops = Rc::new(Cell::new(0));
        let tail_drops = Rc::new(Cell::new(0));
        let calls = Rc::new(Cell::new(0));
        lane.enter(|| {
            let (first, tail, called) = (first_drops.clone(), tail_drops.clone(), calls.clone());
            let target = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let first = Capture {
                            drops: first.clone(),
                        };
                        let called = called.clone();
                        assert!(dispatch.on_retirement(move || {
                            let _keep = &first;
                            called.set(called.get() + 1);
                            assert!(!callback_failure, "native close body failure");
                        }));
                        let tail = Capture {
                            drops: tail.clone(),
                        };
                        assert!(dispatch.on_retirement(move || {
                            let _keep = &tail;
                            assert!(!tail_failure, "native close tail failure");
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("staged native target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(target));
            binding.handle_pointer_event(
                &PointerEvent::PanZoom(PanZoomEvent::new(
                    PointerSource::new(
                        PointerId::try_from(840_u64).expect("source"),
                        PointerKind::Trackpad,
                    ),
                    EventTime::from_nanos(0),
                    PointerPosition::try_new(Point::ZERO).expect("position"),
                    PanZoomPhase::Start,
                )),
                |_| path.clone(),
            );
            if prior_failure {
                let tokens = Rc::new(RefCell::new(Vec::new()));
                let held = tokens.clone();
                let pointer = handle
                    .register_pointer(move |dispatch| match dispatch.local {
                        PointerEvent::Down(_) => {
                            held.borrow_mut().push(dispatch.capture().expect("capture"));
                        }
                        PointerEvent::Cancel(_) => panic!("pre-native close failure"),
                        _ => {}
                    })
                    .expect("captured pointer");
                let mut contact_path = HitTestResult::new();
                contact_path.add(hit_entry(pointer));
                binding.handle_pointer_event(
                    &make_down_event_for_id(
                        PointerId::try_from(841_u64).expect("independent contact"),
                        Offset::ZERO,
                        PointerKind::Touch,
                    )
                    .expect("Down"),
                    |_| contact_path.clone(),
                );
                // No input follows release: its deferred loss is first delivered by close.
                tokens.borrow_mut().clear();
            }
            if preserving {
                let original =
                    catch_unwind(|| panic!("original caller failure")).expect_err("caller failed");
                flui_interaction::__runtime::close_gestures(
                    &binding,
                    flui_interaction::__runtime::CloseMode::PreservingFailure,
                );
                assert_eq!(
                    original.downcast_ref::<&str>(),
                    Some(&"original caller failure")
                );
            } else {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    flui_interaction::__runtime::close_gestures(
                        &binding,
                        flui_interaction::__runtime::CloseMode::Ordinary,
                    );
                }));
                if prior_failure || callback_failure {
                    assert_eq!(
                        result.expect_err("close failure").downcast_ref::<&str>(),
                        Some(&if prior_failure {
                            "pre-native close failure"
                        } else {
                            "native close body failure"
                        })
                    );
                } else {
                    result.expect("healthy close");
                }
            }
            assert_eq!(
                (first_drops.get(), tail_drops.get()),
                (1, 1),
                "opaque captures are destroyed once whatever failure the close saw (ADR-0281)"
            );
            if preserving {
                assert_eq!(
                    calls.get(),
                    0,
                    "preserving close does not invoke opaque retirement hooks"
                );
            }
        });
    }
}

fn native_terminal_observation_failure_keeps_owned_delivery() {
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };
    for (body_failure, terminal_failure) in [(false, true), (true, false), (true, true)] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();
        let ends = Rc::new(Cell::new(0));
        let retired = Rc::new(Cell::new(0));
        let ended = ends.clone();
        let fail = Cell::new(terminal_failure);
        let actor = ScaleGestureRecognizer::builder(binding.arena().clone())
            .on_update(|_| {})
            .on_end(move |_| {
                ended.set(ended.get() + 1);
                assert!(!fail.replace(false), "native terminal callback failure");
            })
            .build();
        let source = PointerSource::new(
            PointerId::try_from(830_u64).expect("source"),
            PointerKind::Trackpad,
        );
        let packet = |phase| {
            PointerEvent::PanZoom(PanZoomEvent::new(
                source,
                EventTime::from_nanos(0),
                PointerPosition::try_new(Point::ZERO).expect("position"),
                phase,
            ))
        };
        let update = || {
            packet(PanZoomPhase::Update(
                PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
            ))
        };
        lane.enter(|| {
            let owner = actor.clone();
            let count = retired.clone();
            let target = handle.register_pan_zoom(move |dispatch| {
                if dispatch.local.phase == PanZoomPhase::Start {
                    let count = count.clone();
                    assert!(dispatch.on_retirement(move || count.set(count.get() + 1)));
                }
                if owner.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                    EventPropagation::Stop
                } else { EventPropagation::Continue }
            }).expect("native owner");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(target));
            binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| path.clone());
            binding.handle_pointer_event(&update(), |_| path.clone());
            let result = catch_unwind(AssertUnwindSafe(||
                binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| {
                    assert!(!body_failure, "native terminal hit-test failure");
                    HitTestResult::new()
                })));
            assert_eq!(result.expect_err("terminal failure").downcast_ref::<&str>(), Some(&if body_failure {
                "native terminal hit-test failure"
            } else { "native terminal callback failure" }));
            assert_eq!((ends.get(), retired.get()), (1, 1),
                "fresh observation failure cannot erase the exact cached owner's terminal or cleanup");
            binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| path.clone());
            binding.handle_pointer_event(&update(), |_| path.clone());
            binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
            assert_eq!((ends.get(), retired.get()), (2, 2), "same-source recovery retires its own admission");
        });
    }
}

fn native_staged_owner_cleanup_is_exact() {
    use flui_foundation::geometry::Point;
    use flui_interaction::pointer::EventPropagation;
    use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PointerEvent, PointerId, PointerKind, PointerPosition,
            PointerSource,
        },
    };
    use std::{cell::Cell, rc::Rc};
    for close in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::new();
        let first = Rc::new(Cell::new(0));
        let second = Rc::new(Cell::new(0));
        lane.enter(|| {
            let (a, b) = (first.clone(), second.clone());
            let target = handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let count = if dispatch.local.pointer().id
                            == PointerId::try_from(820_u64).expect("first source")
                        {
                            a.clone()
                        } else {
                            b.clone()
                        };
                        assert!(dispatch.on_retirement(move || count.set(count.get() + 1)));
                    }
                    EventPropagation::Continue
                })
                .expect("staged owner");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(target));
            let packet = |id: u64, phase| {
                PointerEvent::PanZoom(PanZoomEvent::new(
                    PointerSource::new(
                        PointerId::try_from(id).expect("source"),
                        PointerKind::Trackpad,
                    ),
                    EventTime::from_nanos(0),
                    PointerPosition::try_new(Point::ZERO).expect("position"),
                    phase,
                ))
            };
            for id in [820, 821] {
                binding.handle_pointer_event(&packet(id, PanZoomPhase::Start), |_| path.clone());
            }
            binding.handle_pointer_event(&packet(820, PanZoomPhase::Cancelled), |_| {
                HitTestResult::new()
            });
            assert_eq!(
                (first.get(), second.get()),
                (1, 0),
                "unclaimed terminal retires only its exact source"
            );
            if close {
                flui_interaction::__runtime::close_gestures(
                    &binding,
                    flui_interaction::__runtime::CloseMode::Ordinary,
                );
            } else {
                binding.cancel_all_pointer_sequences();
            }
            assert_eq!(
                (first.get(), second.get()),
                (1, 1),
                "owner cleanup retires outstanding dormant admissions"
            );
            binding.cancel_all_pointer_sequences();
            assert_eq!(
                (first.get(), second.get()),
                (1, 1),
                "retirement is not replayed"
            );
        });
    }
}

fn native_staged_generation_survives_geometry_and_reentry() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_interaction::events::{make_down_event_for_id, make_move_event_for_id};
    use flui_interaction::gesture::{PanZoomDisposition, ScaleGestureRecognizer};
    use flui_interaction::pointer::{EventPropagation, PointerDispatch};
    use flui_interaction::{
        binding::GestureBinding, gesture::GestureRecognizer, pointer::HitTestResult,
    };
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    for reenter in [false, true] {
        for fail in [false, true] {
            let lane = InteractionLane::try_new().expect("lane");
            let handle = lane.dispatch_handle();
            let binding = Rc::new(GestureBinding::new());
            let replacement_path = Rc::new(RefCell::new(HitTestResult::new()));
            let source = PointerSource::new(
                PointerId::try_from(800_u64).expect("source"),
                PointerKind::Trackpad,
            );
            let packet = move |phase| {
                PointerEvent::PanZoom(PanZoomEvent::new(
                    source,
                    EventTime::from_nanos(0),
                    PointerPosition::try_new(Point::ZERO).expect("position"),
                    phase,
                ))
            };
            let update = || {
                packet(PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.2, 0.0).expect("scale"),
                ))
            };
            let first_start = Rc::new(Cell::new(true));
            let selected_starts = Rc::new(Cell::new(0));
            let selected_ends = Rc::new(Cell::new(0));
            let (selected_started, selected_ended) =
                (selected_starts.clone(), selected_ends.clone());
            let weak = Rc::downgrade(&binding);
            let fresh_path = replacement_path.clone();
            let first = first_start;
            let selected = ScaleGestureRecognizer::builder(binding.arena().clone())
                .on_start(move |_| {
                    selected_started.set(selected_started.get() + 1);
                    if first.replace(false) {
                        if reenter {
                            weak.upgrade()
                                .expect("binding")
                                .handle_pointer_event(&packet(PanZoomPhase::Start), |_| {
                                    fresh_path.borrow().clone()
                                });
                        }
                        assert!(!fail, "native winner start failure");
                    }
                })
                .on_update(|_| {})
                .on_end(move |_| selected_ended.set(selected_ended.get() + 1))
                .build();
            let starts = Rc::new(Cell::new(0));
            let ends = Rc::new(Cell::new(0));
            let (started, ended) = (starts.clone(), ends.clone());
            let staged = ScaleGestureRecognizer::builder(binding.arena().clone())
                .on_start(move |_| started.set(started.get() + 1))
                .on_end(move |_| ended.set(ended.get() + 1))
                .build();
            lane.enter(|| {
                let actor = selected.clone();
                let leaf = handle.register_pan_zoom(move |dispatch| {
                    if actor.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                        EventPropagation::Stop
                    } else { EventPropagation::Continue }
                }).expect("leaf target");
                let actor = staged.clone();
                let ancestor = handle.register_pan_zoom(move |dispatch| {
                    if actor.handle_pan_zoom(dispatch) == PanZoomDisposition::Handled {
                        EventPropagation::Stop
                    } else { EventPropagation::Continue }
                }).expect("staged target");
                let mut start_path = HitTestResult::new();
                start_path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(leaf.clone()));
                start_path
                    .add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(ancestor.clone()));
                let mut only_leaf = HitTestResult::new();
                only_leaf.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(leaf));
                let mut only_ancestor = HitTestResult::new();
                only_ancestor.add(HitTestEntry::new(RenderId::new(2)).pan_zoom_target(ancestor));
                *replacement_path.borrow_mut() = only_ancestor.clone();
                binding.handle_pointer_event(&packet(PanZoomPhase::Start), |_| start_path.clone());
                let result = catch_unwind(AssertUnwindSafe(||
                    binding.handle_pointer_event(&update(), |_| only_leaf.clone())));
                if fail {
                    assert_eq!(result.expect_err("callback failure").downcast_ref::<&str>(),
                        Some(&"native winner start failure"));
                } else { result.expect("healthy recognized update"); }
                if reenter {
                    binding.handle_pointer_event(&update(), |_| only_ancestor.clone());
                    assert_eq!((selected_starts.get(), selected_ends.get()), (2, 0),
                        "old tickets must not clear the new same-source, same-time native Start");
                }
                binding.handle_pointer_event(&packet(PanZoomPhase::End), |_| HitTestResult::new());
                assert_eq!(selected_ends.get(), 1, "winner terminal survives geometry changes");
                assert_eq!((starts.get(), ends.get()), (0, 0),
                    "repeated Start preserves the committed winner rather than handing it to fresh geometry");

                let previous = starts.get();
                for (id, x) in [(801_u64, 0.0), (802, 100.0)] {
                    let pointer = PointerId::try_from(id).expect("touch");
                    let down = make_down_event_for_id(pointer, Offset::new(x, 0.0), PointerKind::Touch).expect("Down");
                    staged.add_pointer(PointerDispatch::at_root(&down));
                    binding.arena().close(pointer);
                }
                binding.arena().drain_deferred_resolutions();
                let motion = make_move_event_for_id(PointerId::try_from(802_u64).expect("touch"),
                    Offset::new(200.0, 0.0), PointerKind::Touch).expect("Move");
                staged.handle_event(PointerDispatch::at_root(&motion));
                assert_eq!(starts.get(), previous + 1,
                    "the Start-geometry loser accepts touch after the winner finishes, even after callback panic");
                staged.cancel();
            });
        }
    }
}

fn assert_signal_lease(case: ScrollLeaseCase, native: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, make_scroll_event};
    use flui_interaction::{
        binding::GestureBinding,
        pointer::{EventPropagation, HitTestResult},
    };
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerId, PointerKind, PointerPosition,
            PointerSource, ScrollPhase,
        },
    };
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    let packet = move |phase| {
        if native {
            let native_phase = match phase {
                ScrollPhase::Began => PanZoomPhase::Start,
                ScrollPhase::Changed => PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.2, 0.0).expect("finite native transform"),
                ),
                ScrollPhase::Ended => PanZoomPhase::End,
                _ => unreachable!("fixture phase"),
            };
            return PointerEvent::PanZoom(PanZoomEvent::new(
                PointerSource::new(
                    PointerId::try_from(1_u64).expect("pointer"),
                    PointerKind::Trackpad,
                ),
                EventTime::from_nanos(0),
                PointerPosition::try_new(flui_foundation::geometry::Point::ZERO).expect("position"),
                native_phase,
            ));
        }
        let PointerEvent::Scroll(mut scroll) =
            make_scroll_event(Offset::ZERO, Offset::new(0.0, 10.0)).expect("finite wheel")
        else {
            unreachable!()
        };
        scroll.phase = Some(phase);
        if phase == ScrollPhase::Changed {
            if case == ScrollLeaseCase::KindMetadata {
                scroll.pointer.kind = PointerKind::Pen {
                    tool: flui_platform::input::pointer::PenTool::Eraser,
                };
            }
            if case == ScrollLeaseCase::RoleMetadata {
                scroll.pointer.role = flui_platform::input::pointer::PointerRole::Primary;
            }
        }
        PointerEvent::Scroll(scroll)
    };
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = Rc::new(GestureBinding::new());
    let selected_calls = Rc::new(Cell::new(0));
    let fresh_calls = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(0));
    let failing = Rc::new(Cell::new(false));
    #[derive(Clone)]
    enum Target {
        Wheel(flui_interaction::pointer::ScrollTarget),
        Native(flui_interaction::pointer::PanZoomTarget),
    }
    let entry = |id, target| match target {
        Target::Wheel(target) => HitTestEntry::new(RenderId::new(id)).scroll_target(target),
        Target::Native(target) => HitTestEntry::new(RenderId::new(id)).pan_zoom_target(target),
    };
    lane.enter(|| {
        let calls = Rc::clone(&fresh_calls);
        let claim = move || {
            calls.set(calls.get() + 1);
            EventPropagation::Stop
        };
        let fresh = if native {
            Target::Native(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("fresh target"),
            )
        } else {
            Target::Wheel(
                handle
                    .register_scroll(move |_| claim())
                    .expect("fresh target"),
            )
        };
        let mut fresh_path = HitTestResult::new();
        fresh_path.add(entry(2, fresh));
        let weak = Rc::downgrade(&binding);
        let replacement = fresh_path.clone();
        let count = Rc::clone(&observed);
        let fail = Rc::clone(&failing);
        let observer = handle
            .register_pointer(move |dispatch| {
                let terminal = match dispatch.local {
                    PointerEvent::Scroll(scroll) => scroll.phase == Some(ScrollPhase::Ended),
                    PointerEvent::PanZoom(event) => event.phase == PanZoomPhase::End,
                    _ => return,
                };
                count.set(count.get() + 1);
                if case == ScrollLeaseCase::TerminalReentry && terminal {
                    weak.upgrade()
                        .expect("binding")
                        .handle_pointer_event(&packet(ScrollPhase::Began), |_| replacement.clone());
                }
                assert!(
                    !(case == ScrollLeaseCase::Competing && fail.get()),
                    "fresh scroll observer first failure"
                );
            })
            .expect("fresh observer");
        fresh_path.add(hit_entry(observer));
        let calls = Rc::clone(&selected_calls);
        let fail = Rc::clone(&failing);
        let weak = Rc::downgrade(&binding);
        let replacement = fresh_path.clone();
        let claim = move || {
            calls.set(calls.get() + 1);
            if case == ScrollLeaseCase::ClaimReentry && calls.get() == 1 {
                weak.upgrade()
                    .expect("binding")
                    .handle_pointer_event(&packet(ScrollPhase::Began), |_| replacement.clone());
            }
            assert!(!fail.get(), "selected scroll consumer failure");
            EventPropagation::Stop
        };
        let selected = if native {
            Target::Native(
                handle
                    .register_pan_zoom(move |_| claim())
                    .expect("selected target"),
            )
        } else {
            Target::Wheel(
                handle
                    .register_scroll(move |_| claim())
                    .expect("selected target"),
            )
        };
        let mut selected_path = HitTestResult::new();
        selected_path.add(entry(1, selected.clone()));
        binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| selected_path.clone());
        match case {
            ScrollLeaseCase::Failure | ScrollLeaseCase::Competing => {
                failing.set(true);
                let payload = catch_unwind(AssertUnwindSafe(|| {
                    binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| {
                        fresh_path.clone()
                    });
                }))
                .expect_err("selected consumer must still run off its fresh hit path");
                assert_eq!(
                    flui_foundation::panic::payload_text(&*payload),
                    Some(if case == ScrollLeaseCase::Competing {
                        "fresh scroll observer first failure"
                    } else {
                        "selected scroll consumer failure"
                    })
                );
                failing.set(false);
                binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    3,
                    "selected consumer recovers after containment"
                );
                assert_eq!(fresh_calls.get(), 0, "later path cannot steal the sequence");
                assert_eq!(observed.get(), 2, "raw observers follow each fresh path");
            }
            ScrollLeaseCase::Retired => {
                match selected {
                    Target::Wheel(target) => handle.unregister_scroll(target),
                    Target::Native(target) => handle.unregister_pan_zoom(target),
                }
                .expect("retire selected target");
                binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
                assert_eq!(
                    fresh_calls.get(),
                    0,
                    "retirement does not hand this gesture to an ancestor"
                );
                binding.handle_pointer_event(&packet(ScrollPhase::Ended), |_| fresh_path.clone());
                binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| fresh_path.clone());
                assert_eq!(
                    fresh_calls.get(),
                    1,
                    "the next gesture can select a healthy target"
                );
            }
            ScrollLeaseCase::TerminalReentry => {
                binding.handle_pointer_event(&packet(ScrollPhase::Ended), |_| fresh_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    2,
                    "the admitted old consumer receives terminal before the next packet"
                );
                assert_eq!(
                    fresh_calls.get(),
                    1,
                    "the replacement receives only its reentrant Begin"
                );
                binding
                    .handle_pointer_event(&packet(ScrollPhase::Changed), |_| selected_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    2,
                    "terminal reaches old consumer once"
                );
                assert_eq!(
                    fresh_calls.get(),
                    2,
                    "reentrant begin survives old terminal delivery"
                );
            }
            ScrollLeaseCase::ClaimReentry => {
                binding
                    .handle_pointer_event(&packet(ScrollPhase::Changed), |_| selected_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    1,
                    "old Stop cannot overwrite a replacement begin"
                );
                assert_eq!(
                    fresh_calls.get(),
                    2,
                    "replacement consumer remains selected"
                );
            }
            ScrollLeaseCase::FocusLoss => {
                binding.cancel_active_pointers();
                binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
                assert_eq!(
                    fresh_calls.get(),
                    1,
                    "focus loss releases scroll without a Down contact"
                );
            }
            ScrollLeaseCase::KindMetadata | ScrollLeaseCase::RoleMetadata => {
                binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    2,
                    "tool and role metadata do not replace source identity"
                );
                assert_eq!(fresh_calls.get(), 0, "metadata update cannot steal a lease");
            }
            ScrollLeaseCase::RepeatedStart => {
                binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| fresh_path.clone());
                binding.handle_pointer_event(&packet(ScrollPhase::Changed), |_| fresh_path.clone());
                assert_eq!(
                    selected_calls.get(),
                    3,
                    "replacement cumulative session stays with its admitted consumer"
                );
                assert_eq!(
                    fresh_calls.get(),
                    0,
                    "repeated Start cannot transfer ownership mid-stream"
                );
                binding.handle_pointer_event(&packet(ScrollPhase::Ended), |_| fresh_path.clone());
                binding.handle_pointer_event(&packet(ScrollPhase::Began), |_| fresh_path.clone());
                assert_eq!(
                    fresh_calls.get(),
                    1,
                    "fresh source after terminal can choose a new consumer"
                );
            }
        }
    });
}
fn wheel_first_failure_survives_claim_failure() {
    assert_signal_claim_delivery(SignalRoute::Wheel, true);
}
fn pinch_listener_failure_keeps_claim_delivery() {
    assert_signal_claim_delivery(SignalRoute::Pinch, false);
}
fn pinch_first_failure_survives_claim_failure() {
    assert_signal_claim_delivery(SignalRoute::Pinch, true);
}
fn captured_pinch_listener_failure_keeps_claim_delivery() {
    assert_signal_claim_delivery(SignalRoute::CapturedPinch, false);
}
fn captured_pinch_first_failure_survives_claim_failure() {
    assert_signal_claim_delivery(SignalRoute::CapturedPinch, true);
}

assert_not_impl_any!(InteractionLane: Send, Sync);
// Hit-test metadata and lane tickets are owner-local, so the entries and paths that carry them are too.
assert_not_impl_any!(HitMetadata: Send, Sync);
assert_not_impl_any!(HitTestEntry: Send, Sync);
assert_not_impl_any!(flui_interaction::pointer::HitTestResult: Send, Sync);
assert_impl_all!(InteractionDispatchHandle: Clone);
// Every capability and ticket that resolves a lane holds it by `Weak`: none of
// them can leave the owner thread, so no thread-local or run-time thread check
// stands behind them.
assert_not_impl_any!(InteractionDispatchHandle: Send, Sync);
assert_not_impl_any!(flui_interaction::pointer::PressProbe: Send, Sync);
assert_impl_all!(PointerTarget: Clone);
assert_not_impl_any!(PointerTarget: Send, Sync);
assert_impl_all!(MouseRegionTarget: Clone);
assert_not_impl_any!(MouseRegionTarget: Send, Sync);
assert_impl_all!(ResolvedRouteToken: Clone);
assert_not_impl_any!(ResolvedRouteToken: Send, Sync);

// Lane capability matrix: least-privilege handle and ui_runtime recreation.
#[test]
fn lane_capability_matrix() {
    let cases: &[(&str, fn())] = &[
        (
            "activation_restores_exact_owner",
            super::lane_retirement::activation_restores_exact_owner,
        ),
        (
            "lane_mints_an_owner_local_least_privilege_handle",
            lane_mints_an_owner_local_least_privilege_handle,
        ),
        (
            "ui_runtime_recreation_rejects_every_old_capability",
            ui_runtime_recreation_rejects_every_old_capability,
        ),
    ];
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            eprintln!("matrix case `{name}` failed");
            std::panic::resume_unwind(payload);
        }
    }
}

fn lane_mints_an_owner_local_least_privilege_handle() {
    let lane = InteractionLane::try_new().expect("lane identity should be available");
    let handle = lane.dispatch_handle();
    assert_eq!(format!("{handle:?}"), "InteractionDispatchHandle { .. }");
}

fn ui_runtime_recreation_rejects_every_old_capability() {
    let old_lane = InteractionLane::try_new().expect("old lane");
    let old_handle = old_lane.dispatch_handle();
    let (old_target, old_route) = old_lane.enter(|| {
        let target = old_handle.register_pointer(|_| {}).expect("old target");
        let route = old_handle
            .resolve_pointer_route(&[hit_entry(target.clone())])
            .expect("old route")
            .token();
        (target, route)
    });
    drop(old_lane);

    assert_eq!(
        old_handle.register_pointer(|_| {}),
        Err(InteractionDispatchError::OwnerGone)
    );

    let replacement_lane = InteractionLane::try_new().expect("replacement lane");
    let replacement_handle = replacement_lane.dispatch_handle();
    replacement_lane.enter(|| {
        assert_eq!(
            replacement_handle.unregister_pointer(old_target),
            Err(InteractionDispatchError::WrongRuntime)
        );
        assert_eq!(
            replacement_handle.release_route(old_route),
            Err(InteractionDispatchError::WrongRuntime)
        );
    });
}

// ---------------------------------------------------------------------------
// Fresh hit test — the capability a drag needs to discover targets it has moved
// over, which a replayed pointer-down route can never see.
//
// The handle pairs a ui_runtime ticket with ONE presentation's probe: identity is
// ui_runtime-wide, the tree is not, and a ui_runtime may host several presentations each
// with its own render tree.
// ---------------------------------------------------------------------------

#[test]
fn pointer_route_retirement_reenters_and_preserves_the_next_contact() {
    let cases: &[(&str, fn())] = &[
        ("capture_reentry", pointer_route_capture_reentry),
        (
            "capture_panic_after_reentry",
            pointer_route_capture_panic_after_reentry,
        ),
    ];
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            flui_foundation::panic::discard_payload(payload);
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "failed retirement rows: {failures:?}");
}

fn pointer_route_capture_reentry() {
    assert_pointer_route_retirement(false);
}

fn pointer_route_capture_panic_after_reentry() {
    assert_pointer_route_retirement(true);
}

fn assert_pointer_route_retirement(panic_after_reentry: bool) {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::{Rc, Weak};

    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};

    struct RetireRoute {
        binding: Weak<GestureBinding>,
        deliveries: Rc<Cell<usize>>,
        retired: Rc<Cell<bool>>,
        panic_after_reentry: bool,
    }

    impl Drop for RetireRoute {
        fn drop(&mut self) {
            let binding = self.binding.upgrade().expect("binding outlives removal");
            let router = binding.pointer_router();
            assert!(
                !router.has_routes(PointerId::new(core::num::NonZeroU64::MIN)),
                "the retired route must already be absent during destruction"
            );
            // Removing an already-absent ID must also be reentrant.
            router.remove_all_routes(PointerId::new(core::num::NonZeroU64::MIN));
            let deliveries = Rc::clone(&self.deliveries);
            router.add_route(
                PointerId::new(core::num::NonZeroU64::MIN),
                Rc::new(move |_| deliveries.set(deliveries.get() + 1)),
            );
            self.retired.set(true);
            assert!(!self.panic_after_reentry, "retired route capture panic");
        }
    }

    let binding = Rc::new(GestureBinding::new());
    let deliveries = Rc::new(Cell::new(0));
    let retired = Rc::new(Cell::new(false));
    let retire = RetireRoute {
        binding: Rc::downgrade(&binding),
        deliveries: Rc::clone(&deliveries),
        retired: Rc::clone(&retired),
        panic_after_reentry,
    };
    binding.pointer_router().add_route(
        PointerId::new(core::num::NonZeroU64::MIN),
        Rc::new(move |_| {
            let _keep_capture_alive = &retire;
            panic!("a retired route must not receive the next contact");
        }),
    );

    let removal = catch_unwind(AssertUnwindSafe(|| {
        binding
            .pointer_router()
            .remove_all_routes(PointerId::new(core::num::NonZeroU64::MIN));
    }));
    if panic_after_reentry {
        let payload = removal.expect_err("capture panic must propagate");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"retired route capture panic")
        );
    } else {
        removal.expect("capture reentry must not borrow an occupied registry");
    }
    assert!(
        retired.get(),
        "capture must finish its reentrant replacement"
    );

    // Deliver a real new contact through the production binding, rather than
    // checking only registry counters or calling the replacement directly.
    binding.handle_pointer_event(
        &make_down_event(Offset::ZERO, PointerKind::Touch).expect("finite input"),
        |_| HitTestResult::new(),
    );
    binding.handle_pointer_event(
        &make_up_event(Offset::ZERO, PointerKind::Touch).expect("finite input"),
        |_| HitTestResult::new(),
    );
    assert_eq!(deliveries.get(), 2);
    binding
        .pointer_router()
        .remove_all_routes(PointerId::new(core::num::NonZeroU64::MIN));
}

#[derive(Clone, Copy, Debug)]
enum RouterCleanup {
    Pointer,
    Global,
    All,
}

impl RouterCleanup {
    fn remove(self, router: &flui_interaction::pointer::PointerRouter) {
        match self {
            Self::Pointer => router.remove_all_routes(flui_interaction::ids::PointerId::new(
                core::num::NonZeroU64::MIN,
            )),
            Self::Global => router.clear_global_handlers(),
            Self::All => router.clear(),
        }
    }
}

#[test]
fn pointer_router_competing_retirement_preserves_first_failure_and_recovery() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const SELECTED: &str = "FLUI_POINTER_ROUTER_RETIREMENT_CASE";
    let cases = [
        ("pointer_one", RouterCleanup::Pointer, false),
        ("pointer_two", RouterCleanup::Pointer, true),
        ("global_one", RouterCleanup::Global, false),
        ("global_two", RouterCleanup::Global, true),
        ("all_one", RouterCleanup::All, false),
        ("all_two", RouterCleanup::All, true),
    ];
    if let Ok(selected) = std::env::var(SELECTED) {
        if selected == "saved_route_entries" {
            assert_saved_route_entry_retirement();
            return;
        }
        if let Some(competing) = match selected.as_str() {
            "owner_one" => Some(false),
            "owner_two" => Some(true),
            _ => None,
        } {
            assert_router_owner_retirement(competing);
            return;
        }
        let &(_, cleanup, competing) = cases
            .iter()
            .find(|(name, _, _)| *name == selected)
            .expect("known router retirement child case");
        assert_router_retirement_recovery(cleanup, competing);
        return;
    }

    let mut failures = Vec::new();
    for name in cases.iter().map(|(name, _, _)| *name).chain([
        "owner_one",
        "owner_two",
        "saved_route_entries",
    ]) {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "interaction_lane::pointer_router_competing_retirement_preserves_first_failure_and_recovery",
                "--nocapture",
            ])
            .env(SELECTED, name)
            .env("RUST_BACKTRACE", "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("router retirement child");
        let mut stdout = child.stdout.take().expect("child stdout");
        let mut stderr = child.stderr.take().expect("child stderr");
        let stdout_reader = std::thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).expect("read child stdout");
            text
        });
        let stderr_reader = std::thread::spawn(move || {
            let mut text = String::new();
            stderr.read_to_string(&mut text).expect("read child stderr");
            text
        });
        let started = Instant::now();
        while child.try_wait().expect("child status").is_none() {
            if started.elapsed() > Duration::from_secs(10) {
                child.kill().expect("kill deadlocked retirement child");
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().expect("child exit");
        let stdout = stdout_reader.join().expect("stdout reader");
        let stderr = stderr_reader.join().expect("stderr reader");
        if !status.success() || !stdout.contains("1 passed; 0 failed") {
            failures.push(format!("{name}: {status}\n{stdout}\n{stderr}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn assert_router_retirement_recovery(cleanup: RouterCleanup, competing: bool) {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::{Rc, Weak};

    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
    use flui_interaction::{binding::GestureBinding, ids::PointerId, pointer::HitTestResult};

    struct RetireCapture {
        binding: Weak<GestureBinding>,
        drops: Rc<Cell<usize>>,
        deliveries: Rc<Cell<usize>>,
        message: &'static str,
    }
    impl Drop for RetireCapture {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            let binding = self.binding.upgrade().expect("live binding");
            let deliveries = Rc::clone(&self.deliveries);
            binding.pointer_router().add_route(
                PointerId::new(core::num::NonZeroU64::MIN),
                Rc::new(move |_| deliveries.set(deliveries.get() + 1)),
            );
            std::panic::panic_any(self.message);
        }
    }
    let binding = Rc::new(GestureBinding::new());
    let deliveries = Rc::new(Cell::new(0));
    let first_drops = Rc::new(Cell::new(0));
    let second_drops = Rc::new(Cell::new(0));
    for (index, (drops, message)) in [
        (&first_drops, "first route capture failure"),
        (&second_drops, "second route capture failure"),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 1 && !competing {
            break;
        }
        let capture = RetireCapture {
            binding: Rc::downgrade(&binding),
            drops: Rc::clone(drops),
            deliveries: Rc::clone(&deliveries),
            message,
        };
        let handler: flui_interaction::pointer::PointerRouteHandler = Rc::new(move |_| {
            let _keep_capture_alive = &capture;
            panic!("retired callback must not receive the next contact");
        });
        if matches!(cleanup, RouterCleanup::Global)
            || (matches!(cleanup, RouterCleanup::All) && index == 1)
        {
            binding.pointer_router().add_global_handler(handler);
        } else {
            binding
                .pointer_router()
                .add_route(PointerId::new(core::num::NonZeroU64::MIN), handler);
        }
    }

    // A handler the test still owns sits in the retired tail: dropping the
    // router's clone runs no user code, so retirement must release it.
    let shared: flui_interaction::pointer::PointerRouteHandler = Rc::new(|_| {});
    if matches!(cleanup, RouterCleanup::Pointer) {
        binding.pointer_router().add_route(
            PointerId::new(core::num::NonZeroU64::MIN),
            Rc::clone(&shared),
        );
    } else {
        binding
            .pointer_router()
            .add_global_handler(Rc::clone(&shared));
    }

    let removal = catch_unwind(AssertUnwindSafe(|| {
        cleanup.remove(binding.pointer_router());
    }));
    let payload = removal.expect_err("the first failure must propagate");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"first route capture failure")
    );
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(first_drops.get(), 1);
    assert_eq!(
        second_drops.get(),
        usize::from(competing),
        "the tail after the first failure is destroyed"
    );
    assert_eq!(
        Rc::strong_count(&shared),
        1,
        "a clone another owner still holds is released, not leaked"
    );

    binding.handle_pointer_event(
        &make_down_event(Offset::ZERO, PointerKind::Touch).expect("finite input"),
        |_| HitTestResult::new(),
    );
    binding.handle_pointer_event(
        &make_up_event(Offset::ZERO, PointerKind::Touch).expect("finite input"),
        |_| HitTestResult::new(),
    );
    // Each destroyed capture registered one healthy route before failing.
    assert_eq!(
        deliveries.get(),
        2 * (1 + usize::from(competing)),
        "next contact reaches only the healthy routes"
    );
    binding.pointer_router().clear();
}

fn assert_router_owner_retirement(competing: bool) {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::{Rc, Weak};

    use flui_interaction::{ids::PointerId, pointer::PointerRouter};

    struct OwnerCapture {
        owner: Weak<PointerRouter>,
        drops: Rc<Cell<usize>>,
        missing_owner: Rc<Cell<bool>>,
        message: &'static str,
    }
    impl Drop for OwnerCapture {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            // Last-owner teardown has no live public handle to reenter. The
            // weak identity must refuse resurrection rather than name a new owner.
            self.missing_owner.set(self.owner.upgrade().is_none());
            std::panic::panic_any(self.message);
        }
    }

    let owner = Rc::new(PointerRouter::new());
    let weak_owner = Rc::downgrade(&owner);
    let first_drops = Rc::new(Cell::new(0));
    let second_drops = Rc::new(Cell::new(0));
    let missing_owner = Rc::new(Cell::new(false));
    for (index, (drops, message)) in [
        (&first_drops, "first owner capture failure"),
        (&second_drops, "second owner capture failure"),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 1 && !competing {
            break;
        }
        let capture = OwnerCapture {
            owner: Rc::downgrade(&owner),
            drops: Rc::clone(drops),
            missing_owner: Rc::clone(&missing_owner),
            message,
        };
        let handler: flui_interaction::pointer::PointerRouteHandler = Rc::new(move |_| {
            let _keep_capture_alive = &capture;
        });
        if index == 0 {
            owner.add_route(PointerId::new(core::num::NonZeroU64::MIN), handler);
        } else {
            owner.add_global_handler(handler);
        }
    }
    let retirement = catch_unwind(AssertUnwindSafe(move || drop(owner)));
    let payload = retirement.expect_err("original owner failure must propagate");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"first owner capture failure")
    );
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(first_drops.get(), 1);
    assert_eq!(
        second_drops.get(),
        usize::from(competing),
        "the owner retirement tail is destroyed"
    );
    assert!(missing_owner.get());
    assert!(
        weak_owner.upgrade().is_none(),
        "retired owner cannot resurrect"
    );
}

/// A saved route that holds the last owner of two targets' captures: when the
/// first capture's destructor fails, the second is still destroyed under
/// containment, the first failure propagates, and the lane serves the next
/// route (ADR-0281 §3).
fn assert_saved_route_entry_retirement() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event};
    use flui_interaction::pointer::HitTestResult;

    struct FailingCapture {
        drops: Arc<AtomicUsize>,
        message: &'static str,
    }
    impl Drop for FailingCapture {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
            std::panic::panic_any(self.message);
        }
    }

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let drops = Arc::new(AtomicUsize::new(0));
    lane.enter(|| {
        let mut result = HitTestResult::new();
        let mut targets = Vec::new();
        for message in [
            "first route capture failure",
            "second route capture failure",
        ] {
            let capture = FailingCapture {
                drops: Arc::clone(&drops),
                message,
            };
            let target = handle
                .register_pointer(move |_| {
                    let _keep_capture_alive = &capture;
                })
                .expect("target");
            result.add(hit_entry(target.clone()));
            targets.push(target);
        }
        let token = handle
            .resolve_pointer_route(result.path())
            .expect("route")
            .token();
        for target in targets {
            handle.unregister_pointer(target).expect("unregister");
        }
        let failure = catch_unwind(AssertUnwindSafe(|| handle.release_route(token)))
            .expect_err("the first capture failure propagates");
        assert_eq!(
            failure.downcast_ref::<&str>(),
            Some(&"first route capture failure")
        );
        flui_foundation::panic::discard_payload(failure);
        assert_eq!(drops.load(Ordering::Relaxed), 2, "both are destroyed");

        let delivered = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = std::rc::Rc::clone(&delivered);
        let next = handle
            .register_pointer(move |_| counter.set(counter.get() + 1))
            .expect("next target");
        let token = handle
            .resolve_pointer_route(&[hit_entry(next.clone())])
            .expect("next route")
            .token();
        let event = make_down_event(Offset::ZERO, PointerKind::Touch).expect("finite input");
        assert!(
            handle
                .invoke_pointer_route(token.clone(), &event)
                .expect("dispatch")
                .held()
                .is_none()
        );
        assert_eq!(delivered.get(), 1, "the lane serves the next route");
        handle.release_route(token).expect("release");
        handle.unregister_pointer(next).expect("unregister next");
    });
}

struct DragRetirementProbe(Box<dyn Fn()>);

impl Drop for DragRetirementProbe {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[test]
fn drag_callback_ownership_and_retirement() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const SELECTED: &str = "FLUI_DRAG_CALLBACK_RETIREMENT_CASE";
    let cases: &[(&str, fn())] = &[
        ("dispose reentry", drag_dispose_capture_reentry),
        (
            "all replacement slots",
            drag_callback_replacements_commit_before_retirement,
        ),
        ("closed admission", drag_dispose_closes_callback_admission),
        (
            "two dispose failures",
            drag_dispose_preserves_first_capture_failure,
        ),
        (
            "previous caller failure",
            drag_caller_keeps_previously_caught_failure,
        ),
        (
            "healthy shared owner",
            drag_callbacks_live_until_the_final_shared_owner,
        ),
        (
            "two owner failures",
            drag_final_callback_owner_preserves_first_failure,
        ),
        (
            "callback self dispose",
            drag_callback_can_dispose_its_own_recognizer,
        ),
        (
            "callback body and capture",
            drag_callback_body_failure_destroys_its_capture_with_the_owner,
        ),
        (
            "rejection diagnostic failure",
            drag_disposal_commits_tracking_before_rejection_diagnostics,
        ),
        (
            "stop diagnostic failure",
            drag_completion_commits_tracking_before_stop_diagnostics,
        ),
        (
            "stop sweep reentry",
            stop_tracking_preserves_reentrant_contact_after_sweep,
        ),
        (
            "stop sweep reentry failure",
            stop_tracking_preserves_reentrant_contact_after_sweep_failure,
        ),
        (
            "stop sweep accepts drag",
            stop_tracking_pointer_sweep_accepts_the_unmoved_drag_without_starting_it,
        ),
    ];
    if let Ok(selected) = std::env::var(SELECTED) {
        cases
            .iter()
            .find(|(name, _)| *name == selected)
            .expect("known drag retirement case")
            .1();
        return;
    }
    let mut failures = Vec::new();
    for &(name, _) in cases {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "interaction_lane::drag_callback_ownership_and_retirement",
                "--nocapture",
            ])
            .env(SELECTED, name)
            .env("RUST_BACKTRACE", "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("drag retirement child");
        let mut stdout = child.stdout.take().expect("child stdout");
        let mut stderr = child.stderr.take().expect("child stderr");
        let stdout_reader = std::thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).expect("child stdout");
            text
        });
        let stderr_reader = std::thread::spawn(move || {
            let mut text = String::new();
            stderr.read_to_string(&mut text).expect("child stderr");
            text
        });
        let started = Instant::now();
        while child.try_wait().expect("child status").is_none() {
            if started.elapsed() > Duration::from_secs(10) {
                child.kill().expect("kill deadlocked drag retirement child");
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().expect("child exit");
        let stdout = stdout_reader.join().expect("stdout reader");
        let stderr = stderr_reader.join().expect("stderr reader");
        if !status.success() || !stdout.contains("1 passed; 0 failed") {
            failures.push(format!("{name}: {status}\n{stdout}\n{stderr}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn fresh_drag_completes_after_retirement() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_move_event, make_up_event};
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::pointer::PointerDispatch;
    use flui_interaction::{
        gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer},
        ids::PointerId,
    };
    use std::{cell::Cell, rc::Rc};

    let arena = GestureArena::new();
    let started = Rc::new(Cell::new(0));
    let ended = Rc::new(Cell::new(0));
    let observed_start = started.clone();
    let observed_end = ended.clone();
    let recognizer = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
        .on_start(move |_| observed_start.set(observed_start.get() + 1))
        .on_end(move |_| observed_end.set(observed_end.get() + 1))
        .build();
    let down = flui_interaction::events::make_down_event(Offset::ZERO, PointerKind::Touch)
        .expect("finite input");
    recognizer.add_pointer(PointerDispatch::at_root(&down));
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    arena.drain_deferred_resolutions();
    let movement =
        make_move_event(Offset::new(30.0, 0.0), PointerKind::Touch).expect("finite input");
    recognizer.handle_event(PointerDispatch::at_root(&movement));
    let release = make_up_event(Offset::new(30.0, 0.0), PointerKind::Touch).expect("finite input");
    recognizer.handle_event(PointerDispatch::at_root(&release));
    assert_eq!((started.get(), ended.get()), (1, 1));
    assert_eq!(
        recognizer.cancel(),
        flui_interaction::gesture::CancelOutcome::Idle
    );
}

fn drag_dispose_capture_reentry() {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer};
    use std::{
        cell::{Cell, RefCell},
        rc::{Rc, Weak},
    };

    let owner = Rc::new(RefCell::new(Weak::<DragGestureRecognizer>::new()));
    let weak = owner.clone();
    struct Rival(Rc<Cell<usize>>);
    impl flui_interaction::gesture::GestureArenaMember for Rival {
        fn accept_gesture(&self, _: flui_interaction::gesture::GestureContest) {
            self.0.set(self.0.get() + 1);
        }
        fn reject_gesture(&self, _: flui_interaction::gesture::GestureContest) {
            panic!("retiring owner must not reject its rival");
        }
    }
    let arena = GestureArena::new();
    let reentrant_arena = arena.clone();
    let accepts = Rc::new(Cell::new(0));
    let rival = Rc::new(Rival(accepts.clone()));
    let retired = Rc::new(Cell::new(false));
    let observed = retired.clone();
    let probe = DragRetirementProbe(Box::new(move || {
        assert!(
            weak.borrow().upgrade().is_none(),
            "final owner is already unavailable to reentry"
        );
        assert_eq!(
            reentrant_arena.drain_deferred_resolutions(),
            1,
            "capture retirement may reenter the exact owner arena"
        );
        assert!(reentrant_arena.is_empty());
        observed.set(true);
    }));
    let recognizer = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
        .on_down(move |_| {
            let _capture = &probe;
        })
        .build();
    *owner.borrow_mut() = Rc::downgrade(&recognizer);
    let down = flui_interaction::events::make_down_event(
        flui_foundation::geometry::Offset::ZERO,
        flui_interaction::events::PointerKind::Touch,
    )
    .expect("finite input");
    recognizer.add_pointer(flui_interaction::pointer::PointerDispatch::at_root(&down));
    arena.add(
        flui_interaction::ids::PointerId::new(core::num::NonZeroU64::MIN),
        &rival,
    );
    arena.close(flui_interaction::ids::PointerId::new(
        core::num::NonZeroU64::MIN,
    ));
    drop(recognizer);
    assert!(retired.get());
    assert_eq!(
        accepts.get(),
        1,
        "reentrant retirement delivers the accepted rival once"
    );
    fresh_drag_completes_after_retirement();
}

fn drag_callback_replacements_commit_before_retirement() {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer};
    use std::{cell::Cell, rc::Rc};

    for slot in 0..5 {
        let recognizer =
            DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal).build();
        let weak = Rc::downgrade(&recognizer);
        let retired = Rc::new(Cell::new(false));
        let observed = retired.clone();
        let probe = DragRetirementProbe(Box::new(move || {
            let recognizer = weak.upgrade().expect("replacement pins public owner");
            assert_eq!(
                recognizer.cancel(),
                flui_interaction::gesture::CancelOutcome::Idle
            );
            observed.set(true);
        }));
        let builder = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal);
        let builder = match slot {
            0 => builder.on_down(move |_| {
                let _capture = &probe;
            }),
            1 => builder.on_start(move |_| {
                let _capture = &probe;
            }),
            2 => builder.on_update(move |_| {
                let _capture = &probe;
            }),
            3 => builder.on_end(move |_| {
                let _capture = &probe;
            }),
            _ => builder.on_cancel(move || {
                let _capture = &probe;
            }),
        };
        let builder = match slot {
            0 => builder.on_down(|_| {}),
            1 => builder.on_start(|_| {}),
            2 => builder.on_update(|_| {}),
            3 => builder.on_end(|_| {}),
            _ => builder.on_cancel(|| {}),
        };
        assert!(retired.get(), "slot {slot} retires the replaced capture");
        drop(builder.build());
        drop(recognizer);
    }
    fresh_drag_completes_after_retirement();
}

fn drag_dispose_closes_callback_admission() {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer};
    use std::{cell::Cell, rc::Rc};

    let retired = Rc::new(Cell::new(0));
    for slot in 0..5 {
        let observed = retired.clone();
        let probe = DragRetirementProbe(Box::new(move || observed.set(observed.get() + 1)));
        let builder = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal);
        let builder = match slot {
            0 => builder.on_down(move |_| {
                let _capture = &probe;
            }),
            1 => builder.on_start(move |_| {
                let _capture = &probe;
            }),
            2 => builder.on_update(move |_| {
                let _capture = &probe;
            }),
            3 => builder.on_end(move |_| {
                let _capture = &probe;
            }),
            _ => builder.on_cancel(move || {
                let _capture = &probe;
            }),
        };
        drop(builder);
        assert_eq!(
            retired.get(),
            slot + 1,
            "an abandoned builder retires its capture without admitting a contact"
        );
    }
    fresh_drag_completes_after_retirement();
}

fn drag_dispose_preserves_first_capture_failure() {
    drag_independent_capture_failures(false);
}
fn drag_final_callback_owner_preserves_first_failure() {
    drag_independent_capture_failures(true);
}

/// Two captures whose destructors fail: both are destroyed, the second under
/// containment, and the first failure propagates (ADR-0281 §3).
fn drag_independent_capture_failures(final_owner: bool) {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::{cell::Cell, rc::Rc};

    let first_drops = Rc::new(Cell::new(0));
    let second_drops = Rc::new(Cell::new(0));
    let first = first_drops.clone();
    let second = second_drops.clone();
    let down = DragRetirementProbe(Box::new(move || {
        first.set(first.get() + 1);
        panic!("first drag capture failure");
    }));
    let start = DragRetirementProbe(Box::new(move || {
        second.set(second.get() + 1);
        panic!("second drag capture failure");
    }));
    let builder = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal)
        .on_down(move |_| {
            let _capture = &down;
        })
        .on_start(move |_| {
            let _capture = &start;
        });
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if final_owner {
            let recognizer = builder.build();
            let alias = Rc::clone(&recognizer);
            drop(recognizer);
            assert_eq!((first_drops.get(), second_drops.get()), (0, 0));
            drop(alias);
        } else {
            drop(builder);
        }
    }));
    let payload = outcome.expect_err("first drag failure propagates");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"first drag capture failure")
    );
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(first_drops.get(), 1);
    assert_eq!(
        second_drops.get(),
        1,
        "independent tail capture is destroyed"
    );
    fresh_drag_completes_after_retirement();
}

fn drag_caller_keeps_previously_caught_failure() {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let caller_failure = catch_unwind(|| panic!("caller already caught failure"))
        .expect_err("caller owns prior payload");
    let probe = DragRetirementProbe(Box::new(|| panic!("new retirement failure")));
    let recognizer = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal)
        .on_down(move |_| {
            let _capture = &probe;
        })
        .build();
    let outcome = catch_unwind(AssertUnwindSafe(|| drop(recognizer)));
    assert_eq!(
        outcome
            .expect_err("healthy call reports its own failure")
            .downcast_ref::<&str>(),
        Some(&"new retirement failure")
    );
    assert_eq!(
        caller_failure.downcast_ref::<&str>(),
        Some(&"caller already caught failure")
    );
    fresh_drag_completes_after_retirement();
}

fn drag_callbacks_live_until_the_final_shared_owner() {
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer};
    use std::{cell::Cell, rc::Rc};
    let dropped = Rc::new(Cell::new(0));
    let mut builder = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal);
    for slot in 0..5 {
        let observed = dropped.clone();
        let probe = DragRetirementProbe(Box::new(move || observed.set(observed.get() + 1)));
        builder = match slot {
            0 => builder.on_down(move |_| {
                let _capture = &probe;
            }),
            1 => builder.on_start(move |_| {
                let _capture = &probe;
            }),
            2 => builder.on_update(move |_| {
                let _capture = &probe;
            }),
            3 => builder.on_end(move |_| {
                let _capture = &probe;
            }),
            _ => builder.on_cancel(move || {
                let _capture = &probe;
            }),
        };
    }
    let recognizer = builder.build();
    let alias = Rc::clone(&recognizer);
    drop(recognizer);
    assert_eq!(dropped.get(), 0, "a recognizer alias still owns callbacks");
    drop(alias);
    assert_eq!(
        dropped.get(),
        5,
        "healthy final owner destroys every capture"
    );
    fresh_drag_completes_after_retirement();
}

fn drag_callback_can_dispose_its_own_recognizer() {
    drag_self_dispose_from_callback(false);
}
fn drag_callback_body_failure_destroys_its_capture_with_the_owner() {
    drag_self_dispose_from_callback(true);
}

fn drag_self_dispose_from_callback(body_failure: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::{
        cell::{Cell, RefCell},
        rc::{Rc, Weak},
    };

    let owner = Rc::new(RefCell::new(Weak::<DragGestureRecognizer>::new()));
    let weak = owner.clone();
    let drops = Rc::new(Cell::new(0));
    let observed = drops.clone();
    let probe = DragRetirementProbe(Box::new(move || {
        observed.set(observed.get() + 1);
    }));
    let recognizer = DragGestureRecognizer::builder(GestureArena::new(), DragAxis::Horizontal)
        .on_down(move |_| {
            let _capture = &probe;
            let recognizer = weak.borrow().upgrade().expect("live recognizer callback");
            assert_eq!(
                recognizer.cancel(),
                flui_interaction::gesture::CancelOutcome::Cancelled
            );
            assert!(!body_failure, "drag callback body failure");
        })
        .build();
    *owner.borrow_mut() = Rc::downgrade(&recognizer);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let down = flui_interaction::events::make_down_event(
            Offset::ZERO,
            flui_interaction::events::PointerKind::Touch,
        )
        .expect("finite input");
        recognizer.add_pointer(flui_interaction::pointer::PointerDispatch::at_root(&down));
    }));
    if body_failure {
        assert_eq!(
            outcome
                .expect_err("body failure propagates")
                .downcast_ref::<&str>(),
            Some(&"drag callback body failure")
        );
        assert_eq!(
            drops.get(),
            0,
            "the callback field still owns the capture after a failed body"
        );
    } else {
        outcome.expect("callback self disposal is reentrant");
        assert_eq!(
            drops.get(),
            0,
            "cancel preserves immutable callbacks for the next contact"
        );
    }
    assert_eq!(
        recognizer.cancel(),
        flui_interaction::gesture::CancelOutcome::Idle
    );
    drop(recognizer);
    assert_eq!(
        drops.get(),
        1,
        "final ownership destroys the capture, after a failed body too"
    );
    fresh_drag_completes_after_retirement();
}

fn drag_disposal_commits_tracking_before_rejection_diagnostics() {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use flui_foundation::geometry::Offset;
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::GestureArenaMember;
    use flui_interaction::{
        gesture::{ArenaMembership, GestureSettings, PrimaryContact},
        ids::PointerId,
    };

    struct RejectEventPanic(Arc<AtomicBool>);
    impl tracing::Subscriber for RejectEventPanic {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.name() == "recognizer.reject" && *metadata.level() == tracing::Level::DEBUG
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            assert_eq!(event.metadata().name(), "recognizer.reject");
            self.0.store(true, Ordering::Relaxed);
            panic!("recognizer rejection diagnostic failure");
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }
    struct Sibling(Rc<Cell<usize>>);
    impl GestureArenaMember for Sibling {
        fn accept_gesture(&self, _: GestureContest) {
            self.0.set(self.0.get() + 1);
        }
        fn reject_gesture(&self, _: GestureContest) {
            panic!("disposing the drag must preserve its sibling");
        }
    }

    struct WithdrawingContact(PrimaryContact);
    impl GestureArenaMember for WithdrawingContact {
        fn accept_gesture(&self, _: GestureContest) {
            panic!("withdrawing member must not win its old competition");
        }
        fn reject_gesture(&self, _: GestureContest) {
            panic!("locally retired contact must not receive its own rejection");
        }
    }

    let arena = GestureArena::new();
    let recognizer = Rc::new_cyclic(|this: &std::rc::Weak<WithdrawingContact>| {
        WithdrawingContact(PrimaryContact::new(ArenaMembership::new(
            arena.clone(),
            this.clone(),
        )))
    });
    let down = flui_interaction::events::make_down_event(
        Offset::ZERO,
        flui_interaction::events::PointerKind::Touch,
    )
    .expect("finite input");
    recognizer
        .0
        .begin(
            flui_interaction::pointer::PointerDispatch::at_root(&down),
            &GestureSettings::default(),
        )
        .expect("contact admitted");
    let sibling_accepts = Rc::new(Cell::new(0));
    let sibling = Rc::new(Sibling(sibling_accepts.clone()));
    arena.add(PointerId::new(core::num::NonZeroU64::MIN), &sibling);
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    assert_eq!(
        arena.member_count(PointerId::new(core::num::NonZeroU64::MIN)),
        2
    );

    let diagnostic_ran = Arc::new(AtomicBool::new(false));
    let result =
        tracing::subscriber::with_default(RejectEventPanic(diagnostic_ran.clone()), || {
            catch_unwind(AssertUnwindSafe(|| recognizer.0.withdraw()))
        });
    let payload = result.expect_err("the actual debug event subscriber must fail");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"recognizer rejection diagnostic failure")
    );
    assert!(
        diagnostic_ran.load(Ordering::Relaxed),
        "the event actually ran"
    );
    assert!(
        recognizer.0.current().is_none(),
        "tracking commits before diagnostic code"
    );
    assert_eq!(
        arena.member_count(PointerId::new(core::num::NonZeroU64::MIN)),
        1,
        "only the sibling remains admitted"
    );
    assert_eq!(arena.drain_deferred_resolutions(), 1);
    assert_eq!(
        sibling_accepts.get(),
        1,
        "the sibling still makes progress after diagnostic failure"
    );
    assert!(arena.is_empty());
    assert!(recognizer.0.withdraw().is_none());
    let next = recognizer
        .0
        .begin(
            flui_interaction::pointer::PointerDispatch::at_root(&down),
            &GestureSettings::default(),
        )
        .expect("withdrawn owner admits next contact");
    assert!(recognizer.0.is_current(next));
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    assert_eq!(
        recognizer.0.withdraw().expect("healthy next withdrawal").id,
        next
    );
    assert!(recognizer.0.current().is_none());
    assert!(arena.is_empty());
    fresh_drag_completes_after_retirement();
}

fn drag_completion_commits_tracking_before_stop_diagnostics() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_move_event, make_up_event};
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::pointer::PointerDispatch;
    use flui_interaction::{
        gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer},
        ids::PointerId,
    };
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct StopEventPanic(Arc<AtomicBool>);
    impl tracing::Subscriber for StopEventPanic {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.name() == "recognizer.stop_tracking"
                && *metadata.level() == tracing::Level::DEBUG
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            assert_eq!(event.metadata().name(), "recognizer.stop_tracking");
            self.0.store(true, Ordering::Relaxed);
            panic!("recognizer stop diagnostic failure");
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }
    let arena = GestureArena::new();
    let starts = Rc::new(Cell::new(0));
    let ends = Rc::new(Cell::new(0));
    let observed_start = starts.clone();
    let observed_end = ends.clone();
    let recognizer = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
        .on_start(move |_| observed_start.set(observed_start.get() + 1))
        .on_end(move |_| observed_end.set(observed_end.get() + 1))
        .build();
    let down = flui_interaction::events::make_down_event(Offset::ZERO, PointerKind::Touch)
        .expect("finite input");
    recognizer.add_pointer(PointerDispatch::at_root(&down));
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    arena.drain_deferred_resolutions();
    let movement =
        make_move_event(Offset::new(30.0, 0.0), PointerKind::Touch).expect("finite input");
    let release = make_up_event(Offset::new(30.0, 0.0), PointerKind::Touch).expect("finite input");
    recognizer.handle_event(PointerDispatch::at_root(&movement));
    assert_eq!(starts.get(), 1);

    let diagnostic_ran = Arc::new(AtomicBool::new(false));
    let result = tracing::subscriber::with_default(StopEventPanic(diagnostic_ran.clone()), || {
        catch_unwind(AssertUnwindSafe(|| {
            recognizer.handle_event(PointerDispatch::at_root(&release));
        }))
    });
    let payload = result.expect_err("the actual stop debug event must fail");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"recognizer stop diagnostic failure")
    );
    assert!(
        diagnostic_ran.load(Ordering::Relaxed),
        "the event actually ran"
    );
    assert!(
        recognizer.cancel() == flui_interaction::gesture::CancelOutcome::Idle,
        "terminal contact committed before diagnostics"
    );
    assert!(arena.is_empty());
    assert_eq!(
        ends.get(),
        0,
        "a failed lifecycle phase must not invoke the end callback"
    );

    // A second actual drag on the same recognizer proves the failed terminal
    // contact did not wedge its tracking or delete subsequent work.
    recognizer.add_pointer(PointerDispatch::at_root(&down));
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    arena.drain_deferred_resolutions();
    recognizer.handle_event(PointerDispatch::at_root(&movement));
    recognizer.handle_event(PointerDispatch::at_root(&release));
    assert_eq!((starts.get(), ends.get()), (2, 1));
    assert_eq!(
        recognizer.cancel(),
        flui_interaction::gesture::CancelOutcome::Idle
    );
    fresh_drag_completes_after_retirement();
}

fn stop_tracking_pointer_sweep_accepts_the_unmoved_drag_without_starting_it() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::GestureArenaMember;
    use flui_interaction::{
        gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer},
        ids::PointerId,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct Rival(Rc<Cell<usize>>);
    impl GestureArenaMember for Rival {
        fn accept_gesture(&self, _: GestureContest) {
            panic!("the sweep accepts the front member");
        }
        fn reject_gesture(&self, _: GestureContest) {
            self.0.set(self.0.get() + 1);
        }
    }

    let arena = GestureArena::new();
    let starts = Rc::new(Cell::new(0));
    let observed = starts.clone();
    let recognizer = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
        .on_start(move |_| observed.set(observed.get() + 1))
        .build();
    let down = flui_interaction::events::make_down_event(
        Offset::ZERO,
        flui_interaction::events::PointerKind::Touch,
    )
    .expect("finite input");
    recognizer.add_pointer(flui_interaction::pointer::PointerDispatch::at_root(&down));
    let rejections = Rc::new(Cell::new(0));
    let rival = Rc::new(Rival(rejections.clone()));
    arena.add(PointerId::new(core::num::NonZeroU64::MIN), &rival);
    arena.close(PointerId::new(core::num::NonZeroU64::MIN));
    assert_eq!(starts.get(), 0, "the competition is still open");

    arena.sweep(PointerId::new(core::num::NonZeroU64::MIN));
    assert_eq!(
        (starts.get(), rejections.get()),
        (0, 1),
        "the sweep accepts the drag, which holds until its slop (ADR-0208)"
    );
    assert_eq!(
        recognizer.cancel(),
        flui_interaction::gesture::CancelOutcome::Cancelled
    );
    assert!(arena.is_empty());
    assert_eq!(
        recognizer.cancel(),
        flui_interaction::gesture::CancelOutcome::Idle
    );
    fresh_drag_completes_after_retirement();
}

fn stop_tracking_preserves_reentrant_contact_after_sweep() {
    assert_stop_tracking_preserves_reentrant_contact(false);
}

fn stop_tracking_preserves_reentrant_contact_after_sweep_failure() {
    assert_stop_tracking_preserves_reentrant_contact(true);
}

fn assert_stop_tracking_preserves_reentrant_contact(fail_after_admission: bool) {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event};
    use flui_interaction::gesture::GestureArena;
    use flui_interaction::gesture::GestureArenaMember;
    use flui_interaction::pointer::PointerDispatch;
    use flui_interaction::{
        gesture::{ArenaMembership, ContactEnd, GestureSettings, PrimaryContact},
        ids::PointerId,
    };
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    struct ReentrantSweep {
        contact: PrimaryContact,
        admitted_next: Cell<bool>,
        next_accepts: Rc<Cell<usize>>,
        fail_after_admission: bool,
    }
    impl GestureArenaMember for ReentrantSweep {
        fn accept_gesture(&self, contest: GestureContest) {
            if self.admitted_next.replace(true) {
                self.next_accepts.set(self.next_accepts.get() + 1);
                return;
            }
            assert_eq!(
                self.contact.current().map(|contact| contact.pointer),
                Some(contest.pointer()),
                "the retiring contact stays visible to its sweep resolution"
            );
            // Reuse the platform pointer ID while the old exact-generation
            // sweep is delivering. The new arena slot belongs to this contact.
            self.contact.withdraw().expect("retiring contact");
            let down =
                make_down_event(Offset::new(7.0, 3.0), PointerKind::Touch).expect("finite input");
            self.contact
                .begin(PointerDispatch::at_root(&down), &GestureSettings::default())
                .expect("next generation admitted");
            assert!(
                !self.fail_after_admission,
                "sweep failure after next contact admission"
            );
        }
        fn reject_gesture(&self, _: GestureContest) {
            panic!("swept front member must be accepted");
        }
    }
    let arena = GestureArena::new();
    let next_accepts = Rc::new(Cell::new(0));
    let member = Rc::new_cyclic(|this: &std::rc::Weak<ReentrantSweep>| ReentrantSweep {
        contact: PrimaryContact::new(ArenaMembership::new(arena.clone(), this.clone())),
        admitted_next: Cell::new(false),
        next_accepts: next_accepts.clone(),
        fail_after_admission,
    });
    let down = make_down_event(Offset::ZERO, PointerKind::Touch).expect("finite input");
    let retiring = member
        .contact
        .begin(PointerDispatch::at_root(&down), &GestureSettings::default())
        .expect("initial generation admitted");
    let result = catch_unwind(AssertUnwindSafe(|| {
        member.contact.finish(ContactEnd::Contending)
    }));
    if fail_after_admission {
        assert_eq!(
            result
                .expect_err("sweep body failure propagates")
                .downcast_ref::<&str>(),
            Some(&"sweep failure after next contact admission")
        );
    } else {
        result.expect("reentrant sweep finishes");
    }
    let next = member
        .contact
        .current()
        .expect("reentrant contact survives old cleanup");
    assert_ne!(
        next.id, retiring,
        "reused pointer gets a distinct contact generation"
    );
    assert_eq!(next.pointer, PointerId::new(core::num::NonZeroU64::MIN));
    assert_eq!(next.local, Offset::new(7.0, 3.0));
    assert_eq!(next.global, Offset::new(7.0, 3.0));
    assert!(
        member
            .contact
            .tracks(PointerId::new(core::num::NonZeroU64::MIN))
    );
    assert_eq!(
        arena.member_count(PointerId::new(core::num::NonZeroU64::MIN)),
        1
    );
    assert!(arena.is_open(PointerId::new(core::num::NonZeroU64::MIN)));
    member.contact.finish(ContactEnd::Contending);
    assert!(member.contact.current().is_none());
    assert!(
        !member
            .contact
            .tracks(PointerId::new(core::num::NonZeroU64::MIN))
    );
    assert_eq!(next_accepts.get(), 1, "accepted tail remains deliverable");
    assert!(arena.is_empty());
    fresh_drag_completes_after_retirement();
}

/// A batch snapshots its callbacks before running any of them. When one of
/// them closes its presentation, the rest of the batch from that presentation
/// must not run.
#[test]
fn reentrant_presentation_close_stops_snapshotted_callbacks() {
    let cases: &[(&str, fn())] = &[
        (
            "mouse tracker enter batch",
            enter_batch_stops_after_owner_close,
        ),
        (
            "mouse tracker hover batch",
            hover_batch_stops_after_owner_close,
        ),
        (
            "interleaved hover dispatch",
            interleaved_hover_stops_after_owner_close,
        ),
    ];
    let mut failed = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            failed.push(name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(failed.is_empty(), "failed cases: {failed:?}");
}

/// Two hover-sensitive regions of one presentation whose callbacks each count
/// a call and close the presentation's dispatch owner.
struct ClosingRegions {
    lane: InteractionLane,
    calls: std::rc::Rc<std::cell::Cell<usize>>,
    result: flui_interaction::pointer::HitTestResult,
}

fn closing_regions(on_enter: bool) -> ClosingRegions {
    use flui_interaction::__runtime::{CloseMode, close_dispatch, presentation_dispatch};
    use flui_interaction::pointer::{MouseRegionCallbacks, MouseTrackerAnnotation};
    use std::rc::Rc;

    let lane = InteractionLane::try_new().expect("lane");
    let owner = presentation_dispatch(&lane.dispatch_handle());
    let calls = Rc::new(std::cell::Cell::new(0));
    let mut result = flui_interaction::pointer::HitTestResult::new();
    lane.enter(|| {
        for region in 1..=2_usize {
            let counted = Rc::clone(&calls);
            let closing = owner.clone();
            let callback: flui_interaction::pointer::MouseEnterCallback = Rc::new(move |_, _| {
                counted.set(counted.get() + 1);
                close_dispatch(&closing, CloseMode::Ordinary);
            });
            let callbacks = if on_enter {
                MouseRegionCallbacks {
                    on_enter: Some(callback),
                    ..MouseRegionCallbacks::default()
                }
            } else {
                MouseRegionCallbacks {
                    on_hover: Some(callback),
                    ..MouseRegionCallbacks::default()
                }
            };
            let target = owner.register_mouse_region(callbacks).expect("region");
            result.add(
                HitTestEntry::new(RenderId::new(region))
                    .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(region), target)),
            );
        }
    });
    ClosingRegions {
        lane,
        calls,
        result,
    }
}

/// A buttonless mouse move: the only shape that carries hover semantics.
fn hover_move() -> flui_interaction::events::PointerEvent {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerButtons, PointerEvent, PointerKind, make_move_event};

    let mut event = make_move_event(Offset::ZERO, PointerKind::Mouse).expect("finite input");
    if let PointerEvent::Move(update) = &mut event {
        update.buttons = PointerButtons::NONE;
    }
    event
}

fn enter_batch_stops_after_owner_close() {
    use flui_interaction::pointer::{MouseTracker, PointerMotionKind};

    let regions = closing_regions(true);
    let tracker = MouseTracker::new();
    regions.lane.enter(|| {
        tracker.update_with_motion(&hover_move(), PointerMotionKind::Hover, &regions.result);
    });
    assert_eq!(
        regions.calls.get(),
        1,
        "the closed owner's later region is skipped"
    );
}

fn hover_batch_stops_after_owner_close() {
    use flui_interaction::pointer::MouseTracker;

    let regions = closing_regions(false);
    let tracker = MouseTracker::new();
    regions.lane.enter(|| {
        let panic = tracker.dispatch_hover(&hover_move(), &regions.result);
        assert!(!panic.is_held());
    });
    assert_eq!(
        regions.calls.get(),
        1,
        "the closed owner's later region is skipped"
    );
}

fn interleaved_hover_stops_after_owner_close() {
    use flui_interaction::binding::GestureBinding;

    let regions = closing_regions(false);
    let binding = GestureBinding::new();
    regions.lane.enter(|| {
        binding.handle_pointer_event(&hover_move(), |_| regions.result.clone());
        binding.flush_pending_moves();
    });
    assert_eq!(
        regions.calls.get(),
        1,
        "the closed owner's later region is skipped"
    );
}

/// Records whether a callback capture was destroyed, and whether by an unwind.
struct CaptureProbe(std::rc::Rc<std::cell::Cell<Option<bool>>>);

impl Drop for CaptureProbe {
    fn drop(&mut self) {
        self.0.set(Some(std::thread::panicking()));
    }
}

/// A scroll, pan-zoom, path-clip or shader-mask callback that closes its
/// presentation and then panics leaves its snapshot and target cell as the
/// capture's last owners: the capture is still destroyed exactly once
/// (ADR-0281).
#[test]
fn non_pointer_invocation_destroys_its_snapshot_across_a_reentrant_close() {
    use flui_foundation::geometry::{Offset, Rect, Size};
    use flui_interaction::__runtime::{CloseMode, close_dispatch, presentation_dispatch};
    use flui_interaction::events::{
        PanZoomEvent, PanZoomPhase, PointerKind, PointerPosition, PointerSource,
    };
    use flui_interaction::ids::PointerId;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    for kind in ["scroll", "pan-zoom", "path clip", "shader mask"] {
        let lane = InteractionLane::try_new().expect("lane");
        let owner = presentation_dispatch(&lane.dispatch_handle());
        let dropped = Rc::new(std::cell::Cell::new(None));
        let probe = CaptureProbe(Rc::clone(&dropped));
        let closing = owner.clone();
        let close_then_fail = move || -> ! {
            let _keep = &probe;
            close_dispatch(&closing, CloseMode::Ordinary);
            panic!("reentrant close callback");
        };
        let failure = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| match kind {
                "scroll" => {
                    let target = owner
                        .register_scroll(move |_| close_then_fail())
                        .expect("scroll target");
                    let flui_interaction::events::PointerEvent::Scroll(scroll) =
                        flui_interaction::events::make_scroll_event(Offset::ZERO, Offset::ZERO)
                            .expect("finite scroll")
                    else {
                        unreachable!()
                    };
                    let event = scroll;
                    let _ = owner.invoke_scroll_target(target, &event);
                }
                "pan-zoom" => {
                    let target = owner
                        .register_pan_zoom(move |_| close_then_fail())
                        .expect("pan-zoom target");
                    let event = PanZoomEvent::new(
                        PointerSource::new(
                            PointerId::try_from(1).expect("nonzero pointer id"),
                            PointerKind::Trackpad,
                        ),
                        flui_platform::EventTime::from_nanos(0),
                        PointerPosition::try_new(flui_foundation::geometry::Point::ZERO)
                            .expect("finite position"),
                        PanZoomPhase::Start,
                    );
                    let _ = owner.invoke_pan_zoom_target(
                        target,
                        flui_interaction::pointer::PanZoomDispatch::at_root(&event),
                    );
                }
                "path clip" => {
                    let target = owner
                        .register_path_clipper(move |_| close_then_fail())
                        .expect("path clip target");
                    let _ = owner.invoke_path_clipper(target, Size::new(1.0, 1.0));
                }
                _ => {
                    let target = owner
                        .register_shader_mask(move |_| close_then_fail())
                        .expect("shader mask target");
                    let _ = owner.invoke_shader_mask(target, Rect::from_ltwh(0.0, 0.0, 1.0, 1.0));
                }
            }))
            .expect_err("the callback's failure propagates")
        });
        assert_eq!(
            flui_foundation::panic::payload_text(&*failure),
            Some("reentrant close callback"),
            "{kind}"
        );
        flui_foundation::panic::discard_payload(failure);
        assert!(
            dropped.get().is_some(),
            "{kind}: the capture is destroyed, not retained"
        );
        assert_eq!(
            owner.check_ui_runtime(),
            Err(InteractionDispatchError::OwnerGone),
            "{kind}: the reentrant close took effect"
        );
    }
}

/// A presentation-scoped handle mutates only the targets its own owner
/// registered; a sibling presentation sharing the UI runtime is refused.
#[test]
fn scoped_handle_cannot_mutate_a_sibling_owners_targets() {
    use flui_interaction::__runtime::presentation_dispatch;
    use flui_interaction::pointer::MouseRegionCallbacks;

    let lane = InteractionLane::try_new().expect("lane");
    let ui_runtime = lane.dispatch_handle();
    let owner = presentation_dispatch(&ui_runtime);
    let sibling = presentation_dispatch(&ui_runtime);
    lane.enter(|| {
        let pointer = owner.register_pointer(|_| {}).expect("pointer target");
        let scroll = owner
            .register_scroll(|_| flui_interaction::pointer::EventPropagation::Continue)
            .expect("scroll target");
        let region = owner
            .register_mouse_region(MouseRegionCallbacks::default())
            .expect("mouse region");
        assert_eq!(
            sibling.replace_pointer(pointer.clone(), |_| {}),
            Err(InteractionDispatchError::TargetGone)
        );
        assert_eq!(
            sibling.unregister_pointer(pointer.clone()),
            Err(InteractionDispatchError::TargetGone)
        );
        assert_eq!(
            sibling.unregister_scroll(scroll.clone()),
            Err(InteractionDispatchError::TargetGone)
        );
        assert!(
            sibling.detach_mouse_region(region.clone()).is_err(),
            "a sibling cannot detach the region"
        );
        assert_eq!(owner.replace_pointer(pointer.clone(), |_| {}), Ok(()));
        assert_eq!(owner.unregister_pointer(pointer), Ok(()));
        assert_eq!(owner.unregister_scroll(scroll), Ok(()));
        assert!(owner.detach_mouse_region(region).is_ok());
    });
}

/// The path a clipper gave a paint is the one a hit test reads: at that size, until the paint asks
/// again or another function takes its place, also while the first one runs.
#[test]
fn a_path_clip_is_read_as_the_last_paint_drew_it() {
    use flui_foundation::geometry::{Point, Rect, Size};
    use flui_interaction::pointer::{
        PathClipTarget, read_path_clip_target, resolve_path_clip_target,
    };
    use flui_painting::paint::Path;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    fn wide(width: f64) -> Path {
        Path::rectangle(Rect::from_origin_size(Point::ZERO, Size::new(width, 1.0)))
    }
    let lane = InteractionLane::try_new().expect("lane");
    let owner = lane.dispatch_handle();
    lane.enter(|| {
        let (width, asked) = (Rc::new(Cell::new(1.0)), Rc::new(Cell::new(0)));
        let target = owner
            .register_path_clipper({
                let (width, asked) = (Rc::clone(&width), Rc::clone(&asked));
                move |_| {
                    asked.set(asked.get() + 1);
                    wide(width.get())
                }
            })
            .expect("the lane is entered");
        let (small, large) = (Size::new(1.0, 1.0), Size::new(2.0, 1.0));
        let read = |size| read_path_clip_target(target.clone(), size);
        let paint = |size| resolve_path_clip_target(target.clone(), size);

        assert_eq!(read(small), Ok(wide(1.0)), "nothing was painted yet");
        assert_eq!(asked.get(), 1);
        width.set(2.0);
        assert_eq!(read(small), Ok(wide(1.0)));
        assert_eq!(asked.get(), 1, "a read runs nothing twice");
        assert_eq!(paint(small), Ok(wide(2.0)), "a paint asks anew");
        assert_eq!(read(small), Ok(wide(2.0)));
        assert_eq!(asked.get(), 2);
        assert_eq!(read(large), Ok(wide(2.0)));
        assert_eq!(asked.get(), 3, "another size is another question");

        owner
            .replace_path_clipper(target.clone(), |_| wide(3.0))
            .expect("the target is registered");
        assert_eq!(read(large), Ok(wide(3.0)), "the new function answers");

        // A function that is replaced while it runs answers this question and no later one.
        let itself: Rc<RefCell<Option<PathClipTarget>>> = Rc::default();
        let replacing = {
            let (owner, itself) = (owner.clone(), Rc::clone(&itself));
            move |_| {
                let target = itself.borrow().clone().expect("known by now");
                owner
                    .replace_path_clipper(target, |_| wide(5.0))
                    .expect("the target is registered");
                wide(4.0)
            }
        };
        *itself.borrow_mut() = Some(target.clone());
        owner
            .replace_path_clipper(target.clone(), replacing)
            .expect("the target is registered");
        assert_eq!(paint(large), Ok(wide(4.0)));
        assert_eq!(read(large), Ok(wide(5.0)));

        // A paint whose question panics drew nothing, so the path of the paint before it is gone.
        let failing = Rc::new(Cell::new(false));
        owner
            .replace_path_clipper(target.clone(), {
                let (width, failing) = (Rc::clone(&width), Rc::clone(&failing));
                move |_| {
                    assert!(!failing.get(), "the function fails");
                    wide(width.get())
                }
            })
            .expect("the target is registered");
        assert_eq!(paint(large), Ok(wide(2.0)));
        failing.set(true);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| paint(large)))
            .expect_err("the function's panic goes on to the caller");
        failing.set(false);
        width.set(6.0);
        assert_eq!(read(large), Ok(wide(6.0)));
    });
}

#[test]
fn interleaved_hover_skips_retired_pointer_and_detached_mouse_region() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_foundation::geometry::Point;
    use flui_interaction::binding::GestureBinding;
    use flui_interaction::events::{
        PointerButtons, PointerEvent, PointerKind, PointerMove, PointerPosition, PointerSample,
        PointerSource,
    };
    use flui_interaction::ids::PointerId;
    use flui_interaction::pointer::{HitTestResult, MouseRegionCallbacks, MouseTrackerAnnotation};
    use flui_platform::EventTime;

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();

    let ancestor_pointer_hits = Rc::new(Cell::new(0_usize));
    let ancestor_hover_hits = Rc::new(Cell::new(0_usize));
    let ancestor_ptr_slot: Rc<RefCell<Option<PointerTarget>>> = Rc::new(RefCell::new(None));
    let ancestor_region_slot: Rc<RefCell<Option<MouseRegionTarget>>> = Rc::new(RefCell::new(None));

    let path = lane.enter(|| {
        let ptr_hits = Rc::clone(&ancestor_pointer_hits);
        let ancestor_ptr = handle
            .register_pointer(move |_| {
                ptr_hits.set(ptr_hits.get() + 1);
            })
            .expect("ancestor pointer");

        let hover_hits = Rc::clone(&ancestor_hover_hits);
        let ancestor_region = handle
            .register_mouse_region(MouseRegionCallbacks {
                on_hover: Some(Rc::new(move |_, _| {
                    hover_hits.set(hover_hits.get() + 1);
                })),
                ..MouseRegionCallbacks::default()
            })
            .expect("ancestor mouse region");

        *ancestor_ptr_slot.borrow_mut() = Some(ancestor_ptr.clone());
        *ancestor_region_slot.borrow_mut() = Some(ancestor_region.clone());

        let leaf_handle = handle.clone();
        let ptr_slot = Rc::clone(&ancestor_ptr_slot);
        let region_slot = Rc::clone(&ancestor_region_slot);
        let leaf_ptr = handle
            .register_pointer(move |_| {
                if let Some(target) = ptr_slot.borrow_mut().take() {
                    let _ = leaf_handle.unregister_pointer(target);
                }
                if let Some(region) = region_slot.borrow_mut().take() {
                    let _ = leaf_handle.detach_mouse_region(region);
                }
            })
            .expect("leaf pointer");

        let mut hit = HitTestResult::new();
        hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(leaf_ptr));
        hit.add(
            HitTestEntry::new(RenderId::new(2))
                .pointer_target(ancestor_ptr)
                .mouse_annotation(MouseTrackerAnnotation::new(
                    RenderId::new(2),
                    ancestor_region,
                )),
        );
        hit
    });

    lane.enter(|| {
        let hover = PointerEvent::Move(PointerMove::new(
            PointerSource::new(
                PointerId::try_from(7_u64).expect("pointer"),
                PointerKind::Mouse,
            ),
            PointerButtons::default(),
            PointerSample::new(
                EventTime::from_nanos(1),
                PointerPosition::try_new(Point::new(12.0, 12.0)).expect("pos"),
            ),
        ));
        binding.handle_pointer_event(&hover, |_| path.clone());
        binding.flush_pending_moves();
    });

    assert!(
        ancestor_ptr_slot.borrow().is_none() && ancestor_region_slot.borrow().is_none(),
        "precondition: leaf handler must have run and retired both ancestor targets"
    );
    assert_eq!(
        ancestor_pointer_hits.get(),
        0,
        "an ancestor PointerTarget unregistered by a leaf handler must not receive the same hover"
    );
    assert_eq!(
        ancestor_hover_hits.get(),
        0,
        "an ancestor MouseRegion detached by a leaf handler must not receive on_hover in the same pass"
    );
}

#[test]
fn hit_test_snapshot_drop_contains_multiple_panicking_metadata_drops() {
    use flui_foundation::{geometry::Offset, panic::payload_text};
    use flui_interaction::events::PointerKind;
    use flui_interaction::pointer::{HitTestHandle, HitTestProbe, HitTestResult};
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    struct PanickingMeta {
        message: &'static str,
        drops: Rc<Cell<u32>>,
    }

    impl Drop for PanickingMeta {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            panic!("{}", self.message);
        }
    }

    struct MetaHitScene {
        drops: Rc<Cell<u32>>,
    }

    impl HitTestProbe for MetaHitScene {
        fn probe(
            &self,
            _position: Offset<f64>,
            _kind: PointerKind,
            result: &mut HitTestResult,
        ) -> Result<(), InteractionDispatchError> {
            result.add(
                HitTestEntry::new(RenderId::new(1)).metadata(HitMetadata::new(PanickingMeta {
                    message: "first-meta",
                    drops: Rc::clone(&self.drops),
                })),
            );
            result.add(
                HitTestEntry::new(RenderId::new(2)).metadata(HitMetadata::new(PanickingMeta {
                    message: "second-meta",
                    drops: Rc::clone(&self.drops),
                })),
            );
            Ok(())
        }
    }

    let lane = InteractionLane::try_new().expect("lane");
    let drops = Rc::new(Cell::new(0_u32));
    let drops_check = Rc::clone(&drops);
    let outcome = catch_unwind(AssertUnwindSafe(move || {
        lane.enter(|| {
            let scene = Rc::new(MetaHitScene { drops });
            let hit = HitTestHandle::new(lane.dispatch_handle(), scene);
            let snapshot = hit
                .hit_test_at(Offset::new(5.0, 5.0), PointerKind::Mouse)
                .expect("hit test");
            drop(snapshot);
        });
    }));
    let err = outcome.expect_err("first metadata panic must propagate without aborting");
    assert_eq!(payload_text(err.as_ref()), Some("first-meta"));
    assert_eq!(
        drops_check.get(),
        2,
        "both HitMetadata destructors must run under containment"
    );
}
