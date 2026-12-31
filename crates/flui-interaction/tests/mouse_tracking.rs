//! Mouse tracking (enter / exit / cursor) across devices and layout changes,
//! and the localization of every coordinate a hit entry receives.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_interaction::events::{
    Modifiers, PointerButtons, PointerEvent, PointerKind, PointerPosition, PointerSource,
    ScrollDelta, ScrollEvent, make_move_event_for_id, pointer::ScrollUnit,
};
use flui_interaction::pointer::{
    HitRevision, InteractionDispatchHandle, InteractionLane, MouseRegionCallbacks,
    MouseRegionTarget, MouseTracker, MouseTrackerAnnotation, PointerMotionKind,
};
use flui_interaction::{
    events::{Cursor, CursorIcon},
    ids::{DeviceId, InputSurface, PointerId},
    pointer::{EventPropagation, HitTestEntry, HitTestResult},
};
use flui_platform::input::pointer::{PanZoomEvent, PanZoomPhase, PanZoomTransform, PenTool};

/// The icon a published cursor names; the paths of these tests ask for icons
/// only.
fn icon(cursor: &Cursor) -> CursorIcon {
    match cursor {
        Cursor::Icon(icon) => *icon,
        other => panic!("these paths ask for icons, not {other:?}"),
    }
}

const MOUSE: u64 = 2;
const PEN: u64 = 3;

/// A buttonless move, as a platform reports hover, `time_ms` after start.
fn hover(pointer: u64, pointer_type: PointerKind, position: Offset, time_ms: u64) -> PointerEvent {
    let id = PointerId::new(std::num::NonZeroU64::new(pointer).expect("nonzero pointer id"));
    let mut event =
        make_move_event_for_id(id, position, pointer_type).expect("valid fixture sample");
    if let PointerEvent::Move(update) = &mut event {
        update.buttons = PointerButtons::NONE;
        update.pointer = update.pointer.with_device(device(pointer));
        {
            let mut sample = *update.current();
            sample.time = flui_platform::EventTime::from_nanos(time_ms * 1_000_000);
            *update =
                flui_interaction::events::PointerMove::new(update.pointer, update.buttons, sample)
                    .with_modifiers(update.modifiers)
                    .with_coalesced(update.coalesced().to_vec())
                    .with_predicted(update.predicted().to_vec());
        };
    }
    event
}

fn device(pointer: u64) -> DeviceId {
    DeviceId::try_from(pointer).expect("small pointer id")
}

/// A hit path, leaf-first, over the given regions.
fn path(regions: &[(usize, MouseRegionTarget)]) -> HitTestResult {
    let mut result = HitTestResult::new();
    for (region, target) in regions {
        let id = RenderId::new(*region);
        result.add(
            HitTestEntry::new(id).mouse_annotation(MouseTrackerAnnotation::new(id, target.clone())),
        );
    }
    result
}

type Log = Rc<RefCell<Vec<String>>>;

/// A region that logs `enter <name> <device>` and `exit <name> <device>`.
fn logging_region(
    handle: &InteractionDispatchHandle,
    name: &'static str,
    log: &Log,
) -> MouseRegionTarget {
    let entered = Rc::clone(log);
    let exited = Rc::clone(log);
    handle
        .register_mouse_region(MouseRegionCallbacks {
            on_enter: Some(Rc::new(move |device, _| {
                entered.borrow_mut().push(format!(
                    "enter {name} {}",
                    device
                        .device
                        .expect("fixture reports hardware identity")
                        .get()
                        .get()
                ));
            })),
            on_exit: Some(Rc::new(move |device, _| {
                exited.borrow_mut().push(format!(
                    "exit {name} {}",
                    device
                        .device
                        .expect("fixture reports hardware identity")
                        .get()
                        .get()
                ));
            })),
            ..MouseRegionCallbacks::default()
        })
        .expect("register region")
}

fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.borrow_mut())
}

fn shared_region_exits_once_per_device() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "R", &log));
    let over = path(&[(1, region)]);
    let away = HitTestResult::new();
    let at = Offset::new(10.0, 10.0);

    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            PointerMotionKind::Hover,
            &over,
        );
        tracker.update_with_motion(
            &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, at, 2),
            PointerMotionKind::Hover,
            &over,
        );
        tracker.update_with_motion(
            &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, at, 3),
            PointerMotionKind::Hover,
            &away,
        );
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 4),
            PointerMotionKind::Hover,
            &away,
        );
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 5),
            PointerMotionKind::Hover,
            &away,
        );
    });
    assert_eq!(
        take(&log),
        ["enter R 2", "enter R 3", "exit R 3", "exit R 2"],
        "each device leaving the shared region gets exactly one exit"
    );
}

/// Two surfaces whose trees reuse one render id hold separate regions: each
/// device's exit reaches the region it entered on its own surface.
fn surfaces_keep_their_regions_apart_under_one_render_id() {
    use flui_interaction::{binding::GestureBinding, ids::InputSurface};
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let log = Log::default();
    let (window_region, embedded_region) = lane.enter(|| {
        (
            logging_region(&handle, "W", &log),
            logging_region(&handle, "E", &log),
        )
    });
    let at = Offset::new(10.0, 10.0);
    let pen = PointerKind::Pen { tool: PenTool::Tip };
    lane.enter(|| {
        let send = |surface, event: PointerEvent, over: Option<MouseRegionTarget>| {
            let _ = binding.dispatch_pointer_on(surface, &event, |_| {
                over.map_or_else(HitTestResult::new, |region| path(&[(1, region)]))
            });
        };
        send(
            InputSurface::Window,
            hover(MOUSE, PointerKind::Mouse, at, 1),
            Some(window_region),
        );
        send(embedded, hover(PEN, pen, at, 2), Some(embedded_region));
        send(
            InputSurface::Window,
            hover(MOUSE, PointerKind::Mouse, at, 3),
            None,
        );
        send(embedded, hover(PEN, pen, at, 4), None);
    });
    assert_eq!(
        take(&log),
        ["enter W 2", "enter E 3", "exit W 2", "exit E 3"],
        "a surface's region is not replaced by another surface's under the same id"
    );
}

/// How a hovering source goes away.
#[derive(Clone, Copy, Debug)]
enum Departure {
    /// The pen lifts out of range: its own `Leave`.
    PenLeave,
    /// A source with no hardware identity reports its `Leave`.
    FallbackLeave,
    /// The device is unplugged.
    DeviceRemoved,
    /// The cursor leaves the window.
    WindowLeft,
}

/// A source that leaves exits what it hovered once, gives the cursor back,
/// is not re-entered by the next ambient refresh, and releases the regions
/// only it hovered.
fn departure_exits_once_and_releases_the_region(departure: Departure) {
    use flui_interaction::binding::GestureBinding;
    use flui_platform::{
        EventTime,
        input::pointer::{PointerDeviceChange, PointerSignal},
    };

    struct Release(Rc<Cell<usize>>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let log = Log::default();
    let released = Rc::new(Cell::new(0));
    let region = lane.enter(|| {
        let (entered, exited) = (Rc::clone(&log), Rc::clone(&log));
        let capture = Release(Rc::clone(&released));
        handle
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| {
                    entered.borrow_mut().push("enter".to_owned());
                })),
                on_exit: Some(Rc::new(move |_, _| {
                    let _ = &capture;
                    exited.borrow_mut().push("exit".to_owned());
                })),
                ..MouseRegionCallbacks::default()
            })
            .expect("register region")
    });
    let id = RenderId::new(1);
    let over = || {
        let mut result = HitTestResult::new();
        result.add(
            HitTestEntry::new(id)
                .mouse_annotation(MouseTrackerAnnotation::new(id, region.clone()))
                .cursor(CursorIcon::Text),
        );
        result
    };
    let cursors = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&cursors);
    binding
        .mouse_tracker()
        .set_cursor_change_callback(Rc::new(move |_, cursor| {
            sink.borrow_mut().push(icon(cursor));
        }));
    let mut movement = hover(
        PEN,
        PointerKind::Pen { tool: PenTool::Tip },
        Offset::new(10.0, 10.0),
        1,
    );
    let PointerEvent::Move(motion) = &mut movement else {
        unreachable!("a move fixture")
    };
    if matches!(departure, Departure::FallbackLeave) {
        motion.pointer.device = None;
    }
    let pointer = motion.pointer;
    let later = EventTime::from_nanos(2_000_000);
    lane.enter(|| {
        binding.handle_pointer_event(&movement, |_| over());
        binding.flush_pending_moves();
        match departure {
            Departure::PenLeave | Departure::FallbackLeave => binding.handle_pointer_event(
                &PointerEvent::Leave(PointerSignal::new(pointer, later)),
                |_| over(),
            ),
            Departure::DeviceRemoved => binding.handle_pointer_event(
                &PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                    device(PEN),
                    pointer.kind,
                    later,
                )),
                |_| over(),
            ),
            Departure::WindowLeft => binding.handle_pointer_left_window(),
        }
        binding
            .mouse_tracker()
            .refresh_devices(None, |_, _, _| over());
        handle
            .unregister_mouse_region(region.clone())
            .expect("unregister region");
    });
    assert_eq!(
        take(&log),
        ["enter", "exit"],
        "{departure:?}: one exit and no re-entry"
    );
    assert_eq!(
        cursors.borrow().as_slice(),
        [CursorIcon::Text, CursorIcon::Default],
        "{departure:?}: the cursor goes back to the arrow"
    );
    assert_eq!(
        binding.mouse_tracker().source_position(&pointer).is_some(),
        matches!(departure, Departure::WindowLeft),
        "{departure:?}: only a window leave keeps the source for its return"
    );
    assert_eq!(
        released.get(),
        1,
        "{departure:?}: the tracker no longer holds the region's callbacks"
    );
}

fn pen_leave_exits_its_hover() {
    departure_exits_once_and_releases_the_region(Departure::PenLeave);
}

fn fallback_source_leave_exits_its_hover() {
    departure_exits_once_and_releases_the_region(Departure::FallbackLeave);
}

