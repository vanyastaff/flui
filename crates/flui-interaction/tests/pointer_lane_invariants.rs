//! Regression tests for InteractionLane, MouseTracker, TapRegionRegistry, HitTestResult,
//! PointerEventResampler, and binding signal seams.

use std::{
    cell::{Cell, RefCell},
    num::NonZeroU64,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use flui_foundation::{
    ManualClock,
    geometry::{Axis, Matrix4, Offset, Point, Size},
    panic::payload_text,
};
use flui_interaction::{
    __runtime::{
        CloseMode, close_gestures, close_mouse_tracker, presentation_dispatch, retire_dispatch,
        withdraw_dispatch,
    },
    binding::GestureBinding,
    events::{
        Cursor, CursorIcon, PointerButton, PointerButtons, PointerEvent, PointerKind,
        make_down_event_for_id, make_move_event_for_id, make_scroll_event,
    },
    gesture::{DragAxis, DragGestureRecognizer, RecognizerSet},
    ids::{DeviceId, InputSurface, PointerId},
    pointer::{
        DownHit, EventPropagation, HitMetadata, HitTestEntry, HitTestResult,
        InteractionDispatchError, InteractionLane, MouseRegionCallbacks, MouseTracker,
        MouseTrackerAnnotation, PointerEventResampler, PointerMotionKind, RenderId, TapPhase,
        TapRegionCell, TapRegionEvent, TapRegionGroup, TapRegionMember, TapRegionRegistry, TapSide,
    },
};
use flui_platform::{
    EventTime,
    input::pointer::{
        ButtonChange, PanZoomEvent, PanZoomPhase, PenTool, PointerMove, PointerPosition,
        PointerPress, PointerSample, PointerSignal, PointerSource, ScrollPhase, ScrollPrecision,
        SmartZoomEvent,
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

fn hover_move(id: u64, pos: Offset<f64>) -> PointerEvent {
    let source = PointerSource::new(pid(id), PointerKind::Mouse)
        .with_device(DeviceId::try_from(id).expect("device"));
    PointerEvent::Move(PointerMove::new(
        source,
        PointerButtons::NONE,
        PointerSample::new(
            EventTime::from_nanos(1_000_000),
            PointerPosition::try_new(Point::new(pos.dx, pos.dy)).expect("finite"),
        ),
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

fn smart_zoom_event(id: u64) -> SmartZoomEvent {
    let source = PointerSource::new(pid(id), PointerKind::Trackpad);
    SmartZoomEvent::new(
        source,
        EventTime::from_nanos(1_000_000),
        PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
    )
}

struct DropPanic(&'static str);

impl Drop for DropPanic {
    fn drop(&mut self) {
        panic!("{}", self.0);
    }
}

#[test]
fn out_of_lane_close_and_cancel_release_cached_routes() {
    // Subcase A: Presentation close outside `lane.enter(...)` must remove cached routes from
    // `InteractionLane::routes` so handler closures and captures are dropped immediately.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let pres = presentation_dispatch(&lane.dispatch_handle());
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let captured = Rc::new(());
        let weak = Rc::downgrade(&captured);

        lane.enter(|| {
            let held = Rc::clone(&captured);
            let target = pres
                .register_pointer(move |_| {
                    let _ = &held;
                })
                .expect("register pointer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
            binding.handle_pointer_event(&down(1, Offset::new(10.0, 10.0)), |_| path.clone());
        });
        drop(captured);
        assert!(
            weak.upgrade().is_some(),
            "precondition: active route holds handler capture while pointer is down"
        );

        // Close outside `lane.enter(...)`, matching `PresentationState::close_with_mode`.
        let custody = withdraw_dispatch(&pres, CloseMode::Ordinary).expect("custody");
        close_gestures(&binding, CloseMode::Ordinary);
        retire_dispatch(custody, CloseMode::Ordinary);

        assert!(
            weak.upgrade().is_none(),
            "closing presentation outside lane.enter must release cached route from InteractionLane"
        );
    }

    // Subcase B: `cancel_all_pointer_sequences`, `handle_lifecycle_pause`, and
    // `cancel_active_pointers` called outside `lane.enter(...)` must also release cached routes.
    for kind in 0_u8..3 {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let captured = Rc::new(());
        let weak = Rc::downgrade(&captured);

        let target = lane.enter(|| {
            let held = Rc::clone(&captured);
            let target = handle
                .register_pointer(move |_| {
                    let _ = &held;
                })
                .expect("register pointer");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target.clone()));
            binding.handle_pointer_event(&down(1, Offset::new(10.0, 10.0)), |_| path.clone());
            target
        });
        drop(captured);

        // Cancel outside `lane.enter(...)`.
        match kind {
            0 => binding.cancel_all_pointer_sequences(),
            1 => binding.handle_lifecycle_pause(),
            _ => binding.cancel_active_pointers(),
        }
        lane.enter(|| {
            handle.unregister_pointer(target).expect("unregister");
        });
        assert!(
            weak.upgrade().is_none(),
            "kind {kind}: out-of-lane cancellation must release cached route from InteractionLane"
        );
    }
}

#[test]
fn lane_callback_retirement_contains_two_panicking_destructors() {
    // Subcase A: `invoke_path_clipper` and `read_path_clipper` must move `Rc<PathClipCell>` into
    // `invoke_snapshot` so a self-unregistering panicking clipper with a panicking-Drop capture
    // does not double-panic abort.
    for use_read in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let failure = lane.enter(|| {
            let target_slot: Rc<RefCell<Option<_>>> = Rc::default();
            let slot_cb = Rc::clone(&target_slot);
            let h_cb = handle.clone();
            let bomb = DropPanic("clipper-drop-second");
            let target = handle
                .register_path_clipper(move |_size| {
                    let _ = &bomb;
                    if let Some(t) = slot_cb.borrow_mut().take() {
                        let _ = h_cb.unregister_path_clipper(t);
                    }
                    panic!("clipper-call-first");
                })
                .expect("register clipper");
            *target_slot.borrow_mut() = Some(target.clone());
            catch_unwind(AssertUnwindSafe(|| {
                if use_read {
                    let _ = handle.read_path_clipper(target, Size::new(10.0, 10.0));
                } else {
                    let _ = handle.invoke_path_clipper(target, Size::new(10.0, 10.0));
                }
            }))
        });
        let err = failure.expect_err("clipper call panic must propagate without abort");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("clipper-call-first"),
            "use_read={use_read}: clipper call panic must win over capture drop panic"
        );
    }

    // Subcase B: `unregister_scroll` must retire scroll handler and declared `can_scroll` closure
    // separately so two panicking destructors do not abort the process.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let failure = lane.enter(|| {
            let bomb_scroll = DropPanic("scroll-handler-drop-first");
            let scroll = handle
                .register_scroll(move |_| {
                    let _ = &bomb_scroll;
                    EventPropagation::Continue
                })
                .expect("register scroll");
            let bomb_axis = DropPanic("scroll-axis-drop-second");
            handle
                .declare_scroll_target_axis(scroll.clone(), Axis::Vertical, move || {
                    let _ = &bomb_axis;
                    true
                })
                .expect("declare axis");
            catch_unwind(AssertUnwindSafe(|| {
                let _ = handle.unregister_scroll(scroll);
            }))
        });
        let err = failure.expect_err("first destructor panic must propagate without abort");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("scroll-handler-drop-first")
        );
    }

    // Subcase C: `replace_mouse_region`, `unregister_mouse_region`, `detach_mouse_region`, and
    // `register_mouse_region` during `PreservingFailure` close must retire `on_enter`, `on_exit`,
    // and `on_hover` separately so two panicking destructors never double-panic abort.
    for op in 0_u8..3 {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let failure = lane.enter(|| {
            let enter_bomb = DropPanic("mouse-enter-drop-first");
            let exit_bomb = DropPanic("mouse-exit-drop-second");
            let target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| {
                        let _ = &enter_bomb;
                    })),
                    on_exit: Some(Rc::new(move |_, _| {
                        let _ = &exit_bomb;
                    })),
                    on_hover: None,
                })
                .expect("register mouse region");
            catch_unwind(AssertUnwindSafe(|| match op {
                0 => {
                    let _ = handle.replace_mouse_region(target, MouseRegionCallbacks::default());
                }
                1 => {
                    let _ = handle.unregister_mouse_region(target);
                }
                _ => {
                    let _ = handle.detach_mouse_region(target);
                }
            }))
        });
        let Err(err) = failure else {
            panic!("op {op}: first callback drop panic must propagate");
        };
        assert_eq!(
            payload_text(err.as_ref()),
            Some("mouse-enter-drop-first"),
            "op {op}: enter drop panic must be preserved without aborting"
        );
    }
    // Error paths for `register_mouse_region` (outside `lane.enter`) and `replace_mouse_region`
    // (`PreservingFailure`, outside `lane.enter`, foreign owner, `TargetGone`) must also retire
    // two panicking callbacks separately without double-panic abort.
    {
        let two_bombs = || {
            let enter_bomb = DropPanic("err-mouse-enter-first");
            let exit_bomb = DropPanic("err-mouse-exit-second");
            MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| {
                    let _ = &enter_bomb;
                })),
                on_exit: Some(Rc::new(move |_, _| {
                    let _ = &exit_bomb;
                })),
                on_hover: None,
            }
        };

        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let pres_a = presentation_dispatch(&handle);
        let pres_b = presentation_dispatch(&handle);
        let target_a = lane.enter(|| {
            pres_a
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect("target_a")
        });
        let dead_target = lane.enter(|| {
            let t = handle
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect("dead");
            handle.unregister_mouse_region(t.clone()).expect("unreg");
            t
        });

        // 1. `register_mouse_region` outside `lane.enter` (`InactiveRuntime`).
        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = handle.register_mouse_region(two_bombs());
        }));
        assert_eq!(
            payload_text(failed.expect_err("inactive register drop panic").as_ref()),
            Some("err-mouse-enter-first")
        );

        // 2. `replace_mouse_region` outside `lane.enter` (`InactiveRuntime`).
        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = pres_a.replace_mouse_region(target_a.clone(), two_bombs());
        }));
        assert_eq!(
            payload_text(failed.expect_err("inactive replace drop panic").as_ref()),
            Some("err-mouse-enter-first")
        );

        // 3. `replace_mouse_region` with wrong owner (`validate_target` error) and `TargetGone`.
        let failed_owner = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                let _ = pres_b.replace_mouse_region(target_a.clone(), two_bombs());
            }))
        });
        assert_eq!(
            payload_text(
                failed_owner
                    .expect_err("foreign owner replace drop panic")
                    .as_ref()
            ),
            Some("err-mouse-enter-first")
        );
        let failed_gone = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                let _ = handle.replace_mouse_region(dead_target, two_bombs());
            }))
        });
        assert_eq!(
            payload_text(failed_gone.expect_err("gone replace drop panic").as_ref()),
            Some("err-mouse-enter-first")
        );

        // 4. `replace_mouse_region` during `CloseMode::PreservingFailure` discards both drops.
        let custody = withdraw_dispatch(&pres_a, CloseMode::PreservingFailure).expect("custody");
        let res = lane.enter(|| pres_a.replace_mouse_region(target_a, two_bombs()));
        assert_eq!(
            res,
            Err(InteractionDispatchError::OwnerGone),
            "replace_mouse_region during PreservingFailure must discard callback drops"
        );
        retire_dispatch(custody, CloseMode::PreservingFailure);
    }

    // Subcase D: `release_route` and `retire_route_for_close(PreservingFailure)` with two
    // panicking pointer handlers on one cached route must retire each handler cell individually
    // without double-panic abort.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let failed = lane.enter(|| {
            let b1 = DropPanic("route-handler-drop-first");
            let b2 = DropPanic("route-handler-drop-second");
            let t1 = handle
                .register_pointer(move |_| {
                    let _ = &b1;
                })
                .expect("t1");
            let t2 = handle
                .register_pointer(move |_| {
                    let _ = &b2;
                })
                .expect("t2");
            let route = handle
                .resolve_pointer_route(&[
                    HitTestEntry::new(RenderId::new(1)).pointer_target(t1.clone()),
                    HitTestEntry::new(RenderId::new(2)).pointer_target(t2.clone()),
                ])
                .expect("resolve route")
                .token();
            handle.unregister_pointer(t1).expect("unreg t1");
            handle.unregister_pointer(t2).expect("unreg t2");
            catch_unwind(AssertUnwindSafe(|| {
                let _ = handle.release_route(route);
            }))
        });
        assert_eq!(
            payload_text(failed.expect_err("first route handler panic").as_ref()),
            Some("route-handler-drop-first"),
            "release_route must retire route entries individually without aborting"
        );

        let lane2 = InteractionLane::try_new().expect("lane2");
        let handle2 = lane2.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        lane2.enter(|| {
            let b1 = DropPanic("preserving-route-drop-first");
            let b2 = DropPanic("preserving-route-drop-second");
            let t1 = handle2
                .register_pointer(move |_| {
                    let _ = &b1;
                })
                .expect("t1");
            let t2 = handle2
                .register_pointer(move |_| {
                    let _ = &b2;
                })
                .expect("t2");
            let mut hit = HitTestResult::new();
            hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(t1.clone()));
            hit.add(HitTestEntry::new(RenderId::new(2)).pointer_target(t2.clone()));
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| hit.clone());
            handle2.unregister_pointer(t1).expect("unreg t1");
            handle2.unregister_pointer(t2).expect("unreg t2");
        });
        close_gestures(&binding, CloseMode::PreservingFailure);
        assert_eq!(binding.active_pointer_count(), 0);
    }

    // Subcase E: `replace_mouse_region` returning `TargetGone` must release `mouse_targets`
    // borrow before running user `Drop` so reentering `register_mouse_region` does not panic.
    {
        struct ReenterRegisterOnDrop {
            handle: flui_interaction::pointer::InteractionDispatchHandle,
            reentered: Rc<Cell<bool>>,
        }
        impl Drop for ReenterRegisterOnDrop {
            fn drop(&mut self) {
                let t = self
                    .handle
                    .register_mouse_region(MouseRegionCallbacks::default())
                    .expect("reentrant register_mouse_region must not BorrowMutError");
                let _ = self.handle.unregister_mouse_region(t);
                self.reentered.set(true);
            }
        }
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let reentered = Rc::new(Cell::new(false));
        let reentered_cb = Rc::clone(&reentered);
        lane.enter(|| {
            let dead = handle
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect("dead");
            handle.unregister_mouse_region(dead.clone()).expect("unreg");
            let guard = ReenterRegisterOnDrop {
                handle: handle.clone(),
                reentered: reentered_cb,
            };
            let res = handle.replace_mouse_region(
                dead,
                MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| {
                        let _ = &guard;
                    })),
                    on_exit: None,
                    on_hover: None,
                },
            );
            assert_eq!(res, Err(InteractionDispatchError::TargetGone));
        });
        assert!(reentered.get());
    }
    {
        let lane = InteractionLane::try_new().expect("lane");
        let pres = presentation_dispatch(&lane.dispatch_handle());
        let custody = withdraw_dispatch(&pres, CloseMode::PreservingFailure).expect("custody");
        let res = lane.enter(|| {
            let enter_bomb = DropPanic("preserving-enter-drop");
            let exit_bomb = DropPanic("preserving-exit-drop");
            pres.register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| {
                    let _ = &enter_bomb;
                })),
                on_exit: Some(Rc::new(move |_, _| {
                    let _ = &exit_bomb;
                })),
                on_hover: None,
            })
        });
        assert_eq!(
            res,
            Err(InteractionDispatchError::OwnerGone),
            "register_mouse_region during PreservingFailure must discard callback drops without aborting"
        );
        retire_dispatch(custody, CloseMode::PreservingFailure);
    }
}

#[test]
fn withdraw_targets_since_retires_pointers_and_isolates_lanes_and_owners() {
    // Subcase A: `withdraw_targets_since` must mark withdrawn pointer handlers `retired`, so an
    // already-resolved route stops delivering non-terminal `Move` events to them.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let pres = presentation_dispatch(&lane.dispatch_handle());
        let moves = Rc::new(Cell::new(0_u32));
        let moves_cb = Rc::clone(&moves);
        lane.enter(|| {
            let mark = pres.target_mark().expect("mark");
            let target = pres
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Move(_)) {
                        moves_cb.set(moves_cb.get() + 1);
                    }
                })
                .expect("register pointer");
            let route = pres
                .resolve_pointer_route(
                    &[HitTestEntry::new(RenderId::new(1)).pointer_target(target)],
                )
                .expect("resolve route")
                .token();
            pres.withdraw_targets_since(mark);
            pres.invoke_pointer_route(route, &moved(1, Offset::new(12.0, 14.0)))
                .expect("invoke route");
        });
        assert_eq!(
            moves.get(),
            0,
            "withdrawn pointer target must not hear non-terminal Move on already-resolved route"
        );
    }

    // Subcase B: A `TargetMark` minted from `lane_a` must not withdraw targets in `lane_b`.
    {
        let lane_a = InteractionLane::try_new().expect("lane_a");
        let lane_b = InteractionLane::try_new().expect("lane_b");
        let handle_a = lane_a.dispatch_handle();
        let handle_b = lane_b.dispatch_handle();

        let foreign_mark = handle_a.target_mark().expect("mark from lane_a");
        let target_b = lane_b.enter(|| {
            let t = handle_b.register_pointer(|_| {}).expect("target_b");
            handle_b.withdraw_targets_since(foreign_mark);
            t
        });
        let still_live = lane_b.enter(|| {
            handle_b
                .resolve_pointer_route(&[
                    HitTestEntry::new(RenderId::new(1)).pointer_target(target_b)
                ])
                .expect("resolve")
                .misses()
                .is_empty()
        });
        assert!(
            still_live,
            "TargetMark from another InteractionLane must be ignored"
        );
    }

    // Subcase C: Unscoped `lane.dispatch_handle().withdraw_targets_since(mark)` must withdraw only
    // unowned targets and must not wipe targets owned by a presentation handle.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let root = lane.dispatch_handle();
        let pres = presentation_dispatch(&root);
        let (root_target, pres_target) = lane.enter(|| {
            let mark = root.target_mark().expect("mark");
            let rt = root.register_pointer(|_| {}).expect("root target");
            let pt = pres.register_pointer(|_| {}).expect("pres target");
            root.withdraw_targets_since(mark);
            (rt, pt)
        });
        lane.enter(|| {
            assert_eq!(
                root.resolve_pointer_route(&[
                    HitTestEntry::new(RenderId::new(1)).pointer_target(root_target),
                ])
                .expect("resolve root")
                .misses()
                .len(),
                1,
                "unscoped handle must withdraw its own unowned target"
            );
            assert!(
                pres.resolve_pointer_route(&[
                    HitTestEntry::new(RenderId::new(2)).pointer_target(pres_target),
                ])
                .expect("resolve pres")
                .misses()
                .is_empty(),
                "unscoped handle must not wipe targets owned by a presentation handle"
            );
        });
    }
}