fn removed_device_exits_its_hover() {
    departure_exits_once_and_releases_the_region(Departure::DeviceRemoved);
}

fn window_leave_releases_the_regions_it_exits() {
    departure_exits_once_and_releases_the_region(Departure::WindowLeft);
}

fn stationary_device_follows_layout_without_duplicates() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let (inner, outer, sibling) = lane.enter(|| {
        (
            logging_region(&handle, "inner", &log),
            logging_region(&handle, "outer", &log),
            logging_region(&handle, "sibling", &log),
        )
    });
    let nested = path(&[(1, inner), (2, outer)]);
    let moved = path(&[(3, sibling)]);
    let at = Offset::new(10.0, 10.0);

    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
        // Layout moves the nested regions under the still cursor.
        tracker.refresh_devices(None, |_, _, _| nested.clone());
        tracker.refresh_devices(None, |_, _, _| nested.clone());
        assert_eq!(
            take(&log),
            ["enter outer 2", "enter inner 2"],
            "outermost enter first, once"
        );

        // Layout replaces them with a sibling: every exit precedes the enter.
        tracker.refresh_devices(None, |_, _, _| moved.clone());
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 2),
            PointerMotionKind::Hover,
            &moved,
        );
    });
    assert_eq!(
        take(&log),
        ["exit inner 2", "exit outer 2", "enter sibling 2"],
        "innermost exit first, exits before enters, no duplicate on the next move"
    );
}

/// A still device on an embedded surface follows layout on that surface: the
/// refresh probes it in its own surface's tree, apart from the window's
/// device at the same position.
fn stationary_device_on_an_embedded_surface_follows_layout() {
    use flui_interaction::{binding::GestureBinding, ids::InputSurface};
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let binding = GestureBinding::new();
    let embedded = binding.embed_surface().expect("surface");
    let log = Log::default();
    let (window_region, embedded_region) = lane.enter(|| {
        (
            logging_region(&handle, "W", &log),
            logging_region(&handle, "E", &log),
        )
    });
    let at = Offset::new(10.0, 10.0);
    let pen = PointerKind::Pen { tool: PenTool::Tip };
    let probes = RefCell::new(Vec::new());
    lane.enter(|| {
        let _ = binding.dispatch_pointer_on(
            InputSurface::Window,
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            |_| path(&[(1, window_region.clone())]),
        );
        let _ = binding.dispatch_pointer_on(embedded, &hover(PEN, pen, at, 2), |_| {
            path(&[(1, embedded_region.clone())])
        });
        // The embedded surface's region moves away; the window's stays.
        binding
            .mouse_tracker()
            .refresh_devices(None, |surface, position, kind| {
                probes.borrow_mut().push((surface, position, kind));
                match surface {
                    InputSurface::Window => path(&[(1, window_region.clone())]),
                    _ => HitTestResult::new(),
                }
            });
    });
    assert_eq!(
        take(&log),
        ["enter W 2", "enter E 3", "exit E 3"],
        "the embedded surface's still device exits the region its surface lost"
    );
    let mut probes = probes.into_inner();
    probes.sort_by_key(|(surface, ..)| *surface);
    assert_eq!(
        probes,
        [
            (InputSurface::Window, at, PointerKind::Mouse),
            (embedded, at, pen),
        ],
        "each device is probed once, on its own surface, at its last position"
    );
}

/// The window and an embedded surface each with a still device over a
/// region, `W` on the window's mouse and `E` on the embedded surface's pen.
fn hovering_window_and_surface(
    binding: &flui_interaction::binding::GestureBinding,
    lane: &InteractionLane,
    log: &Log,
) -> (
    flui_interaction::ids::InputSurface,
    MouseRegionTarget,
    MouseRegionTarget,
) {
    use flui_interaction::ids::InputSurface;
    let handle = lane.dispatch_handle();
    let embedded = binding.embed_surface().expect("surface");
    let (window_region, embedded_region) = lane.enter(|| {
        (
            logging_region(&handle, "W", log),
            logging_region(&handle, "E", log),
        )
    });
    let at = Offset::new(10.0, 10.0);
    lane.enter(|| {
        let _ = binding.dispatch_pointer_on(
            InputSurface::Window,
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            |_| path(&[(1, window_region.clone())]),
        );
        let _ = binding.dispatch_pointer_on(
            embedded,
            &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, at, 2),
            |_| path(&[(1, embedded_region.clone())]),
        );
    });
    assert_eq!(take(log), ["enter W 2", "enter E 3"]);
    (embedded, window_region, embedded_region)
}

/// A withdrawn surface's sources exit what they hovered there and are
/// forgotten: the refresh after a frame probes none of them, even where its
/// tree has a region under their last position. The window's device stays.
fn a_withdrawn_surface_exits_and_forgets_its_sources() {
    use flui_interaction::{binding::GestureBinding, ids::InputSurface};
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let log = Log::default();
    let (embedded, window_region, embedded_region) =
        hovering_window_and_surface(&binding, &lane, &log);
    let InputSurface::Embedded(id) = embedded else {
        panic!("embed_surface mints an embedded surface")
    };
    let probes = RefCell::new(Vec::new());
    lane.enter(|| {
        binding.withdraw_surface(id);
        binding
            .mouse_tracker()
            .refresh_devices(None, |surface, _, _| {
                probes.borrow_mut().push(surface);
                match surface {
                    InputSurface::Window => path(&[(1, window_region.clone())]),
                    _ => path(&[(1, embedded_region.clone())]),
                }
            });
    });
    assert_eq!(take(&log), ["exit E 3"], "only the surface's region exits");
    assert_eq!(
        probes.into_inner(),
        [InputSurface::Window],
        "the surface's source is forgotten"
    );
}

/// A mouse that crosses from the window onto a popup past its edge hovers the popup before the
/// window hears it left: the popup's region stays hovered until the
/// popup reports a leave.
fn a_window_leave_keeps_the_hover_of_a_popup() {
    use flui_foundation::{IdMint, PopupId};
    use flui_interaction::{binding::GestureBinding, ids::InputSurface};
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let log = Log::default();
    let popup = InputSurface::Popup(IdMint::<PopupId>::new().next().expect("an id"));
    let handle = lane.dispatch_handle();
    let at = Offset::new(10.0, 10.0);
    lane.enter(|| {
        for (surface, name) in [(InputSurface::Window, "W"), (popup, "P")] {
            let region = logging_region(&handle, name, &log);
            let event = hover(MOUSE, PointerKind::Mouse, at, 1);
            let _ = binding.dispatch_pointer_on(surface, &event, |_| path(&[(1, region.clone())]));
        }
    });
    assert_eq!(take(&log).len(), 2, "both are entered");

    let probes = RefCell::new(Vec::new());
    lane.enter(|| {
        binding.handle_pointer_left_window();
        binding
            .mouse_tracker()
            .refresh_devices(None, |surface, _, _| {
                probes.borrow_mut().push(surface);
                HitTestResult::new()
            });
    });
    let exits = take(&log);
    assert!(exits[0].starts_with("exit W"), "{exits:?}");
    assert_eq!(probes.into_inner(), [popup], "its pointer is still there");
    assert!(
        exits[1].starts_with("exit P"),
        "the refresh found nothing: {exits:?}"
    );
}

/// An embedded surface's device swept by a window leave is not probed at its
/// stale position by the next refresh, so a region a frame moves under that
/// position is not entered.
fn an_embedded_device_swept_by_a_window_leave_is_not_reprobed() {
    use flui_interaction::binding::GestureBinding;
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let log = Log::default();
    let (_, window_region, embedded_region) = hovering_window_and_surface(&binding, &lane, &log);
    let probes = Cell::new(0_usize);
    lane.enter(|| {
        binding.handle_pointer_left_window();
        binding
            .mouse_tracker()
            .refresh_devices(None, |surface, _, _| {
                probes.set(probes.get() + 1);
                match surface {
                    flui_interaction::ids::InputSurface::Window => {
                        path(&[(1, window_region.clone())])
                    }
                    _ => path(&[(1, embedded_region.clone())]),
                }
            });
    });
    let mut exits = take(&log);
    exits.sort();
    assert_eq!(exits, ["exit E 3", "exit W 2"], "the leave exits both");
    assert_eq!(probes.get(), 0, "no swept device is probed");
}

/// A region whose exit counts and then panics with `message`.
fn panicking_exit(
    handle: &InteractionDispatchHandle,
    exits: &Rc<Cell<usize>>,
    enters: &Rc<Cell<usize>>,
    message: &'static str,
) -> MouseRegionTarget {
    let exits = Rc::clone(exits);
    let enters = Rc::clone(enters);
    handle
        .register_mouse_region(MouseRegionCallbacks {
            on_enter: Some(Rc::new(move |_, _| enters.set(enters.get() + 1))),
            on_exit: Some(Rc::new(move |_, _| {
                exits.set(exits.get() + 1);
                std::panic::panic_any(message);
            })),
            ..MouseRegionCallbacks::default()
        })
        .expect("register region")
}

fn refresh_callback_panic_reaches_every_device() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let exits = Rc::new(Cell::new(0));
    let enters = Rc::new(Cell::new(0));
    let (first, second) = lane.enter(|| {
        (
            panicking_exit(&handle, &exits, &enters, "first region exit"),
            panicking_exit(&handle, &exits, &enters, "second region exit"),
        )
    });
    let mouse_at = Offset::new(10.0, 10.0);
    let pen_at = Offset::new(20.0, 20.0);
    let regions_at = |position: Offset| {
        if position == mouse_at {
            path(&[(1, first.clone())])
        } else {
            path(&[(2, second.clone())])
        }
    };
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, mouse_at, 1),
            PointerMotionKind::Hover,
            &regions_at(mouse_at),
        );
        tracker.update_with_motion(
            &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, pen_at, 2),
            PointerMotionKind::Hover,
            &regions_at(pen_at),
        );
    });
    assert_eq!(enters.get(), 2);

    let failure = catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| tracker.refresh_devices(None, |_, _, _| HitTestResult::new()));
    }));
    let payload = failure.expect_err("an exit panic resumes after the refresh");
    let message = payload.downcast_ref::<&str>().copied();
    assert_eq!(
        message,
        Some("first region exit"),
        "the lower device identity's failure remains authoritative"
    );
    assert_eq!(exits.get(), 2, "the other device's exit still runs");

    lane.enter(|| tracker.refresh_devices(None, |_, position, _| regions_at(position)));
    assert_eq!(enters.get(), 4, "the next refresh works for both devices");
}