#[test]
fn scroll_declarations_require_live_targets_and_preserving_admit() {
    // Subcase A: `declare_scroll_target_axis` and `declare_scroll_contact_feed` must reject
    // already-unregistered targets with `TargetGone` even on an unscoped lane handle.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let scroll = handle
                .register_scroll(|_| EventPropagation::Stop)
                .expect("scroll");
            handle.unregister_scroll(scroll.clone()).expect("unreg");
            assert_eq!(
                handle.declare_scroll_target_axis(scroll, Axis::Vertical, || true),
                Err(InteractionDispatchError::TargetGone),
                "declare_scroll_target_axis must reject an unregistered ScrollTarget"
            );

            let ptr = handle.register_pointer(|_| {}).expect("ptr");
            handle.unregister_pointer(ptr.clone()).expect("unreg ptr");
            assert_eq!(
                handle.declare_scroll_contact_feed(ptr),
                Err(InteractionDispatchError::TargetGone),
                "declare_scroll_contact_feed must reject an unregistered PointerTarget"
            );
        });
    }

    // Subcase B: `declare_scroll_target_axis` on a presentation withdrawn with
    // `CloseMode::PreservingFailure` must discard a panicking `can_scroll` destructor via `admit`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let pres = presentation_dispatch(&lane.dispatch_handle());
        let scroll = lane.enter(|| {
            pres.register_scroll(|_| EventPropagation::Stop)
                .expect("scroll")
        });
        let custody = withdraw_dispatch(&pres, CloseMode::PreservingFailure).expect("custody");
        let result = lane.enter(|| {
            let bomb = DropPanic("can-scroll-preserving-drop");
            pres.declare_scroll_target_axis(scroll, Axis::Vertical, move || {
                let _ = &bomb;
                true
            })
        });
        assert_eq!(
            result,
            Err(InteractionDispatchError::OwnerGone),
            "declare_scroll_target_axis during PreservingFailure must discard drop panic"
        );
        retire_dispatch(custody, CloseMode::PreservingFailure);
    }
}