fn refresh_hit_test_panic_keeps_the_device_for_the_next_refresh() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let (mouse_region, pen_region) = lane.enter(|| {
        (
            logging_region(&handle, "M", &log),
            logging_region(&handle, "P", &log),
        )
    });
    let mouse_at = Offset::new(10.0, 10.0);
    let pen_at = Offset::new(20.0, 20.0);
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, mouse_at, 1),
            PointerMotionKind::Hover,
            &path(&[(1, mouse_region)]),
        );
        tracker.update_with_motion(
            &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, pen_at, 2),
            PointerMotionKind::Hover,
            &path(&[(2, pen_region)]),
        );
    });
    take(&log);

    let failure = catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| {
            tracker.refresh_devices(None, |_, position, _| {
                assert!(position != pen_at, "hit test failed");
                HitTestResult::new()
            });
        });
    }));
    failure.expect_err("the hit-test panic resumes after the refresh");
    assert_eq!(
        take(&log),
        ["exit M 2"],
        "the healthy device's transition is delivered"
    );

    lane.enter(|| tracker.refresh_devices(None, |_, _, _| HitTestResult::new()));
    assert_eq!(
        take(&log),
        ["exit P 3"],
        "the failed device is retried, once"
    );
}

fn refresh_preserves_the_first_failure_in_device_delivery_order() {
    for callback_first in [false, true] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();
        let exits = Rc::new(Cell::new(0));
        let enters = Rc::new(Cell::new(0));
        let region = lane.enter(|| panicking_exit(&handle, &exits, &enters, "callback failure"));
        let mouse_at = Offset::new(10.0, 10.0);
        let pen_at = Offset::new(20.0, 20.0);
        let (callback_at, probe_at) = if callback_first {
            (mouse_at, pen_at)
        } else {
            (pen_at, mouse_at)
        };
        lane.enter(|| {
            for (source, kind, at) in [
                (MOUSE, PointerKind::Mouse, mouse_at),
                (PEN, PointerKind::Pen { tool: PenTool::Tip }, pen_at),
            ] {
                let result = if at == callback_at {
                    path(&[(1, region.clone())])
                } else {
                    HitTestResult::new()
                };
                tracker.update_with_motion(
                    &hover(source, kind, at, 1),
                    PointerMotionKind::Hover,
                    &result,
                );
            }
        });

        let payload = catch_unwind(AssertUnwindSafe(|| {
            lane.enter(|| {
                tracker.refresh_devices(None, |_, position, _| {
                    assert!(position != probe_at, "probe failure");
                    HitTestResult::new()
                });
            });
        }))
        .expect_err("the first failure resumes after delivering the committed exit");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&if callback_first {
                "callback failure"
            } else {
                "probe failure"
            })
        );
        assert_eq!(exits.get(), 1, "the competing exit callback still runs");

        lane.enter(|| {
            tracker.refresh_devices(None, |_, position, _| {
                if position == callback_at {
                    path(&[(1, region.clone())])
                } else {
                    HitTestResult::new()
                }
            });
        });
        assert_eq!(
            enters.get(),
            2,
            "the next refresh can enter the region again"
        );
    }
}

/// Reenters the tracker from a region callback's destructor.
struct ReentersTracker {
    tracker: MouseTracker,
    reentered: Rc<Cell<bool>>,
}

impl Drop for ReentersTracker {
    fn drop(&mut self) {
        let _ = self.tracker.device_cursor(device(MOUSE));
        self.reentered.set(true);
    }
}

fn region_destructor_may_reenter_the_tracker() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let reentered = Rc::new(Cell::new(false));
    let probe = ReentersTracker {
        tracker: tracker.clone(),
        reentered: Rc::clone(&reentered),
    };
    let region = lane.enter(|| {
        handle
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| {
                    let _ = &probe;
                })),
                ..MouseRegionCallbacks::default()
            })
            .expect("register region")
    });
    let at = Offset::new(10.0, 10.0);
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            PointerMotionKind::Hover,
            &path(&[(1, region.clone())]),
        );
        // The region unmounts while hovered: the tracker now holds its last
        // callbacks.
        handle
            .unregister_mouse_region(region)
            .expect("unregister region");
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 2),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
    });
    assert!(reentered.get(), "the released callbacks were destroyed");
}

fn region_retirement_preserves_first_failure_and_recovers() {
    const SELECTED: &str = "FLUI_MOUSE_REGION_RETIREMENT_CASE";
    if let Ok(selected) = std::env::var(SELECTED) {
        assert_region_retirement_recovery(selected == "competing");
        return;
    }

    for selected in ["single", "competing"] {
        let mut child =
            std::process::Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    "mouse_tracking::released_region_destructor_reenters_tracker",
                    "--nocapture",
                ])
                .env(SELECTED, selected)
                .env("RUST_BACKTRACE", "0")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("mouse retirement child");
        let start = std::time::Instant::now();
        while child.try_wait().expect("child status").is_none() {
            if start.elapsed() > std::time::Duration::from_secs(10) {
                child.kill().expect("kill stalled mouse retirement child");
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            child.wait().expect("child exit").success(),
            "mouse retirement {selected} failed"
        );
    }
}

fn assert_region_retirement_recovery(competing: bool) {
    struct Capture {
        tracker: MouseTracker,
        drops: Rc<Cell<usize>>,
        panic_message: Option<&'static str>,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            let _ = self.tracker.device_cursor(device(MOUSE));
            self.drops.set(self.drops.get() + 1);
            if let Some(message) = self.panic_message {
                std::panic::panic_any(message);
            }
        }
    }

    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let first_drops = Rc::new(Cell::new(0));
    let second_drops = Rc::new(Cell::new(0));
    let healthy_drops = Rc::new(Cell::new(0));
    let regions = lane.enter(|| {
        let mut regions = Vec::new();
        for (index, (drops, message)) in [
            (&first_drops, Some("first capture failure")),
            (&second_drops, competing.then_some("second capture failure")),
            (&healthy_drops, None),
        ]
        .into_iter()
        .enumerate()
        {
            let capture = Capture {
                tracker: tracker.clone(),
                drops: Rc::clone(drops),
                panic_message: message,
            };
            let target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| {
                        let _ = &capture;
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("register captured region");
            regions.push((index + 1, target));
        }
        regions
    });
    let at = Offset::new(10.0, 10.0);
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            PointerMotionKind::Hover,
            &path(&regions),
        );
        for (_, target) in &regions {
            handle
                .unregister_mouse_region(target.clone())
                .expect("unregister captured region");
        }
    });
    let payload = catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| {
            tracker.update_with_motion(
                &hover(MOUSE, PointerKind::Mouse, at, 2),
                PointerMotionKind::Hover,
                &HitTestResult::new(),
            );
        });
    }))
    .expect_err("first capture failure resumes");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"first capture failure")
    );
    assert_eq!(first_drops.get(), 1);
    assert_eq!(
        second_drops.get(),
        1,
        "the retired tail is destroyed after the first failure"
    );
    assert_eq!(
        healthy_drops.get(),
        1,
        "healthy opaque captures are destroyed after the first failure"
    );

    let log = Log::default();
    lane.enter(|| {
        let target = logging_region(&handle, "healthy", &log);
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 3),
            PointerMotionKind::Hover,
            &path(&[(4, target)]),
        );
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 4),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
    });
    assert_eq!(take(&log), ["enter healthy 2", "exit healthy 2"]);
}

fn cursor_path(cursors: &[Option<CursorIcon>]) -> HitTestResult {
    let mut result = HitTestResult::new();
    for (index, cursor) in cursors.iter().enumerate() {
        let entry = HitTestEntry::new(RenderId::new(index + 1));
        result.add(match cursor {
            Some(cursor) => entry.cursor(*cursor),
            None => entry,
        });
    }
    result
}

fn explicit_arrow_overrides_an_ancestor_cursor() {
    let resolved =
        cursor_path(&[Some(CursorIcon::Default), Some(CursorIcon::Text)]).resolve_cursor();
    assert_eq!(resolved, Cursor::Icon(CursorIcon::Default));
}

fn deferring_child_shows_the_ancestor_cursor() {
    let resolved = cursor_path(&[None, Some(CursorIcon::Text)]).resolve_cursor();
    assert_eq!(resolved, Cursor::Icon(CursorIcon::Text));
}

fn path_without_requests_shows_the_arrow() {
    assert_eq!(
        cursor_path(&[None, None]).resolve_cursor(),
        Cursor::Icon(CursorIcon::Default)
    );
}

/// A target that hides the cursor, or shows an image, wins over an ancestor's
/// icon as an icon does, and a deferring target lets either through.
fn hidden_and_image_cursors_resolve_as_icons_do() {
    let image = flui_platform::CursorImage::try_new(1, 1, (0, 0), vec![0, 0, 0, 255])
        .expect("a one-pixel image");
    for asked in [Cursor::Hidden, Cursor::Image(image)] {
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(RenderId::new(1)));
        path.add(HitTestEntry::new(RenderId::new(2)).cursor(asked.clone()));
        path.add(HitTestEntry::new(RenderId::new(3)).cursor(CursorIcon::Text));
        assert_eq!(path.resolve_cursor(), asked);
    }
}

fn tracker_reports_the_explicit_arrow() {
    let tracker = MouseTracker::new();
    let changes = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&changes);
    tracker.set_cursor_change_callback(Rc::new(move |_, cursor| {
        sink.borrow_mut().push(icon(cursor));
    }));
    let at = Offset::new(10.0, 10.0);
    let text_area = cursor_path(&[None, Some(CursorIcon::Text)]);
    let button = cursor_path(&[Some(CursorIcon::Default), Some(CursorIcon::Text)]);
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, at, 1),
        PointerMotionKind::Hover,
        &text_area,
    );
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, at, 2),
        PointerMotionKind::Hover,
        &button,
    );
    assert_eq!(*changes.borrow(), [CursorIcon::Text, CursorIcon::Default]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CursorReentryCase {
    Arrow,
    SameCursor,
    OtherDevice,
    Replacement,
    HookReentry,
    Failure,
    ReentrantFailure,
    ReentrantSuccess,
    HookReplacement,
    CompetingFailure,
    Close,
}

fn latest_cursor_publication_survives_reentry_replacement_and_failure() {
    for case in [
        CursorReentryCase::Arrow,
        CursorReentryCase::SameCursor,
        CursorReentryCase::OtherDevice,
        CursorReentryCase::Replacement,
        CursorReentryCase::HookReentry,
        CursorReentryCase::Failure,
        CursorReentryCase::ReentrantFailure,
        CursorReentryCase::ReentrantSuccess,
        CursorReentryCase::HookReplacement,
        CursorReentryCase::CompetingFailure,
        CursorReentryCase::Close,
    ] {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let next_observed = Rc::clone(&observed);
        let replacement: flui_interaction::pointer::CursorChangeCallback =
            Rc::new(move |pointer, cursor| {
                next_observed
                    .borrow_mut()
                    .push(("new", pointer.id, icon(cursor)));
            });
        let failed = Rc::new(Cell::new(matches!(
            case,
            CursorReentryCase::Failure
                | CursorReentryCase::ReentrantFailure
                | CursorReentryCase::CompetingFailure
        )));
        let old_observed = Rc::clone(&observed);
        let hook_tracker = tracker.clone();
        let next_hook = Rc::clone(&replacement);
        let hook_failed = Rc::clone(&failed);
        let entered_hook = Cell::new(false);
        tracker.set_cursor_change_callback(Rc::new(move |pointer, cursor| {
            old_observed
                .borrow_mut()
                .push(("old", pointer.id, icon(cursor)));
            if case == CursorReentryCase::HookReentry && !entered_hook.replace(true) {
                hook_tracker.set_cursor_change_callback(Rc::clone(&next_hook));
                hook_tracker.update_with_motion(
                    &hover(MOUSE, PointerKind::Mouse, Offset::new(7.0, 7.0), 2),
                    PointerMotionKind::Hover,
                    &cursor_path(&[Some(CursorIcon::Text)]),
                );
            }
            if matches!(
                case,
                CursorReentryCase::ReentrantFailure | CursorReentryCase::ReentrantSuccess
            ) && !entered_hook.replace(true)
            {
                hook_tracker.update_with_motion(
                    &hover(MOUSE, PointerKind::Mouse, Offset::new(7.0, 7.0), 2),
                    PointerMotionKind::Hover,
                    &cursor_path(&[Some(CursorIcon::Text)]),
                );
            }
            if case == CursorReentryCase::HookReplacement && !entered_hook.replace(true) {
                hook_tracker.set_cursor_change_callback(Rc::clone(&next_hook));
            }
            assert!(!hook_failed.get(), "cursor publication failure");
        }));
        let enter_tracker = tracker.clone();
        let enter_failed = Rc::clone(&failed);
        let nested_cursor = if case == CursorReentryCase::SameCursor {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        };
        let target = lane.enter(|| {
            handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| match case {
                        CursorReentryCase::Arrow
                        | CursorReentryCase::SameCursor
                        | CursorReentryCase::OtherDevice => {
                            let source = if case == CursorReentryCase::OtherDevice {
                                PEN
                            } else {
                                MOUSE
                            };
                            enter_tracker.update_with_motion(
                                &hover(source, PointerKind::Mouse, Offset::new(7.0, 7.0), 2),
                                PointerMotionKind::Hover,
                                &cursor_path(&[Some(nested_cursor)]),
                            );
                        }
                        CursorReentryCase::Replacement => {
                            enter_tracker.set_cursor_change_callback(Rc::clone(&replacement));
                        }
                        CursorReentryCase::Close => {
                            flui_interaction::__runtime::close_mouse_tracker(
                                &enter_tracker,
                                flui_interaction::__runtime::CloseMode::Ordinary,
                            );
                        }
                        CursorReentryCase::CompetingFailure => {
                            assert!(!enter_failed.get(), "cursor enter first failure");
                        }
                        CursorReentryCase::HookReentry
                        | CursorReentryCase::Failure
                        | CursorReentryCase::ReentrantFailure
                        | CursorReentryCase::ReentrantSuccess
                        | CursorReentryCase::HookReplacement => {}
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("region")
        });
        let region = RenderId::new(1);
        let mut outer = HitTestResult::new();
        outer.add(
            HitTestEntry::new(region)
                .cursor(CursorIcon::Text)
                .mouse_annotation(MouseTrackerAnnotation::new(region, target)),
        );
        let event = hover(MOUSE, PointerKind::Mouse, Offset::new(5.0, 5.0), 1);
        let result = catch_unwind(AssertUnwindSafe(|| {
            lane.enter(|| tracker.update_with_motion(&event, PointerMotionKind::Hover, &outer));
        }));
        if failed.get() {
            let payload = result.expect_err("publication resumes after committed work");
            assert_eq!(
                payload.downcast_ref::<&str>(),
                Some(&if case == CursorReentryCase::CompetingFailure {
                    "cursor enter first failure"
                } else {
                    "cursor publication failure"
                })
            );
            failed.set(false);
            lane.enter(|| tracker.update_with_motion(&event, PointerMotionKind::Hover, &outer));
            assert_eq!(
                observed.borrow().len(),
                2,
                "identical state must retry failed publication"
            );
        } else {
            assert!(result.is_ok());
        }
        let pointer = PointerId::try_from(MOUSE).expect("pointer");
        match case {
            CursorReentryCase::Arrow => {
                assert_eq!(*observed.borrow(), [("old", pointer, CursorIcon::Default)]);
                assert_eq!(
                    icon(&tracker.device_cursor(device(MOUSE))),
                    CursorIcon::Default
                );
            }
            CursorReentryCase::SameCursor => assert_eq!(
                *observed.borrow(),
                [("old", pointer, CursorIcon::Text)],
                "new observation must deliver an unpublished identical cursor"
            ),
            CursorReentryCase::OtherDevice => assert_eq!(
                *observed.borrow(),
                [(
                    "old",
                    PointerId::try_from(PEN).expect("pointer"),
                    CursorIcon::Default
                )],
                "new window observation from another device wins"
            ),
            CursorReentryCase::Replacement => {
                assert_eq!(*observed.borrow(), [("new", pointer, CursorIcon::Text)]);
            }
            CursorReentryCase::HookReentry => assert_eq!(
                *observed.borrow(),
                [
                    ("old", pointer, CursorIcon::Text),
                    ("new", pointer, CursorIcon::Text)
                ],
                "old success cannot acknowledge replacement debt"
            ),
            CursorReentryCase::Close => assert!(
                observed.borrow().is_empty(),
                "closed owner cannot publish cursor"
            ),
            CursorReentryCase::Failure
            | CursorReentryCase::ReentrantFailure
            | CursorReentryCase::CompetingFailure => {}
            CursorReentryCase::ReentrantSuccess | CursorReentryCase::HookReplacement => {
                assert_eq!(*observed.borrow(), [("old", pointer, CursorIcon::Text)]);
                lane.enter(|| {
                    tracker.update_with_motion(
                        &event,
                        PointerMotionKind::Hover,
                        &cursor_path(&[Some(CursorIcon::Text)]),
                    );
                });
                assert_eq!(
                    *observed.borrow(),
                    [
                        ("old", pointer, CursorIcon::Text),
                        (
                            if case == CursorReentryCase::HookReplacement {
                                "new"
                            } else {
                                "old"
                            },
                            pointer,
                            CursorIcon::Text
                        )
                    ],
                    "old successful publication cannot clear newly accepted debt"
                );
            }
        }
        if case != CursorReentryCase::Close {
            let published = observed.borrow().len();
            let source = if case == CursorReentryCase::OtherDevice {
                PEN
            } else {
                MOUSE
            };
            let cursor = if matches!(
                case,
                CursorReentryCase::Arrow | CursorReentryCase::OtherDevice
            ) {
                CursorIcon::Default
            } else {
                CursorIcon::Text
            };
            lane.enter(|| {
                tracker.update_with_motion(
                    &hover(source, PointerKind::Mouse, Offset::new(7.0, 7.0), 3),
                    PointerMotionKind::Hover,
                    &cursor_path(&[Some(cursor)]),
                );
            });
            assert_eq!(
                observed.borrow().len(),
                published,
                "healthy unchanged motion does not duplicate a publication"
            );
        }
        tracker.clear_cursor_change_callback();
    }
}

fn ambient_refresh_preserves_the_latest_physical_cursor_owner() {
    let tracker = MouseTracker::new();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let callback_log = Rc::clone(&observed);
    tracker.set_cursor_change_callback(Rc::new(move |pointer, cursor| {
        callback_log.borrow_mut().push((pointer.id, icon(cursor)));
    }));
    let mouse_at = Offset::new(5.0, 5.0);
    let pen_at = Offset::new(15.0, 15.0);
    let text = cursor_path(&[Some(CursorIcon::Text)]);
    let arrow = cursor_path(&[Some(CursorIcon::Default)]);
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, mouse_at, 1),
        PointerMotionKind::Hover,
        &text,
    );
    tracker.update_with_motion(
        &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, pen_at, 2),
        PointerMotionKind::Hover,
        &arrow,
    );
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, mouse_at, 3),
        PointerMotionKind::Hover,
        &text,
    );
    let count = observed.borrow().len();
    tracker.refresh_devices(None, |_, position, _| {
        if position == mouse_at {
            text.clone()
        } else {
            arrow.clone()
        }
    });
    assert_eq!(
        observed.borrow().last(),
        Some(&(PointerId::try_from(MOUSE).expect("mouse"), CursorIcon::Text)),
        "unchanged ambient probes cannot transfer the window cursor to BTree's unrelated last source"
    );
    assert_eq!(
        observed.borrow().len(),
        count,
        "unchanged ambient geometry must not republish cursor"
    );
    tracker.refresh_devices(None, |_, _, _| arrow.clone());
    assert_eq!(
        observed.borrow().last(),
        Some(&(
            PointerId::try_from(MOUSE).expect("mouse"),
            CursorIcon::Default
        )),
        "layout may change the current physical owner's cursor"
    );
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, mouse_at, 4),
        PointerMotionKind::Hover,
        &text,
    );
    tracker.remove_device(device(MOUSE));
    assert_eq!(
        observed.borrow().last(),
        Some(&(
            PointerId::try_from(MOUSE).expect("mouse"),
            CursorIcon::Default
        )),
        "removing the owner deliberately resets to arrow rather than another source"
    );
    let count = observed.borrow().len();
    tracker.refresh_devices(None, |_, _, _| text.clone());
    assert_eq!(
        observed.borrow().len(),
        count,
        "remaining stationary sources cannot acquire absent cursor ownership"
    );
    tracker.update_with_motion(
        &hover(PEN, PointerKind::Pen { tool: PenTool::Tip }, pen_at, 5),
        PointerMotionKind::Hover,
        &text,
    );
    assert_eq!(
        observed.borrow().last(),
        Some(&(PointerId::try_from(PEN).expect("pen"), CursorIcon::Text)),
        "fresh physical motion acquires ownership after removal"
    );
    tracker.clear_cursor_change_callback();
}