#[test]
fn mouse_tracker_dispatch_hover_and_refresh_devices_invariants() {
    // Subcase A: `MouseTracker::dispatch_hover` must retire resolved `MouseRegionCell`s inside
    // `FirstPanic` containment rather than unwinding directly and clobbering an earlier hover panic.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();
        let target_slot: Rc<RefCell<Option<_>>> = Rc::default();
        let slot_cb = Rc::clone(&target_slot);
        let h_cb = handle.clone();
        let exit_bomb = DropPanic("mouse-region-cell-drop-second");

        let hit = lane.enter(|| {
            let target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: None,
                    on_exit: Some(Rc::new(move |_, _| {
                        let _ = &exit_bomb;
                    })),
                    on_hover: Some(Rc::new(move |_, _| {
                        if let Some(t) = slot_cb.borrow_mut().take() {
                            let _ = h_cb.unregister_mouse_region(t);
                        }
                        panic!("mouse-hover-callback-first");
                    })),
                })
                .expect("register mouse region");
            *target_slot.borrow_mut() = Some(target.clone());
            let mut h = HitTestResult::new();
            h.add(
                HitTestEntry::new(RenderId::new(1))
                    .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), target))
                    .cursor(Cursor::Icon(CursorIcon::Pointer)),
            );
            h
        });

        let hover_ev = hover_move(1, Offset::new(10.0, 10.0));
        let first = lane
            .enter(|| catch_unwind(AssertUnwindSafe(|| tracker.dispatch_hover(&hover_ev, &hit))));
        let first =
            first.expect("dispatch_hover must return FirstPanic instead of unwinding directly");
        let resumed = catch_unwind(AssertUnwindSafe(|| first.resume()));
        let err = resumed.expect_err("first hover callback panic must be preserved");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("mouse-hover-callback-first"),
            "resolved MouseRegionCell drop panic must not replace earlier hover callback panic"
        );
    }

    // Subcase B: `MouseTracker::refresh_devices` must not call `hit_test_fn` for a second device
    // after an earlier device's callback removed that device or closed the tracker.
    for close_instead in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = Rc::new(MouseTracker::new());
        let mouse_dev = DeviceId::try_from(2_u64).expect("mouse");
        let pen_dev = DeviceId::try_from(3_u64).expect("pen");
        let mouse_src = PointerSource::new(pid(2), PointerKind::Mouse).with_device(mouse_dev);
        let pen_src = PointerSource::new(pid(3), PointerKind::Pen { tool: PenTool::Tip })
            .with_device(pen_dev);

        let tracker_cb = Rc::clone(&tracker);
        let region_a = lane.enter(|| {
            handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: None,
                    on_exit: Some(Rc::new(move |_, _| {
                        if close_instead {
                            close_mouse_tracker(&tracker_cb, CloseMode::Ordinary);
                        } else {
                            tracker_cb.remove_device(pen_dev);
                        }
                    })),
                    on_hover: None,
                })
                .expect("region_a")
        });

        let mut hit_a = HitTestResult::new();
        hit_a.add(
            HitTestEntry::new(RenderId::new(1))
                .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), region_a))
                .cursor(Cursor::Icon(CursorIcon::Pointer)),
        );
        let empty = HitTestResult::new();
        let mouse_hover = PointerEvent::Move(PointerMove::new(
            mouse_src,
            PointerButtons::NONE,
            PointerSample::new(
                EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
            ),
        ));
        let pen_hover = PointerEvent::Move(PointerMove::new(
            pen_src,
            PointerButtons::NONE,
            PointerSample::new(
                EventTime::from_nanos(2_000_000),
                PointerPosition::try_new(Point::new(20.0, 20.0)).expect("finite"),
            ),
        ));

        lane.enter(|| {
            tracker.update_with_motion(&mouse_hover, PointerMotionKind::Hover, &hit_a);
            tracker.update_with_motion(&pen_hover, PointerMotionKind::Hover, &empty);
        });

        let probed_pen = Cell::new(false);
        lane.enter(|| {
            tracker.refresh_devices(None, |surface, pos, kind| {
                let _ = surface;
                if matches!(kind, PointerKind::Pen { .. }) && pos == Offset::new(20.0, 20.0) {
                    probed_pen.set(true);
                }
                HitTestResult::new()
            });
        });
        assert!(
            !probed_pen.get(),
            "close_instead={close_instead}: refresh_devices must not probe a device invalidated or closed by an earlier device callback"
        );
    }

    // Subcase C: `refresh_devices` reentered while `close_mouse_tracker(PreservingFailure)` is
    // actively closing must discard a panicking `hit_test_fn` destructor via
    // `ClosePanic::for_rejection` and return cleanly to the reentering destructor.
    {
        struct ReenterRefreshOnDrop {
            tracker: Rc<MouseTracker>,
            completed: Rc<Cell<bool>>,
        }
        impl Drop for ReenterRefreshOnDrop {
            fn drop(&mut self) {
                let bomb = DropPanic("closed-refresh-hittest-drop");
                self.tracker.refresh_devices(None, move |_, _, _| {
                    let _ = &bomb;
                    HitTestResult::new()
                });
                self.completed.set(true);
            }
        }

        let tracker = Rc::new(MouseTracker::new());
        let completed = Rc::new(Cell::new(false));
        let guard = ReenterRefreshOnDrop {
            tracker: Rc::clone(&tracker),
            completed: Rc::clone(&completed),
        };
        tracker.set_cursor_change_callback(Rc::new(move |_, _| {
            let _ = &guard;
        }));
        close_mouse_tracker(&tracker, CloseMode::PreservingFailure);
        assert!(
            completed.get(),
            "refresh_devices during active PreservingFailure close must discard hit_test_fn drop panic"
        );
    }
}