fn ambient_probe_cannot_replace_reentrant_physical_observation(moved: bool, retirement: u8) {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let regions = Log::default();
    let initial = lane.enter(|| logging_region(&handle, "initial", &regions));
    let fresh = lane.enter(|| logging_region(&handle, "fresh", &regions));
    let stale = lane.enter(|| logging_region(&handle, "stale", &regions));
    let make_path = |id, target, cursor| {
        let mut result = HitTestResult::new();
        let id = RenderId::new(id);
        result.add(
            HitTestEntry::new(id)
                .mouse_annotation(MouseTrackerAnnotation::new(id, target))
                .cursor(cursor),
        );
        result
    };
    let initial_path = make_path(51, initial, CursorIcon::Text);
    let fresh_path = make_path(52, fresh, CursorIcon::Pointer);
    let stale_path = make_path(53, stale, CursorIcon::Crosshair);
    let original_position = Offset::new(5.0, 5.0);
    let fresh_position = if moved {
        Offset::new(25.0, 25.0)
    } else {
        original_position
    };
    let observed = Rc::new(RefCell::new(Vec::new()));
    let callback_log = Rc::clone(&observed);
    tracker.set_cursor_change_callback(Rc::new(move |_, cursor| {
        callback_log.borrow_mut().push(icon(cursor));
    }));
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, original_position, 1),
            PointerMotionKind::Hover,
            &initial_path,
        );
        take(&regions);
        tracker.refresh_devices(None, |_, position, _| {
            assert_eq!(
                position, original_position,
                "probe uses its admitted snapshot"
            );
            match retirement {
                0 => {}
                1 => tracker.remove_device(device(MOUSE)),
                2 => tracker.dispatch_window_left(),
                _ => unreachable!("fixture retirement"),
            }
            tracker.update_with_motion(
                &hover(MOUSE, PointerKind::Mouse, fresh_position, 2),
                PointerMotionKind::Hover,
                &fresh_path,
            );
            stale_path.clone()
        });
        assert_eq!(tracker.device_position(device(MOUSE)), Some(fresh_position));
        assert_eq!(
            icon(&tracker.device_cursor(device(MOUSE))),
            CursorIcon::Pointer,
            "stale probe cannot overwrite a newer physical observation, even at the same position"
        );
        assert_eq!(observed.borrow().last(), Some(&CursorIcon::Pointer));
        let transitions = take(&regions);
        assert!(transitions.iter().any(|entry| entry == "enter fresh 2"));
        assert!(
            transitions.iter().all(|entry| !entry.contains("stale")),
            "discarded probe must not publish stale region transitions: {transitions:?}"
        );
        tracker.refresh_devices(None, |_, position, _| {
            assert_eq!(position, fresh_position);
            fresh_path.clone()
        });
        assert!(
            take(&regions).is_empty(),
            "fresh hover state remains committed"
        );
    });
    tracker.clear_cursor_change_callback();
}

fn ambient_batch_delivers_accepted_regions_before_later_probe_reentry(
    exit_failure: bool,
    probe_failure: bool,
) {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let old_hovered = Rc::new(Cell::new(false));
    let transient_hovered = Rc::new(Cell::new(false));
    let fresh_hovered = Rc::new(Cell::new(false));
    let sibling_hovered = Rc::new(Cell::new(false));
    let fail_exit = Rc::new(Cell::new(exit_failure));
    let region = |name: &'static str, hovered: &Rc<Cell<bool>>, may_fail: bool| {
        let (entered, exited) = (log.clone(), log.clone());
        let (enter_state, exit_state) = (hovered.clone(), hovered.clone());
        let fail = fail_exit.clone();
        handle
            .register_mouse_region(MouseRegionCallbacks {
                on_enter: Some(Rc::new(move |_, _| {
                    enter_state.set(true);
                    entered.borrow_mut().push(format!("enter {name}"));
                })),
                on_exit: Some(Rc::new(move |_, _| {
                    exit_state.set(false);
                    exited.borrow_mut().push(format!("exit {name}"));
                    assert!(!(may_fail && fail.get()), "earlier ambient exit failure");
                })),
                ..MouseRegionCallbacks::default()
            })
            .expect("region")
    };
    lane.enter(|| {
        let old = path(&[(71, region("Old", &old_hovered, true))]);
        let transient = path(&[(72, region("Transient", &transient_hovered, false))]);
        let fresh = path(&[(73, region("Fresh", &fresh_hovered, false))]);
        let sibling = path(&[(74, region("Sibling", &sibling_hovered, false))]);
        let original_position = Offset::new(5.0, 5.0);
        let sibling_position = Offset::new(15.0, 15.0);
        let fresh_position = Offset::new(25.0, 25.0);
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, original_position, 1),
            PointerMotionKind::Hover,
            &old,
        );
        tracker.update_with_motion(
            &hover(
                PEN,
                PointerKind::Pen { tool: PenTool::Tip },
                sibling_position,
                2,
            ),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
        assert_eq!(take(&log), ["enter Old"]);
        let result = catch_unwind(AssertUnwindSafe(|| {
            tracker.refresh_devices(None, |_, position, _| {
                if position == original_position {
                    transient.clone()
                } else {
                    assert_eq!(position, sibling_position);
                    tracker.update_with_motion(
                        &hover(MOUSE, PointerKind::Mouse, fresh_position, 3),
                        PointerMotionKind::Hover,
                        &fresh,
                    );
                    assert!(!probe_failure, "later ambient probe failure");
                    sibling.clone()
                }
            });
        }));
        if exit_failure || probe_failure {
            assert_eq!(
                result
                    .expect_err("ambient failure propagates")
                    .downcast_ref::<&str>(),
                Some(&if exit_failure {
                    "earlier ambient exit failure"
                } else {
                    "later ambient probe failure"
                }),
                "first accepted notification failure remains authoritative"
            );
        } else {
            result.expect("healthy refresh");
        }
        let mut expected = vec![
            "exit Old",
            "enter Transient",
            "exit Transient",
            "enter Fresh",
        ];
        if !probe_failure {
            expected.push("enter Sibling");
        }
        assert_eq!(
            take(&log),
            expected,
            "committed A notification debt precedes a later B probe's physical reentry"
        );
        assert!(!old_hovered.get(), "outgoing Old exit remains deliverable");
        assert!(
            !transient_hovered.get(),
            "obsolete Transient enter cannot follow newer exit"
        );
        assert!(fresh_hovered.get());
        assert_eq!(sibling_hovered.get(), !probe_failure);
        fail_exit.set(false);
        tracker.refresh_devices(None, |_, position, _| {
            if position == fresh_position {
                fresh.clone()
            } else {
                assert_eq!(position, sibling_position);
                sibling.clone()
            }
        });
        assert_eq!(
            take(&log),
            if probe_failure {
                vec!["enter Sibling"]
            } else {
                Vec::new()
            },
            "healthy recovery delivers sibling work without duplicate A transitions"
        );
        assert!(!old_hovered.get() && !transient_hovered.get());
        assert!(fresh_hovered.get() && sibling_hovered.get());
    });
}

fn ambient_batch_orders_region_debt_before_probe_reentry() {
    ambient_batch_delivers_accepted_regions_before_later_probe_reentry(false, false);
}

fn ambient_batch_exit_failure_preserves_sibling_delivery() {
    ambient_batch_delivers_accepted_regions_before_later_probe_reentry(true, false);
}

fn ambient_batch_probe_failure_preserves_newer_hover() {
    ambient_batch_delivers_accepted_regions_before_later_probe_reentry(false, true);
}

fn ambient_batch_competing_failures_preserve_notification_authority() {
    ambient_batch_delivers_accepted_regions_before_later_probe_reentry(true, true);
}

fn ambient_probe_preserves_reentrant_motion() {
    ambient_probe_cannot_replace_reentrant_physical_observation(true, 0);
}

fn ambient_probe_preserves_same_position_reentry() {
    ambient_probe_cannot_replace_reentrant_physical_observation(false, 0);
}

fn ambient_probe_preserves_removed_and_readmitted_source() {
    ambient_probe_cannot_replace_reentrant_physical_observation(false, 1);
}