#[test]
fn tap_region_activation_contains_cell_drop_and_ignores_non_live_groups() {
    // Subcase A: `tell_activation` must contain `drop(cell)` inside `first.contain` so a
    // self-unmounting panicking cell cannot abort remaining regions or replace the first panic.
    {
        struct SelfUnmountingCell {
            group: TapRegionGroup,
            owner: RefCell<Option<Rc<Self>>>,
            drop_panic: Option<&'static str>,
            deliver_panic: Option<&'static str>,
            heard: RefCell<Vec<TapPhase>>,
        }

        impl Drop for SelfUnmountingCell {
            fn drop(&mut self) {
                if let Some(msg) = self.drop_panic {
                    panic!("{msg}");
                }
            }
        }

        impl TapRegionCell for SelfUnmountingCell {
            fn group(&self) -> TapRegionGroup {
                self.group
            }
            fn consumes_outside(&self) -> bool {
                false
            }
            fn render_id(&self) -> Option<RenderId> {
                None
            }
            fn is_live(&self, _scopes: &[RenderId]) -> bool {
                true
            }
            fn deliver(&self, event: &TapRegionEvent, _side: TapSide) {
                self.heard.borrow_mut().push(event.phase);
                let _ = self.owner.borrow_mut().take();
                assert!(
                    self.deliver_panic.is_none(),
                    "{}",
                    self.deliver_panic.unwrap_or("")
                );
            }
        }

        let registry = Rc::new(TapRegionRegistry::new());
        let region_a = Rc::new(SelfUnmountingCell {
            group: registry.mint_group().expect("group a"),
            owner: RefCell::new(None),
            drop_panic: None,
            deliver_panic: None,
            heard: RefCell::new(Vec::new()),
        });
        let region_b = Rc::new(SelfUnmountingCell {
            group: registry.mint_group().expect("group b"),
            owner: RefCell::new(None),
            drop_panic: Some("tap-cell-drop-second"),
            deliver_panic: Some("tap-deliver-first"),
            heard: RefCell::new(Vec::new()),
        });
        *region_b.owner.borrow_mut() = Some(Rc::clone(&region_b));

        let weak_a: Weak<dyn TapRegionCell> =
            Rc::downgrade(&(Rc::clone(&region_a) as Rc<dyn TapRegionCell>));
        let weak_b: Weak<dyn TapRegionCell> =
            Rc::downgrade(&(Rc::clone(&region_b) as Rc<dyn TapRegionCell>));
        let _reg_a = registry.register(weak_a).expect("reg a");
        let _reg_b = registry.register(weak_b).expect("reg b");
        drop(region_b);

        let result = catch_unwind(AssertUnwindSafe(|| {
            registry.tell_activation(PointerButtons::only(PointerButton::PRIMARY), &[], &|_| {
                false
            })
        }));
        let first = result
            .expect("tell_activation must return FirstPanic rather than unwinding on cell drop");
        assert_eq!(
            *region_a.heard.borrow(),
            vec![TapPhase::Down, TapPhase::Up, TapPhase::Tap],
            "remaining live region must still hear Down, Up, and Tap"
        );
        let resumed = catch_unwind(AssertUnwindSafe(|| first.resume()));
        let err = resumed.expect_err("first deliver panic must be preserved");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("tap-deliver-first"),
            "panicking cell drop must not replace earlier deliver panic"
        );
    }

    // Subcase B: `classify_activation` must filter non-live regions before computing
    // `inside_groups` so a hidden region does not turn its live sibling's side into `Inside`.
    {
        struct StaticRegion {
            group: TapRegionGroup,
            render_id: Option<RenderId>,
            live: bool,
            sides: RefCell<Vec<TapSide>>,
        }

        impl TapRegionCell for StaticRegion {
            fn group(&self) -> TapRegionGroup {
                self.group
            }
            fn consumes_outside(&self) -> bool {
                false
            }
            fn render_id(&self) -> Option<RenderId> {
                self.render_id
            }
            fn is_live(&self, _scopes: &[RenderId]) -> bool {
                self.live
            }
            fn deliver(&self, _event: &TapRegionEvent, side: TapSide) {
                self.sides.borrow_mut().push(side);
            }
        }

        let registry = Rc::new(TapRegionRegistry::new());
        let shared_group = registry.mint_group().expect("group");
        let hidden = Rc::new(StaticRegion {
            group: shared_group,
            render_id: Some(RenderId::new(10)),
            live: false,
            sides: RefCell::new(Vec::new()),
        });
        let visible = Rc::new(StaticRegion {
            group: shared_group,
            render_id: Some(RenderId::new(20)),
            live: true,
            sides: RefCell::new(Vec::new()),
        });
        let weak_h: Weak<dyn TapRegionCell> =
            Rc::downgrade(&(Rc::clone(&hidden) as Rc<dyn TapRegionCell>));
        let weak_v: Weak<dyn TapRegionCell> =
            Rc::downgrade(&(Rc::clone(&visible) as Rc<dyn TapRegionCell>));
        let _r1 = registry.register(weak_h).expect("reg h");
        let _r2 = registry.register(weak_v).expect("reg v");

        registry
            .tell_activation(PointerButtons::only(PointerButton::PRIMARY), &[], &|id| {
                id == RenderId::new(10)
            })
            .resume();
        assert!(hidden.sides.borrow().is_empty());
        assert_eq!(
            *visible.sides.borrow(),
            vec![TapSide::Outside, TapSide::Outside, TapSide::Outside],
            "non-live region on activated ancestry must not mark live group members as Inside"
        );

        // Subcase C: Pointer `Down` (`TapContact::classify`) must also filter non-live regions
        // before computing `inside_groups`, matching `classify_activation`.
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let group = binding.tap_regions().mint_group().expect("group");
        let hidden_ptr = Rc::new(StaticRegion {
            group,
            render_id: Some(RenderId::new(10)),
            live: false,
            sides: RefCell::new(Vec::new()),
        });
        let visible_ptr = Rc::new(StaticRegion {
            group,
            render_id: Some(RenderId::new(20)),
            live: true,
            sides: RefCell::new(Vec::new()),
        });
        let reg_hidden = binding
            .tap_regions()
            .register(Rc::downgrade(
                &(Rc::clone(&hidden_ptr) as Rc<dyn TapRegionCell>),
            ))
            .expect("reg hidden");
        let _reg_visible = binding
            .tap_regions()
            .register(Rc::downgrade(
                &(Rc::clone(&visible_ptr) as Rc<dyn TapRegionCell>),
            ))
            .expect("reg visible");
        lane.enter(|| {
            binding.handle_pointer_event(&down(1, Offset::new(5.0, 5.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(10))
                        .metadata(HitMetadata::new(TapRegionMember::new(reg_hidden.id()))),
                );
                h
            });
        });
        assert!(hidden_ptr.sides.borrow().is_empty());
        assert_eq!(
            *visible_ptr.sides.borrow(),
            vec![TapSide::Outside],
            "non-live region on pointer Down hit path must not mark live group sibling as Inside"
        );
    }
}