fn ambient_probe_preserves_left_and_readmitted_source() {
    ambient_probe_cannot_replace_reentrant_physical_observation(false, 2);
}

/// A refresh made inside the hit test of another one reads newer trees, so what it found stands
/// and the outer answer is dropped.
fn a_refresh_inside_the_probe_of_another_stands() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    lane.enter(|| {
        let fresh = path(&[(52, logging_region(&handle, "fresh", &log))]);
        let stale = path(&[(53, logging_region(&handle, "stale", &log))]);
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(5.0, 5.0), 1),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
        tracker.refresh_devices(None, |_, _, _| {
            tracker.refresh_devices(None, |_, _, _| fresh.clone());
            stale.clone()
        });
    });
    assert_eq!(take(&log), ["enter fresh 2"]);
}

fn removed_cursor_owner_failure_keeps_default_publication_deliverable() {
    let tracker = MouseTracker::new();
    let failed = Rc::new(Cell::new(false));
    let callback_failed = Rc::clone(&failed);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let callback_log = Rc::clone(&observed);
    tracker.set_cursor_change_callback(Rc::new(move |pointer, cursor| {
        callback_log.borrow_mut().push((pointer.id, icon(cursor)));
        assert!(
            !(icon(cursor) == CursorIcon::Default && callback_failed.get()),
            "removed owner cursor failure"
        );
    }));
    tracker.update_with_motion(
        &hover(MOUSE, PointerKind::Mouse, Offset::new(5.0, 5.0), 1),
        PointerMotionKind::Hover,
        &cursor_path(&[Some(CursorIcon::Text)]),
    );
    failed.set(true);
    let payload = catch_unwind(AssertUnwindSafe(|| tracker.remove_device(device(MOUSE))))
        .expect_err("default publication failure resumes after ownership withdrawal");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"removed owner cursor failure")
    );
    assert!(tracker.device_position(device(MOUSE)).is_none());
    failed.set(false);
    tracker.refresh_devices(None, |_, _, _| panic!("removed source must not be probed"));
    assert_eq!(
        *observed.borrow(),
        [
            (PointerId::try_from(MOUSE).expect("mouse"), CursorIcon::Text),
            (
                PointerId::try_from(MOUSE).expect("mouse"),
                CursorIcon::Default
            ),
            (
                PointerId::try_from(MOUSE).expect("mouse"),
                CursorIcon::Default
            )
        ],
        "ownerless default debt survives until successful publication"
    );
    let count = observed.borrow().len();
    tracker.refresh_devices(None, |_, _, _| panic!("removed source must not be probed"));
    assert_eq!(
        observed.borrow().len(),
        count,
        "successful default has no repeated debt"
    );
    tracker.clear_cursor_change_callback();
}

/// Local of a global point under `translate(100, 50) · rotate(90°) · scale(2)`:
/// forward maps local `(x, y)` to `(100 - 2y, 50 + 2x)`.
fn expected_local(global: (f64, f64)) -> (f64, f64) {
    ((global.1 - 50.0) / 2.0, (100.0 - global.0) / 2.0)
}

/// A delta has no translation: global `(dx, dy)` is local `(dy / 2, -dx / 2)`.
fn expected_local_delta(global: (f64, f64)) -> (f64, f64) {
    (global.1 / 2.0, -global.0 / 2.0)
}

fn assert_close(actual: (f64, f64), expected: (f64, f64), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-9 && (actual.1 - expected.1).abs() < 1e-9,
        "{what}: {actual:?} != {expected:?}"
    );
}

/// A hit path with one entry inside the rotated, scaled, translated subtree.
fn transformed_entry(entry: HitTestEntry) -> HitTestResult {
    let mut result = HitTestResult::new();
    result
        .with_paint_transform(Matrix4::translation(100.0, 50.0, 0.0), |result| {
            result.with_paint_transform(
                Matrix4::rotation_z(std::f64::consts::FRAC_PI_2),
                |result| {
                    result.with_paint_transform(Matrix4::scaling(2.0, 2.0, 1.0), |result| {
                        result.add(entry);
                    })
                },
            )
        })
        .flatten()
        .flatten()
        .expect("finite transforms are admitted");
    result
}

fn pointer_events_seen_locally(events: &[PointerEvent]) -> Vec<PointerEvent> {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let seen = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let sink = Rc::clone(&seen);
        let target = handle
            .register_pointer(move |dispatch| sink.borrow_mut().push(dispatch.local.clone()))
            .expect("register pointer");
        let result = transformed_entry(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        for event in events {
            result.dispatch(event);
        }
    });
    seen.take()
}

fn move_samples_are_localized() {
    let mut event = hover(MOUSE, PointerKind::Mouse, Offset::new(80.0, 70.0), 3);
    if let PointerEvent::Move(update) = &mut event {
        let coalesced = [(90.0, 60.0), (84.0, 66.0)].map(|(x, y)| {
            let mut sample = *update.current();
            sample.position = PointerPosition::try_new(flui_foundation::geometry::Point::new(x, y))
                .expect("finite historical position");
            sample
        });
        let mut predicted = *update.current();
        predicted.position =
            PointerPosition::try_new(flui_foundation::geometry::Point::new(76.0, 74.0))
                .expect("finite predicted position");
        *update = update
            .clone()
            .with_coalesced(coalesced.to_vec())
            .with_predicted(vec![predicted]);
    }
    let seen = pointer_events_seen_locally(&[event]);
    let [PointerEvent::Move(local)] = seen.as_slice() else {
        panic!("one localized move: {seen:?}");
    };
    let point = |state: &flui_interaction::events::PointerSample| {
        (state.position.get().x, state.position.get().y)
    };
    assert_close(
        point(local.current()),
        expected_local((80.0, 70.0)),
        "current",
    );
    assert_eq!(local.coalesced().len(), 2);
    assert_close(
        point(&local.coalesced()[0]),
        expected_local((90.0, 60.0)),
        "coalesced[0]",
    );
    assert_close(
        point(&local.coalesced()[1]),
        expected_local((84.0, 66.0)),
        "coalesced[1]",
    );
    assert_eq!(local.predicted().len(), 1);
    assert_close(
        point(&local.predicted()[0]),
        expected_local((76.0, 74.0)),
        "predicted",
    );
}

fn scroll_delta_is_localized_as_a_vector() {
    let pixels = PointerEvent::Scroll(ScrollEvent::new(
        PointerSource::new(
            PointerId::new(std::num::NonZeroU64::MIN),
            PointerKind::Mouse,
        ),
        flui_platform::EventTime::from_nanos(0),
        PointerPosition::try_new(flui_foundation::geometry::Point::new(80.0, 70.0))
            .expect("finite scroll position"),
        ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, 30.0).expect("finite pixel delta"),
    ));
    let mut lines = pixels.clone();
    if let PointerEvent::Scroll(scroll) = &mut lines {
        scroll.delta =
            ScrollDelta::try_new(ScrollUnit::Lines, 4.0, 0.0).expect("finite line delta");
    }
    let seen = pointer_events_seen_locally(&[pixels, lines]);
    let [PointerEvent::Scroll(pixels), PointerEvent::Scroll(lines)] = seen.as_slice() else {
        panic!("two localized scrolls: {seen:?}");
    };
    assert_close(
        (pixels.position.get().x, pixels.position.get().y),
        expected_local((80.0, 70.0)),
        "scroll position",
    );
    let delta = pixels.delta;
    assert_eq!(delta.unit(), ScrollUnit::Pixels, "pixel delta stays pixels");
    assert_close(
        (delta.x(), delta.y()),
        expected_local_delta((0.0, 30.0)),
        "pixel delta",
    );
    assert_eq!(
        lines.delta.unit(),
        ScrollUnit::Lines,
        "line delta stays lines"
    );
    assert_close((lines.delta.x(), lines.delta.y()), (4.0, 0.0), "line delta");
}

fn scroll_target_delta_is_localized_as_a_vector() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let seen = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let sink = Rc::clone(&seen);
        let target = handle
            .register_scroll(move |event| {
                sink.borrow_mut().push(*event);
                EventPropagation::Continue
            })
            .expect("register scroll");
        let result = transformed_entry(HitTestEntry::new(RenderId::new(1)).scroll_target(target));
        let event = ScrollEvent::new(
            PointerSource::new(
                PointerId::new(std::num::NonZeroU64::MIN),
                PointerKind::Mouse,
            ),
            flui_platform::EventTime::from_nanos(1_000),
            PointerPosition::try_new(flui_foundation::geometry::Point::new(80.0, 70.0))
                .expect("finite scroll position"),
            ScrollDelta::try_new(ScrollUnit::Pixels, 12.0, 0.0).expect("finite scroll delta"),
        )
        .with_modifiers(Modifiers::NONE);
        result.dispatch_scroll(&event);
    });
    let seen = seen.take();
    let [local] = seen.as_slice() else {
        panic!("one localized scroll: {seen:?}");
    };
    assert_close(
        (local.position.get().x, local.position.get().y),
        expected_local((80.0, 70.0)),
        "position",
    );
    assert_close(
        (local.delta.x(), local.delta.y()),
        expected_local_delta((12.0, 0.0)),
        "delta",
    );
    assert_eq!(local.delta.unit(), ScrollUnit::Pixels);
    assert_eq!(local.time, flui_platform::EventTime::from_nanos(1_000));
    assert_eq!(local.modifiers, Modifiers::NONE);
    assert_eq!(local.pointer.kind, PointerKind::Mouse);
}

fn perspective_vectors_follow_the_current_focal_and_preserve_counts() {
    use flui_foundation::geometry::Point;
    use flui_platform::{
        EventTime,
        input::pointer::{ScrollPhase, ScrollPrecision},
    };

    // Forward projection is (x, y) / (1 - x/2). Thus screen (0,2)
    // is local (0,2), and screen (1,2) is local (2/3,4/3).
    let forward = Matrix4::from([
        1.0, 0.0, 0.0, -0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    let pointer = PointerSource::new(
        PointerId::new(std::num::NonZeroU64::MIN),
        PointerKind::Mouse,
    );
    let position = |x, y| PointerPosition::try_new(Point::new(x, y)).expect("finite focal");
    let scroll = |unit, x, dx| {
        PointerEvent::Scroll(
            ScrollEvent::new(
                pointer,
                EventTime::from_nanos(77),
                position(x, 2.0),
                ScrollDelta::try_new(unit, dx, 0.0).expect("finite delta"),
            )
            .with_precision(ScrollPrecision::Precise)
            .with_phase(ScrollPhase::MomentumChanged)
            .with_modifiers(Modifiers::SHIFT),
        )
    };
    let pinch = |x| {
        PointerEvent::PanZoom(
            PanZoomEvent::new(
                pointer,
                EventTime::from_nanos(78),
                position(x, 2.0),
                PanZoomPhase::Update(
                    PanZoomTransform::try_new(1.25, 0.3).expect("finite cumulative transform"),
                ),
            )
            .with_modifiers(Modifiers::CONTROL),
        )
    };
    let events = [
        scroll(ScrollUnit::Pixels, 0.0, 1.0),
        scroll(ScrollUnit::Lines, 0.0, -2.0),
        scroll(ScrollUnit::Pages, 0.0, -3.0),
        pinch(0.0),
        pinch(2.0),
    ];
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let claimed = Rc::new(RefCell::new(Vec::new()));
    lane.enter(|| {
        let sink = seen.clone();
        let target = handle
            .register_pointer(move |dispatch| {
                sink.borrow_mut()
                    .push((dispatch.local.clone(), dispatch.global.clone()));
            })
            .expect("pointer target");
        let sink = claimed.clone();
        let claim = handle
            .register_scroll(move |event| {
                sink.borrow_mut().push(*event);
                EventPropagation::Continue
            })
            .expect("scroll claim");
        let mut result = HitTestResult::new();
        result
            .with_paint_transform(forward, |result| {
                result.add(
                    HitTestEntry::new(RenderId::new(1))
                        .pointer_target(target)
                        .scroll_target(claim),
                );
            })
            .expect("invertible projective plane");
        for event in &events {
            result.dispatch(event);
            if let PointerEvent::Scroll(scroll) = event {
                result.dispatch_scroll(scroll);
            }
        }
        // The focal is admitted; only the metric endpoint is on/beyond the
        // horizon, or overflows during finite-input endpoint addition.
        for (x, dx) in [
            (0.0, -2.0),
            (0.0, -3.0),
            (0.0, -2.0 + f64::EPSILON),
            (f64::MAX, f64::MAX),
        ] {
            let event = scroll(ScrollUnit::Pixels, x, dx);
            result.dispatch(&event);
            if let PointerEvent::Scroll(scroll) = event {
                result.dispatch_scroll(&scroll);
            }
        }
    });
    let seen = seen.borrow();
    assert_eq!(
        seen.len(),
        events.len(),
        "invalid metric endpoints are refused"
    );
    assert_eq!(
        claimed.borrow().len(),
        3,
        "claims share checked localization"
    );
    for (index, (local, global)) in seen.iter().enumerate() {
        assert_eq!(global, &events[index], "source provenance");
        match (local, global) {
            (PointerEvent::Scroll(local), PointerEvent::Scroll(global)) => {
                let expected = if index == 0 {
                    (2.0 / 3.0, -2.0 / 3.0)
                } else {
                    (global.delta.x(), global.delta.y())
                };
                assert_close(
                    (local.delta.x(), local.delta.y()),
                    expected,
                    "anchored pixels or source counts",
                );
                let mut metadata = *local;
                metadata.position = global.position;
                metadata.delta = global.delta;
                assert_eq!(&metadata, global, "scroll metadata");
                assert_eq!(
                    claimed.borrow()[index],
                    *local,
                    "claim and pointer localization agree"
                );
            }
            (PointerEvent::PanZoom(local), PointerEvent::PanZoom(global)) => {
                assert_eq!(
                    local.phase, global.phase,
                    "scale and rotation are dimensionless; only the focal localizes"
                );
                let expected = if index == 3 { (0.0, 2.0) } else { (1.0, 1.0) };
                let focal = local.position.get();
                assert_close((focal.x, focal.y), expected, "localized focal point");
                let mut metadata = *local;
                metadata.position = global.position;
                metadata.phase = global.phase;
                assert_eq!(&metadata, global, "pan metadata");
            }
            _ => panic!("same event family"),
        }
    }
}

/// Runs every row, then fails naming the rows that failed.
fn run_rows(table: &str, rows: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for &(name, case) in rows {
        if let Err(payload) = catch_unwind(case) {
            flui_foundation::panic::discard_payload(payload);
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{table} cases failed: {failures:?}");
}

#[test]
fn mouse_tracking_ordering_and_cursor_deferral() {
    run_rows(
        "mouse tracking",
        &[
            (
                "ambient batch orders accepted region debt",
                ambient_batch_orders_region_debt_before_probe_reentry,
            ),
            (
                "ambient batch exit failure keeps sibling delivery",
                ambient_batch_exit_failure_preserves_sibling_delivery,
            ),
            (
                "ambient batch probe failure keeps newer hover",
                ambient_batch_probe_failure_preserves_newer_hover,
            ),
            (
                "ambient batch competing failure authority",
                ambient_batch_competing_failures_preserve_notification_authority,
            ),
            (
                "ambient probe reentrant motion",
                ambient_probe_preserves_reentrant_motion,
            ),
            (
                "ambient probe same-position reentry",
                ambient_probe_preserves_same_position_reentry,
            ),
            (
                "ambient probe removed source readmission",
                ambient_probe_preserves_removed_and_readmitted_source,
            ),
            (
                "ambient probe window-left readmission",
                ambient_probe_preserves_left_and_readmitted_source,
            ),
            (
                "a refresh inside the probe of another stands",
                a_refresh_inside_the_probe_of_another_stands,
            ),
            (
                "ambient refresh preserves latest physical cursor owner",
                ambient_refresh_preserves_the_latest_physical_cursor_owner,
            ),
            (
                "removed cursor owner publication failure and recovery",
                removed_cursor_owner_failure_keeps_default_publication_deliverable,
            ),
            (
                "latest cursor observation, replacement and failure recovery",
                latest_cursor_publication_survives_reentry_replacement_and_failure,
            ),
            (
                "stationary device follows layout",
                stationary_device_follows_layout_without_duplicates,
            ),
            (
                "stationary device on an embedded surface follows layout",
                stationary_device_on_an_embedded_surface_follows_layout,
            ),
            (
                "a withdrawn surface exits and forgets its sources",
                a_withdrawn_surface_exits_and_forgets_its_sources,
            ),
            (
                "an embedded device swept by a window leave is not reprobed",
                an_embedded_device_swept_by_a_window_leave_is_not_reprobed,
            ),
            (
                "a window leave keeps the hover of a popup",
                a_window_leave_keeps_the_hover_of_a_popup,
            ),
            (
                "deferring cursor",
                deferring_child_shows_the_ancestor_cursor,
            ),
            ("no cursor request", path_without_requests_shows_the_arrow),
            (
                "hidden and image cursors",
                hidden_and_image_cursors_resolve_as_icons_do,
            ),
        ],
    );
}

#[test]
fn shared_region_exit_per_device() {
    run_rows(
        "shared region",
        &[
            (
                "shared region exits once per device",
                shared_region_exits_once_per_device,
            ),
            (
                "surfaces keep their regions apart under one render id",
                surfaces_keep_their_regions_apart_under_one_render_id,
            ),
        ],
    );
}

#[test]
fn hover_ends_when_its_source_leaves() {
    run_rows(
        "hover departure",
        &[
            ("pen leave", pen_leave_exits_its_hover),
            (
                "fallback source leave",
                fallback_source_leave_exits_its_hover,
            ),
            ("device removal", removed_device_exits_its_hover),
            ("window leave", window_leave_releases_the_regions_it_exits),
        ],
    );
}

#[test]
fn ambient_refresh_contains_each_device() {
    run_rows(
        "ambient refresh",
        &[
            (
                "refresh callback panic",
                refresh_callback_panic_reaches_every_device,
            ),
            (
                "refresh hit-test panic",
                refresh_hit_test_panic_keeps_the_device_for_the_next_refresh,
            ),
            (
                "probe and callback compete",
                refresh_preserves_the_first_failure_in_device_delivery_order,
            ),
        ],
    );
}

#[test]
fn released_region_destructor_reenters_tracker() {
    run_rows(
        "region release",
        &[
            (
                "region destructor reenters",
                region_destructor_may_reenter_the_tracker,
            ),
            (
                "capture failure and recovery",
                region_retirement_preserves_first_failure_and_recovers,
            ),
        ],
    );
}

#[test]
fn explicit_arrow_cursor_wins() {
    run_rows(
        "explicit arrow",
        &[
            (
                "explicit arrow cursor",
                explicit_arrow_overrides_an_ancestor_cursor,
            ),
            ("tracker explicit arrow", tracker_reports_the_explicit_arrow),
        ],
    );
}

#[test]
fn transformed_entry_receives_local_samples_and_deltas() {
    run_rows(
        "localization",
        &[
            ("move samples localized", move_samples_are_localized),
            (
                "perspective vectors and symbolic counts",
                perspective_vectors_follow_the_current_focal_and_preserve_counts,
            ),
            (
                "scroll delta localized",
                scroll_delta_is_localized_as_a_vector,
            ),
            (
                "scroll target delta localized",
                scroll_target_delta_is_localized_as_a_vector,
            ),
        ],
    );
}

/// Probes counted, answering `answer`: the refresh's hit test.
fn counting_probe(
    probes: &Cell<u32>,
    answer: HitTestResult,
) -> impl Fn(InputSurface, Offset, PointerKind) -> HitTestResult {
    move |_, _, _| {
        probes.set(probes.get() + 1);
        answer.clone()
    }
}

/// A refresh told the revision it last ran under, with no source moved since,
/// hit-tests nobody and changes no hover; another revision, or none, probes
/// every device again.
fn a_refresh_under_its_last_revision_probes_nobody() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let over = path(&[(1, region)]);
    let probes = Cell::new(0);
    let first = HitRevision::new(4);

    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &over,
        );
        tracker.refresh_devices(Some(first), counting_probe(&probes, over.clone()));
        assert_eq!(probes.get(), 1, "the move since the last refresh is probed");
        tracker.refresh_devices(Some(first), counting_probe(&probes, HitTestResult::new()));
        assert_eq!(probes.get(), 1, "an unchanged revision probes nobody");
        assert_eq!(take(&log), ["enter row 2"], "and the hover stands");

        tracker.refresh_devices(None, counting_probe(&probes, over.clone()));
        tracker.refresh_devices(None, counting_probe(&probes, over.clone()));
        assert_eq!(
            probes.get(),
            3,
            "no revision promises nothing: every refresh probes"
        );

        tracker.refresh_devices(Some(first), counting_probe(&probes, over.clone()));
        tracker.refresh_devices(
            Some(HitRevision::new(5)),
            counting_probe(&probes, HitTestResult::new()),
        );
    });
    assert_eq!(probes.get(), 5, "a new revision probes again");
    assert_eq!(take(&log), ["exit row 2"], "and follows what moved");
}