#[test]
fn hit_test_clear_dispatch_smart_zoom_and_resampler_timestamp_overflow() {
    // Subcase A1: `HitTestResult::clear` must clear transforms before retiring entries so a
    // panicking metadata drop does not leak transforms into subsequent additions.
    {
        let mut result = HitTestResult::new();
        result.push_offset(Offset::new(10.0, 20.0));
        result.add(
            HitTestEntry::new(RenderId::new(1))
                .metadata(HitMetadata::new(DropPanic("clear-meta-panic"))),
        );
        let failed = catch_unwind(AssertUnwindSafe(|| result.clear()));
        assert!(failed.is_err());
        assert!(result.is_empty());

        result.add(HitTestEntry::new(RenderId::new(2)));
        assert_eq!(
            result.path()[0].transform,
            Some(Matrix4::IDENTITY),
            "HitTestResult::clear must not leak pre-clear transform stack on metadata drop panic"
        );
    }

    // Subcase A2: `HitTestResult::clear` with two panicking metadata entries must contain the
    // second drop panic instead of aborting the process.
    {
        let mut result = HitTestResult::new();
        result.add(
            HitTestEntry::new(RenderId::new(1))
                .metadata(HitMetadata::new(DropPanic("clear-meta-first"))),
        );
        result.add(
            HitTestEntry::new(RenderId::new(2))
                .metadata(HitMetadata::new(DropPanic("clear-meta-second"))),
        );
        let failed = catch_unwind(AssertUnwindSafe(|| result.clear()));
        let err = failed.expect_err("first metadata panic must resume without aborting");
        assert_eq!(payload_text(err.as_ref()), Some("clear-meta-first"));
    }

    // Subcase B: `HitTestResult::dispatch_smart_zoom` must skip an entry whose lane is inactive
    // and continue to subsequent entries instead of returning `false` early.
    {
        let dead_lane = InteractionLane::try_new().expect("dead_lane");
        let live_lane = InteractionLane::try_new().expect("live_lane");
        let dead_target = dead_lane.enter(|| {
            dead_lane
                .dispatch_handle()
                .register_smart_zoom(|_| EventPropagation::Stop)
                .expect("dead smart zoom")
        });
        let hits = Rc::new(Cell::new(0_u32));
        let hits_cb = Rc::clone(&hits);
        let live_target = live_lane.enter(|| {
            live_lane
                .dispatch_handle()
                .register_smart_zoom(move |_| {
                    hits_cb.set(hits_cb.get() + 1);
                    EventPropagation::Stop
                })
                .expect("live smart zoom")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)).smart_zoom_target(dead_target));
        path.add(HitTestEntry::new(RenderId::new(2)).smart_zoom_target(live_target));

        let claimed = live_lane.enter(|| path.dispatch_smart_zoom(&smart_zoom_event(1)));
        assert!(
            claimed,
            "dispatch_smart_zoom must skip inactive-lane entry and deliver to live entry"
        );
        assert_eq!(hits.get(), 1);
    }

    // Subcase C: `PointerEventResampler::prepare_sample` must not overflow `u64` when
    // `next_nanos - anchor.nanos > 2^53` and `fraction` rounds to `1.0`.
    {
        let pointer = PointerSource::new(pid(1), PointerKind::Touch);
        let resampler = PointerEventResampler::new(pid(1));
        let t0 = Instant::now();
        let down_ev = PointerEvent::Down(PointerPress::new(
            pointer,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            PointerSample::new(
                EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(0.0, 0.0)).expect("pos"),
            ),
        ));
        let move_ev = PointerEvent::Move(PointerMove::new(
            pointer,
            PointerButtons::only(PointerButton::PRIMARY),
            PointerSample::new(
                EventTime::from_nanos(u64::MAX),
                PointerPosition::try_new(Point::new(100.0, 0.0)).expect("pos"),
            ),
        ));
        let span = Duration::from_secs(10_000_000);
        resampler.add_event_at(down_ev, t0);
        resampler.add_event_at(move_ev, t0 + span);

        let mut emitted = Vec::new();
        let sample_at = (t0 + span)
            .checked_sub(Duration::from_nanos(1))
            .expect("sample_at");
        resampler.sample(sample_at, t0 + span, |ev| {
            emitted.push(ev);
        });
        assert!(
            !emitted.is_empty(),
            "resampler must emit without overflowing u64 timestamp interpolation"
        );
        let mut saw_move = false;
        for ev in &emitted {
            if let PointerEvent::Move(m) = ev {
                saw_move = true;
                let ns = m.current().time.as_nanos();
                assert!(
                    (1_000_000..=u64::MAX).contains(&ns),
                    "interpolated timestamp must remain in [anchor, next]"
                );
            }
        }
        assert!(saw_move, "resampler must emit an interpolated Move event");
    }
}

#[test]
fn binding_scroll_leave_pan_zoom_hit_test_and_borrow_invariants() {
    // Subcase A: A panicking `hit_test_fn` during `ScrollPhase::Ended` must still retire/cancel
    // the detached terminal scroll contact instead of stranding the virtual pointer.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let path = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let drag =
                DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Horizontal)
                    .on_start(|_| {})
                    .build();
            let mut set = RecognizerSet::default();
            set.attach(&drag);
            let feed = handle
                .register_pointer(move |d| set.dispatch(d))
                .expect("feed");
            handle
                .declare_scroll_contact_feed(feed.clone())
                .expect("declare feed");
            let scroll = handle
                .register_scroll(|_| EventPropagation::Stop)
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
            assert_eq!(binding.active_pointer_count(), 1);
            let failed = catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&phased_scroll(ScrollPhase::Ended, 0.0, 3), |_| {
                    panic!("scroll-end-hit-test-panic");
                });
            }));
            let err = failed.expect_err("hit_test_fn panic must propagate");
            assert_eq!(
                payload_text(err.as_ref()),
                Some("scroll-end-hit-test-panic")
            );
        });
        assert_eq!(
            binding.active_pointer_count(),
            0,
            "panicking hit_test_fn on ScrollPhase::Ended must not strand the virtual scroll contact"
        );
    }

    // Subcase B: Repeated `PanZoomPhase::Start` must drop `self.sessions` `RefMut` before
    // dropping `prior` so `HitMetadata::drop` reentering `self.pan_zooms` does not `BorrowMutError`.
    {
        struct ReenterPanZoom {
            binding: Rc<GestureBinding>,
            checked: Rc<Cell<bool>>,
        }
        impl Drop for ReenterPanZoom {
            fn drop(&mut self) {
                let _ = self.binding.is_hover_frozen();
                self.checked.set(true);
            }
        }

        let lane = InteractionLane::try_new().expect("lane");
        let binding = Rc::new(
            GestureBinding::with_clock(Rc::new(ManualClock::new()))
                .with_sequences_after(u64::MAX - 1),
        );
        let checked = Rc::new(Cell::new(false));
        let checked_cb = Rc::clone(&checked);
        let binding_cb = Rc::clone(&binding);

        lane.enter(|| {
            binding.handle_pointer_event(&pan_zoom_event(1, PanZoomPhase::Start), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1)).metadata(HitMetadata::new(
                        ReenterPanZoom {
                            binding: Rc::clone(&binding_cb),
                            checked: Rc::clone(&checked_cb),
                        },
                    )),
                );
                h
            });
            // Repeated Start replaces `prior` and drops its stored `HitTestResult`.
            binding.handle_pointer_event(&pan_zoom_event(1, PanZoomPhase::Start), |_| {
                HitTestResult::new()
            });
        });
        assert!(
            checked.get(),
            "prior PanZoom HitMetadata::drop must run cleanly without RefCell BorrowMutError"
        );
    }

    // Subcase C: A panicking `hit_test_fn` during `PointerEvent::Leave` must not replace an
    // earlier `drop_queued_hovers` panic and must still run `mouse_tracker.dispatch_source_left`.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let exits = Rc::new(Cell::new(0_u32));
        let exits_cb = Rc::clone(&exits);
        let region = lane.enter(|| {
            handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: None,
                    on_exit: Some(Rc::new(move |_, _| {
                        exits_cb.set(exits_cb.get() + 1);
                    })),
                    on_hover: None,
                })
                .expect("region")
        });
        let mut hover_path = HitTestResult::new();
        hover_path.add(
            HitTestEntry::new(RenderId::new(1))
                .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), region))
                .cursor(Cursor::Icon(CursorIcon::Pointer)),
        );

        let source = PointerSource::new(pid(5), PointerKind::Mouse)
            .with_device(DeviceId::try_from(5_u64).expect("device"));
        let leave =
            PointerEvent::Leave(PointerSignal::new(source, EventTime::from_nanos(2_000_000)));

        let failed = lane.enter(|| {
            // Hover once and flush so MouseTracker enters `region`.
            binding.handle_pointer_event(&hover_move(5, Offset::new(10.0, 10.0)), |_| {
                hover_path.clone()
            });
            binding.flush_pending_moves();
            // Queue a second hover carrying a panicking metadata drop so Leave drops it first.
            binding.handle_pointer_event(&hover_move(5, Offset::new(12.0, 12.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(2))
                        .metadata(HitMetadata::new(DropPanic("queued-hover-meta-first"))),
                );
                h
            });
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&leave, |_| panic!("leave-hit-test-second"));
            }))
        });
        let err = failed.expect_err("earlier queued-hover metadata panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("queued-hover-meta-first"),
            "Leave hit_test_fn panic must not clobber earlier drop_queued_hovers panic"
        );
        assert_eq!(
            exits.get(),
            1,
            "MouseTracker must still emit on_exit on Leave even when hit_test_fn panics"
        );
    }

    // Subcase D: `handle_scroll` retires `fresh_result` metadata and `DownHit::Answered`
    // `enclosing` metadata individually (preserving earlier observer panics and never aborting on
    // two panicking enclosing payloads while still delivering scroll).
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let scroll_hits = Rc::new(Cell::new(0_u32));
        let scroll_hits_cb = Rc::clone(&scroll_hits);
        let scroll_target = lane.enter(|| {
            handle
                .register_scroll(move |_| {
                    scroll_hits_cb.set(scroll_hits_cb.get() + 1);
                    EventPropagation::Stop
                })
                .expect("scroll")
        });
        let failed = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                let mut enclosing = smallvec::SmallVec::new();
                enclosing.push((
                    RenderId::new(90),
                    HitMetadata::new(DropPanic("enclosing-first")),
                ));
                enclosing.push((
                    RenderId::new(91),
                    HitMetadata::new(DropPanic("enclosing-second")),
                ));
                let mut path = HitTestResult::new();
                path.add(
                    HitTestEntry::new(RenderId::new(1))
                        .scroll_target(scroll_target.clone())
                        .metadata(HitMetadata::new(DropPanic("fresh-meta-third"))),
                );
                let _ = binding.dispatch_pointer_on(
                    InputSurface::Window,
                    &phased_scroll(ScrollPhase::Began, 4.0, 1),
                    move |_| DownHit::Answered {
                        path,
                        enclosing,
                        cut: false,
                    },
                );
            }))
        });
        let err = failed.expect_err("first enclosing metadata panic must propagate without abort");
        assert_eq!(payload_text(err.as_ref()), Some("enclosing-first"));
        assert_eq!(
            scroll_hits.get(),
            1,
            "enclosing metadata drop panic must not mask a successful hit_test_fn or skip scroll"
        );
    }

    // Subcase E: `PanZoom` replacement and `retire_closed(PreservingFailure)` with panicking
    // `HitMetadata` cached inside a `PanZoomSequence`:
    // - Replacing `prior` runs its staged `on_retirement` ticket BEFORE retiring `prior` under
    //   containment (no lost ticket obligation).
    // - `retire_closed(PreservingFailure)` discards `PanZoomSequence` metadata drop panics without
    //   skipping remaining close cleanup.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let retired = Rc::new(Cell::new(0_u32));
        let retired_cb = Rc::clone(&retired);
        let pz = lane.enter(|| {
            handle
                .register_pan_zoom(move |dispatch| {
                    if dispatch.local.phase == PanZoomPhase::Start {
                        let r = Rc::clone(&retired_cb);
                        assert!(dispatch.on_retirement(move || {
                            r.set(r.get() + 1);
                        }));
                    }
                    EventPropagation::Continue
                })
                .expect("pz")
        });

        let failed = lane.enter(|| {
            binding.handle_pointer_event(&pan_zoom_event(11, PanZoomPhase::Start), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pan_zoom_target(pz.clone())
                        .metadata(HitMetadata::new(DropPanic("pan-zoom-prior-meta"))),
                );
                h
            });
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&pan_zoom_event(11, PanZoomPhase::Start), |_| {
                    HitTestResult::new()
                });
            }))
        });
        let err = failed.expect_err("prior PanZoom metadata drop panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("pan-zoom-prior-meta"));
        assert_eq!(
            retired.get(),
            1,
            "prior PanZoom staged retirement ticket must still run even when prior metadata drop panics"
        );

        // Now close in `PreservingFailure` with a panicking `HitMetadata` cached in a live
        // `PanZoomSequence`: must not panic and must still retire active contacts.
        let lane2 = InteractionLane::try_new().expect("lane2");
        let binding2 = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        lane2.enter(|| {
            binding2
                .handle_pointer_event(&down(2, Offset::new(1.0, 1.0)), |_| HitTestResult::new());
            binding2.handle_pointer_event(&pan_zoom_event(12, PanZoomPhase::Start), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1))
                        .metadata(HitMetadata::new(DropPanic("pan-zoom-close-meta"))),
                );
                h
            });
        });
        close_gestures(&binding2, CloseMode::PreservingFailure);
        assert_eq!(
            binding2.active_pointer_count(),
            0,
            "PreservingFailure close must discard PanZoomSequence metadata drop panic and finish closing"
        );
    }

    // Subcase F: `PointerEvent::Leave` first-panic order (dispatch panic beats metadata drop),
    // active-contact unused `hit_test_fn` drop containment, unseen-pointer (`position == None`)
    // unused `hit_test_fn` drop containment, and `drop_queued_hovers` closing skips `hit_test_fn`.
    {
        // F1: Hovering `Leave` dispatch panic wins over `HitMetadata::drop` panic AND `on_exit` runs.
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let exits = Rc::new(Cell::new(0_u32));
        let exits_cb = Rc::clone(&exits);
        let (region, obs) = lane.enter(|| {
            let r = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: None,
                    on_exit: Some(Rc::new(move |_, _| {
                        exits_cb.set(exits_cb.get() + 1);
                    })),
                    on_hover: None,
                })
                .expect("region");
            let o = handle
                .register_pointer(|dispatch| {
                    assert!(
                        !matches!(dispatch.local, PointerEvent::Leave(_)),
                        "leave-dispatch-first"
                    );
                })
                .expect("obs");
            (r, o)
        });
        let source = PointerSource::new(pid(15), PointerKind::Mouse)
            .with_device(DeviceId::try_from(15_u64).expect("device"));
        let leave =
            PointerEvent::Leave(PointerSignal::new(source, EventTime::from_nanos(2_000_000)));
        let failed = lane.enter(|| {
            binding.handle_pointer_event(&hover_move(15, Offset::new(10.0, 10.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1))
                        .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), region)),
                );
                h
            });
            binding.flush_pending_moves();
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&leave, |_| {
                    let mut h = HitTestResult::new();
                    h.add(
                        HitTestEntry::new(RenderId::new(2))
                            .pointer_target(obs.clone())
                            .metadata(HitMetadata::new(DropPanic("leave-meta-second"))),
                    );
                    h
                });
            }))
        });
        let err = failed.expect_err("dispatch panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("leave-dispatch-first"),
            "Leave ephemeral dispatch panic must not be replaced by HitMetadata drop panic"
        );
        assert_eq!(exits.get(), 1);

        // F2: Active-contact `Leave` contains unused `hit_test_fn` drop behind cached-route panic;
        // unseen-pointer `Leave` (`position == None`) contains unused `hit_test_fn` drop.
        let lane2 = InteractionLane::try_new().expect("lane2");
        let binding2 = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let binding2_ref = &binding2;
        let obs2 = lane2.enter(|| {
            lane2
                .dispatch_handle()
                .register_pointer(|dispatch| {
                    assert!(
                        !matches!(dispatch.local, PointerEvent::Leave(_)),
                        "active-leave-cached-first"
                    );
                })
                .expect("obs2")
        });
        let active_src = PointerSource::new(pid(16), PointerKind::Touch);
        let active_leave = PointerEvent::Leave(PointerSignal::new(
            active_src,
            EventTime::from_nanos(2_000_000),
        ));
        let failed_active = lane2.enter(|| {
            binding2_ref.handle_pointer_event(&down(16, Offset::new(5.0, 5.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(HitTestEntry::new(RenderId::new(1)).pointer_target(obs2.clone()));
                h
            });
            let bomb = DropPanic("unused-active-leave-hittest");
            catch_unwind(AssertUnwindSafe(move || {
                binding2_ref.handle_pointer_event(&active_leave, move |_| {
                    let _ = &bomb;
                    HitTestResult::new()
                });
            }))
        });
        assert_eq!(
            payload_text(failed_active.expect_err("active leave panic").as_ref()),
            Some("unused-active-leave-hittest"),
            "unused hit_test_fn drops before cached-route dispatch on active Leave without aborting"
        );

        let unseen_router_hits = Rc::new(Cell::new(0_u32));
        let unseen_router_cb = Rc::clone(&unseen_router_hits);
        binding2_ref.pointer_router().add_route(
            pid(99),
            Rc::new(move |ev| {
                if matches!(ev, PointerEvent::Leave(_)) {
                    unseen_router_cb.set(unseen_router_cb.get() + 1);
                }
            }),
        );
        let unseen_src = PointerSource::new(pid(99), PointerKind::Mouse)
            .with_device(DeviceId::try_from(99_u64).expect("device"));
        let unseen_leave = PointerEvent::Leave(PointerSignal::new(
            unseen_src,
            EventTime::from_nanos(3_000_000),
        ));
        let failed_unseen = lane2.enter(|| {
            let bomb = DropPanic("unseen-leave-hittest-drop");
            catch_unwind(AssertUnwindSafe(move || {
                binding2_ref.handle_pointer_event(&unseen_leave, move |_| {
                    let _ = &bomb;
                    HitTestResult::new()
                });
            }))
        });
        assert_eq!(
            payload_text(failed_unseen.expect_err("unseen leave drop panic").as_ref()),
            Some("unseen-leave-hittest-drop")
        );
        assert_eq!(
            unseen_router_hits.get(),
            1,
            "positionless Leave must still reach PointerRouter even when unused hit_test_fn drop panics"
        );

        // F3: `drop_queued_hovers` closing the binding during `Leave` skips `hit_test_fn`.
        struct CloseOnDrop(Rc<GestureBinding>);
        impl Drop for CloseOnDrop {
            fn drop(&mut self) {
                close_gestures(&self.0, CloseMode::PreservingFailure);
            }
        }
        let lane3 = InteractionLane::try_new().expect("lane3");
        let binding3 = Rc::new(GestureBinding::with_clock(Rc::new(ManualClock::new())));
        let hit_called = Rc::new(Cell::new(0_u32));
        let hit_called_cb = Rc::clone(&hit_called);
        let src3 = PointerSource::new(pid(17), PointerKind::Mouse)
            .with_device(DeviceId::try_from(17_u64).expect("device"));
        let leave3 =
            PointerEvent::Leave(PointerSignal::new(src3, EventTime::from_nanos(4_000_000)));
        lane3.enter(|| {
            binding3.handle_pointer_event(&hover_move(17, Offset::new(10.0, 10.0)), |_| {
                HitTestResult::new()
            });
            binding3.flush_pending_moves();
            let b_drop = Rc::clone(&binding3);
            binding3.handle_pointer_event(&hover_move(17, Offset::new(12.0, 12.0)), move |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1))
                        .metadata(HitMetadata::new(CloseOnDrop(b_drop))),
                );
                h
            });
            binding3.handle_pointer_event(&leave3, |_| {
                hit_called_cb.set(hit_called_cb.get() + 1);
                HitTestResult::new()
            });
        });
        assert_eq!(
            hit_called.get(),
            0,
            "Leave must not invoke hit_test_fn once drop_queued_hovers closed the binding"
        );
    }

    // Subcase G: Ephemeral `ButtonChange` preserves dispatch panic over `HitMetadata::drop` panic,
    // and active-contact `ButtonChange` contains unused `hit_test_fn` drop without aborting.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let target = lane.enter(|| {
            handle
                .register_pointer(|dispatch| {
                    assert!(
                        !matches!(dispatch.local, PointerEvent::ButtonChange(_)),
                        "button-change-dispatch-first"
                    );
                })
                .expect("target")
        });
        let button_change = PointerEvent::ButtonChange(ButtonChange::Pressed(PointerPress::new(
            PointerSource::new(pid(21), PointerKind::Mouse),
            PointerButton::SECONDARY,
            PointerButtons::only(PointerButton::SECONDARY),
            PointerSample::new(
                EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("pos"),
            ),
        )));
        let failed = lane.enter(|| {
            catch_unwind(AssertUnwindSafe(|| {
                binding.handle_pointer_event(&button_change, |_| {
                    let mut h = HitTestResult::new();
                    h.add(
                        HitTestEntry::new(RenderId::new(1))
                            .pointer_target(target.clone())
                            .metadata(HitMetadata::new(DropPanic("button-change-meta-second"))),
                    );
                    h
                });
            }))
        });
        assert_eq!(
            payload_text(failed.expect_err("ephemeral button change panic").as_ref()),
            Some("button-change-dispatch-first")
        );

        let failed_active = lane.enter(|| {
            binding.handle_pointer_event(&down(21, Offset::new(10.0, 10.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target.clone()));
                h
            });
            let bomb = DropPanic("button-change-unused-hittest");
            catch_unwind(AssertUnwindSafe(move || {
                binding.handle_pointer_event(&button_change, move |_| {
                    let _ = &bomb;
                    HitTestResult::new()
                });
            }))
        });
        assert_eq!(
            payload_text(
                failed_active
                    .expect_err("active button change panic")
                    .as_ref()
            ),
            Some("button-change-unused-hittest")
        );
    }

    // Subcase H: Non-contact `PointerEvent::Move` with `pressed && !tracked` (`Touch`) must
    // contain unused `hit_test_fn` drop behind a `queue_pending_move` panic without aborting.
    {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let failed = lane.enter(|| {
            // Queue a hover move with a panicking `HitMetadata` for pointer 31.
            binding.handle_pointer_event(&hover_move(31, Offset::new(10.0, 10.0)), |_| {
                let mut h = HitTestResult::new();
                h.add(
                    HitTestEntry::new(RenderId::new(1))
                        .metadata(HitMetadata::new(DropPanic("queued-move-meta-first"))),
                );
                h
            });
            // Send a non-contact Touch Move (`pressed && !tracked`) with a panicking-Drop
            // unused `hit_test_fn`. Replacing the queued hover move triggers `queued-move-meta-first`
            // in `queue_pending_move`; unused `hit_test_fn` must be contained so it does not abort.
            let bomb = DropPanic("unused-touch-move-hittest");
            catch_unwind(AssertUnwindSafe(move || {
                binding.handle_pointer_event(&moved(31, Offset::new(15.0, 15.0)), move |_| {
                    let _ = &bomb;
                    HitTestResult::new()
                });
            }))
        });
        assert_eq!(
            payload_text(failed.expect_err("unused move hit_test_fn panic").as_ref()),
            Some("unused-touch-move-hittest"),
            "unused hit_test_fn drop on pressed && !tracked Move must stay contained without aborting"
        );
    }
}