/// A move between two refreshes under one revision makes the second probe: the
/// move's own hit test may have read a tree the frame no longer held.
fn a_move_since_the_last_refresh_is_probed_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let over = path(&[(1, region)]);
    let probes = Cell::new(0);
    let revision = Some(HitRevision::new(9));
    let at = Offset::new(10.0, 10.0);

    lane.enter(|| {
        tracker.refresh_devices(revision, counting_probe(&probes, over.clone()));
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, at, 1),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
        tracker.refresh_devices(revision, counting_probe(&probes, over.clone()));
    });
    assert_eq!(probes.get(), 1, "the device that moved in is probed once");
    assert_eq!(
        take(&log),
        ["enter row 2"],
        "the refresh corrects a move that read no tree"
    );
}

/// A refresh whose hit test failed is run again under the same revision, so
/// the failed device's hover is retried.
fn a_failed_refresh_is_run_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let revision = Some(HitRevision::new(1));
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
    });
    catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| tracker.refresh_devices(revision, |_, _, _| panic!("hit test failed")));
    }))
    .expect_err("the hit-test panic resumes after the refresh");

    let over = path(&[(1, region)]);
    lane.enter(|| tracker.refresh_devices(revision, |_, _, _| over.clone()));
    assert_eq!(take(&log), ["enter row 2"], "the failed device is retried");
}

/// Registering or dropping an annotation makes the next refresh probe: a
/// dropped region still on the path is entered again under the same revision.
fn an_annotation_change_is_probed_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let over = path(&[(1, region)]);
    let revision = Some(HitRevision::new(2));
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &over,
        );
        tracker.refresh_devices(revision, |_, _, _| over.clone());
        tracker.unregister_annotation(RenderId::new(1));
        tracker.refresh_devices(revision, |_, _, _| over.clone());
    });
    assert_eq!(
        take(&log),
        ["enter row 2", "enter row 2"],
        "the dropped region is entered again on the next refresh"
    );
}

/// A refresh its caller forgets (its hit tests answered only in part) is run
/// again under the same revision, and the one after it holds.
fn a_forgotten_refresh_is_run_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let over = path(&[(1, region)]);
    let probes = Cell::new(0);
    let revision = Some(HitRevision::new(3));
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &HitTestResult::new(),
        );
        tracker.refresh_devices(revision, counting_probe(&probes, HitTestResult::new()));
        tracker.forget_refresh();
        tracker.refresh_devices(revision, counting_probe(&probes, over.clone()));
        tracker.refresh_devices(revision, counting_probe(&probes, HitTestResult::new()));
    });
    assert_eq!(probes.get(), 2, "the forgotten refresh only is run again");
    assert_eq!(take(&log), ["enter row 2"], "and corrects the hover");
}

/// A region registered between two refreshes under one revision makes the
/// second refresh probe, though the revision is the same.
fn a_registered_annotation_is_probed_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let handle = lane.dispatch_handle();
    let tracker = MouseTracker::new();
    let log = Log::default();
    let region = lane.enter(|| logging_region(&handle, "row", &log));
    let over = path(&[(1, region.clone())]);
    let probes = Cell::new(0);
    let revision = Some(HitRevision::new(6));
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &over,
        );
        tracker.refresh_devices(revision, counting_probe(&probes, over.clone()));
        tracker.register_annotation(MouseTrackerAnnotation::new(RenderId::new(1), region));
        tracker.refresh_devices(revision, counting_probe(&probes, over.clone()));
    });
    assert_eq!(probes.get(), 2, "the registration is probed");
}

/// A cursor publication its callback has not taken is owed: a refresh under
/// the last revision still probes, until a callback takes it. With no
/// callback, nothing is owed.
///
/// Red-check: skip under the last revision with a publication owed, and the
/// new callback never hears of the cursor.
/// ```diff
/// src/pointer/mouse_tracker.rs
/// -            if revision.is_some() && inner.refreshed_at == revision && !cursor_owed {
/// +            let _ = cursor_owed;
/// +            if revision.is_some() && inner.refreshed_at == revision {
/// ```
fn an_owed_cursor_is_probed_again() {
    let lane = InteractionLane::try_new().expect("lane");
    let tracker = MouseTracker::new();
    let probes = Cell::new(0);
    let revision = Some(HitRevision::new(8));
    let text = cursor_path(&[Some(CursorIcon::Text)]);
    lane.enter(|| {
        tracker.update_with_motion(
            &hover(MOUSE, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
            PointerMotionKind::Hover,
            &text,
        );
        tracker.refresh_devices(revision, counting_probe(&probes, text.clone()));
        tracker.refresh_devices(revision, counting_probe(&probes, text.clone()));
    });
    assert_eq!(probes.get(), 1, "with no callback, no publication is owed");

    let shown = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&shown);
    let refused = Cell::new(false);
    tracker.set_cursor_change_callback(Rc::new(move |_, cursor| {
        assert!(refused.replace(true), "the first publication fails");
        sink.borrow_mut().push(icon(cursor));
    }));
    catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| tracker.refresh_devices(revision, counting_probe(&probes, text.clone())));
    }))
    .expect_err("the callback's panic resumes after the refresh");
    assert_eq!(probes.get(), 2, "a new callback is owed the cursor");

    lane.enter(|| {
        tracker.refresh_devices(revision, counting_probe(&probes, text.clone()));
        tracker.refresh_devices(revision, counting_probe(&probes, text.clone()));
    });
    assert_eq!(
        probes.get(),
        3,
        "a failed publication is owed until one lands"
    );
    assert_eq!(*shown.borrow(), [CursorIcon::Text]);
}

/// A publication owed for the cursor of a removed device is paid with the
/// arrow and no probe: a refresh under the last revision probes nobody, and
/// the device still there keeps the hover it had.
///
/// Red-check: owe a probe for any owed publication, and the refresh probes
/// the device that stayed.
/// ```diff
/// src/pointer/mouse_tracker.rs
/// -                && inner.cursor_change_callback.is_some()
/// -                && inner.cursor_owner.physical_source().is_some();
/// +                && inner.cursor_change_callback.is_some();
/// ```
fn a_removed_owners_cursor_is_paid_without_a_probe() {
    let lane = InteractionLane::try_new().expect("lane");
    let tracker = MouseTracker::new();
    let probes = Cell::new(0);
    let revision = Some(HitRevision::new(9));
    let text = cursor_path(&[Some(CursorIcon::Text)]);
    lane.enter(|| {
        for pointer in [MOUSE + 1, MOUSE] {
            tracker.update_with_motion(
                &hover(pointer, PointerKind::Mouse, Offset::new(10.0, 10.0), 1),
                PointerMotionKind::Hover,
                &text,
            );
        }
        tracker.refresh_devices(revision, counting_probe(&probes, text.clone()));
    });
    assert_eq!(probes.get(), 2);

    let shown = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&shown);
    let refused = Rc::new(Cell::new(false));
    let first = Rc::clone(&refused);
    tracker.set_cursor_change_callback(Rc::new(move |_, cursor| {
        assert!(first.replace(true), "the first publication fails");
        sink.borrow_mut().push(icon(cursor));
    }));
    catch_unwind(AssertUnwindSafe(|| {
        lane.enter(|| tracker.remove_device(device(MOUSE)));
    }))
    .expect_err("the arrow's first publication fails");
    assert!(refused.get(), "the removal published the arrow");

    lane.enter(|| tracker.refresh_devices(revision, counting_probe(&probes, text.clone())));
    assert_eq!(probes.get(), 2, "the owed arrow needs no probe");
    assert_eq!(*shown.borrow(), [CursorIcon::Default]);
}

#[test]
fn a_refresh_holds_while_its_revision_does() {
    run_rows(
        "refresh revision",
        &[
            (
                "an unchanged revision probes nobody",
                a_refresh_under_its_last_revision_probes_nobody,
            ),
            (
                "a move since the last refresh is probed",
                a_move_since_the_last_refresh_is_probed_again,
            ),
            ("a failed refresh runs again", a_failed_refresh_is_run_again),
            (
                "an annotation change is probed",
                an_annotation_change_is_probed_again,
            ),
            (
                "a forgotten refresh runs again",
                a_forgotten_refresh_is_run_again,
            ),
            (
                "a registered annotation is probed",
                a_registered_annotation_is_probed_again,
            ),
            ("an owed cursor is probed", an_owed_cursor_is_probed_again),
            (
                "a removed owner's cursor is paid without a probe",
                a_removed_owners_cursor_is_paid_without_a_probe,
            ),
        ],
    );
}
