//! The Android motion translation (`input::android::motion`) over plain
//! `MotionEvent` facts: what the backend delivers for pens, touchpads and
//! touches on every host, without a device.

use std::time::Duration;

use crate::input::android::motion::{
    AndroidMotion, Axes, DeviceCapabilities, DeviceDiscovery, EXIT_GRACE, Motion, MotionAction,
    PointerFacts, SOURCE_MOUSE, SOURCE_MOUSE_RELATIVE, SOURCE_TOUCHPAD, SOURCE_TOUCHSCREEN, Tool,
    axis, button, native_buttons, native_device, native_sensors, needs_device_query, pen_angles,
    pointer_kind, touch_exploration,
};
use crate::input::assembly::{Assembled, ContactRegistry, NativeCancel, NativeClock, PenAngles};
use crate::version::gate::android::AndroidApi;
use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::EventTime;
use flui_platform::PlatformInput;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{
    CancelReason, MotionAcceleration, PanZoomPhase, PenTool, PointerButton, PointerButtons,
    PointerEvent, PointerKind, ScrollDelta, ScrollEvent, ScrollPhase, ScrollPrecision,
};
use web_time::Instant;

/// `InputDevice.SOURCE_STYLUS`.
const SOURCE_STYLUS: u32 = 0x0000_4002;
/// Physical pixels per logical pixel.
const SCALE: DevicePixelRatio = match DevicePixelRatio::try_new(2.0) {
    Some(ratio) => ratio,
    None => panic!("BUG: 2 is a ratio a screen can have"),
};

/// A device whose motion ranges report every sensor axis.
fn sensing(source: u32) -> DeviceDiscovery {
    DeviceDiscovery::Present {
        capabilities: DeviceCapabilities::new(source, axis::SENSORS),
        replaced: false,
    }
}

fn at(x: f32, y: f32) -> Axes {
    Axes {
        x,
        y,
        ..Axes::default()
    }
}

fn pointer(id: i32, tool: Tool, axes: Axes) -> PointerFacts<'static> {
    PointerFacts {
        id,
        tool,
        axes,
        history: &[],
    }
}

/// A decoder of events already on the event timeline.
fn decoder() -> AndroidMotion {
    AndroidMotion::with_registry(
        ContactRegistry::new(NativeClock::epoch_only()),
        AndroidApi::from_level(34),
    )
}

/// A decoder fed events of one device, each at its own millisecond unless
/// told otherwise, all received at one wall-clock instant.
struct Feed {
    motion: AndroidMotion,
    now: Instant,
    /// Whether the system configured the device again since the last event.
    reconfigured: bool,
}

impl Feed {
    fn new() -> Self {
        Self {
            motion: decoder(),
            now: Instant::now(),
            reconfigured: false,
        }
    }

    fn event(
        &mut self,
        source: u32,
        action: MotionAction,
        ms: u64,
        buttons: u32,
        pointers: &[PointerFacts<'_>],
    ) -> Assembled {
        let mut found = sensing(source);
        if let DeviceDiscovery::Present { replaced, .. } = &mut found {
            *replaced = std::mem::take(&mut self.reconfigured);
        }
        self.motion.decode(
            &Motion {
                device: 4,
                source,
                action,
                action_index: 0,
                action_button: if matches!(
                    action,
                    MotionAction::ButtonPress | MotionAction::ButtonRelease
                ) {
                    buttons
                } else {
                    0
                },
                buttons,
                canceled: false,
                modifiers: Modifiers::NONE,
                time: Some(EventTime::from_nanos(ms * 1_000_000)),
                pointers,
            },
            SCALE,
            &|_, _| None,
            found,
            self.now,
        )
    }

    fn pen(&mut self, action: MotionAction, ms: u64, axes: Axes) -> Assembled {
        self.event(
            SOURCE_STYLUS,
            action,
            ms,
            0,
            &[pointer(0, Tool::Stylus, axes)],
        )
    }

    fn touchpad(&mut self, action: MotionAction, ms: u64, axes: &[Axes]) -> Assembled {
        let pointers: Vec<_> = axes
            .iter()
            .enumerate()
            .map(|(id, axes)| pointer(i32::try_from(id).expect("two fingers"), Tool::Finger, *axes))
            .collect();
        self.event(SOURCE_MOUSE, action, ms, 0, &pointers)
    }
}

/// `events` as verbs with their pointer ids, device and capability events
/// left out.
fn verbs(events: &[PlatformInput]) -> Vec<String> {
    events
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .filter_map(|event| {
            Some(match event {
                PointerEvent::Enter(signal) => format!("enter {}", signal.pointer.id.get()),
                PointerEvent::Leave(signal) => format!("leave {}", signal.pointer.id.get()),
                PointerEvent::Move(movement) => format!("move {}", movement.pointer.id.get()),
                PointerEvent::Down(press) => format!("down {}", press.pointer.id.get()),
                PointerEvent::Up(release) => format!("up {}", release.pointer.id.get()),
                PointerEvent::Cancel(cancel) => format!("cancel {}", cancel.pointer.id.get()),
                PointerEvent::Scroll(scroll) => format!(
                    "scroll {} {:?} {} {}",
                    scroll.pointer.id.get(),
                    scroll.phase,
                    scroll.delta.x(),
                    scroll.delta.y()
                ),
                PointerEvent::PanZoom(gesture) => match gesture.phase {
                    PanZoomPhase::Start => format!("panzoom {} start", gesture.pointer().id.get()),
                    PanZoomPhase::Update(transform) => format!(
                        "panzoom {} scale {}",
                        gesture.pointer().id.get(),
                        transform.scale()
                    ),
                    PanZoomPhase::End => format!("panzoom {} end", gesture.pointer().id.get()),
                    _ => format!("panzoom {} other", gesture.pointer().id.get()),
                },
                _ => return None,
            })
        })
        .collect()
}

/// Android ends a hover with an exit at the instant the pen touches and
/// starts it again when it lifts: the pen keeps one identity from hover
/// through contact and back, with no leave and no second enter.
fn a_pen_keeps_its_identity_from_hover_through_contact() {
    let mut feed = Feed::new();
    let mut events = feed.pen(MotionAction::HoverEnter, 1, at(10.0, 10.0));
    events.extend(feed.pen(MotionAction::HoverMove, 2, at(12.0, 10.0)));
    events.extend(feed.pen(MotionAction::HoverExit, 3, at(12.0, 10.0)));
    events.extend(feed.pen(MotionAction::Down, 3, at(12.0, 10.0)));
    events.extend(feed.pen(MotionAction::Up, 4, at(12.0, 10.0)));
    events.extend(feed.pen(MotionAction::HoverEnter, 4, at(12.0, 10.0)));
    assert_eq!(
        verbs(&events),
        ["enter 1", "move 1", "down 1", "up 1", "move 1"]
    );
}

/// A stroke Samsung renames because the pen's side button is held is a
/// stroke with that button, whether the button was down before the pen or is
/// pressed and let go in the middle; its cancel is a cancel.
fn a_samsung_pen_draws_with_its_side_button_held() {
    let held = |feed: &mut Feed, code, ms| {
        feed.event(
            SOURCE_STYLUS,
            MotionAction::from_code(code),
            ms,
            button::STYLUS_PRIMARY,
            &[pointer(0, Tool::Stylus, at(10.0 + ms as f32, 10.0))],
        )
    };
    let mut feed = Feed::new();
    let mut events = held(&mut feed, 211, 1);
    let Some(PointerEvent::Down(press)) = events.iter().find_map(|event| {
        event
            .as_pointer()
            .filter(|event| matches!(event, PointerEvent::Down(_)))
    }) else {
        panic!("the renamed down presses: {events:?}");
    };
    assert!(press.buttons().contains(PointerButton::SECONDARY));
    events.extend(held(&mut feed, 213, 2));
    events.extend(held(&mut feed, 212, 3));
    let mut plain = Feed::new();
    let mut ordinary = plain.pen(MotionAction::Down, 1, at(11.0, 10.0));
    ordinary.extend(plain.pen(MotionAction::Move, 2, at(12.0, 10.0)));
    ordinary.extend(plain.pen(MotionAction::Up, 3, at(13.0, 10.0)));
    assert_eq!(verbs(&events), verbs(&ordinary));

    let mut events = feed.pen(MotionAction::from_code(0), 4, at(1.0, 1.0));
    events.extend(held(&mut feed, 211, 5));
    events.extend(held(&mut feed, 213, 6));
    events.extend(feed.pen(MotionAction::from_code(0), 7, at(1.0, 1.0)));
    events.extend(feed.pen(MotionAction::from_code(1), 8, at(1.0, 1.0)));
    let verbs_of = verbs(&events);
    assert_eq!(
        (
            verbs_of
                .iter()
                .filter(|verb| verb.starts_with("down"))
                .count(),
            verbs_of
                .iter()
                .filter(|verb| verb.starts_with("up"))
                .count(),
        ),
        (1, 1),
        "{verbs_of:?}"
    );

    let mut events = held(&mut feed, 211, 9);
    events.extend(held(&mut feed, 214, 10));
    assert!(
        verbs(&events).iter().any(|verb| verb.starts_with("cancel")),
        "{events:?}"
    );
}

/// An exit no press continues is a leave: delivered by the next event, or
/// at the end of an owner turn once [`EXIT_GRACE`] has passed, never before.
fn an_exit_no_press_continues_is_a_leave() {
    let mut feed = Feed::new();
    feed.pen(MotionAction::HoverEnter, 1, at(10.0, 10.0));
    assert!(
        feed.pen(MotionAction::HoverExit, 2, at(10.0, 10.0))
            .is_empty()
    );
    let early = feed.now + EXIT_GRACE.saturating_sub(Duration::from_millis(1));
    assert!(
        feed.motion.finish_drain(early).is_empty(),
        "held through the grace"
    );
    assert_eq!(
        verbs(&feed.motion.finish_drain(feed.now + EXIT_GRACE)),
        ["leave 1"]
    );
    assert!(
        feed.motion
            .finish_drain(feed.now + EXIT_GRACE * 2)
            .is_empty()
    );

    // A press at another instant does not continue the exit before it.
    let mut feed = Feed::new();
    feed.pen(MotionAction::HoverEnter, 1, at(10.0, 10.0));
    feed.pen(MotionAction::HoverExit, 2, at(10.0, 10.0));
    assert_eq!(
        verbs(&feed.pen(MotionAction::Down, 9, at(10.0, 10.0))),
        ["leave 1", "down 2"]
    );

    // Cancellation delivers a held exit before it ends the contacts.
    let mut feed = Feed::new();
    feed.pen(MotionAction::HoverEnter, 1, at(10.0, 10.0));
    feed.pen(MotionAction::HoverExit, 2, at(10.0, 10.0));
    assert_eq!(
        verbs(&feed.motion.cancel_contacts(NativeCancel::FocusLost)),
        ["leave 1"]
    );
}

/// A touchpad's hovering finger is its cursor, delivered as the mouse; its
/// pinch is `PanZoom` scale about that cursor, its fake fingers no touches.
fn a_touchpad_pinch_is_pan_zoom_about_its_cursor() {
    let mut feed = Feed::new();
    let mut events = feed.touchpad(MotionAction::HoverEnter, 1, &[at(200.0, 100.0)]);
    events.extend(feed.touchpad(MotionAction::HoverExit, 2, &[at(200.0, 100.0)]));
    let pinch = |scale: f32, x: f32| Axes {
        pinch_scale: scale,
        ..at(x, 100.0)
    };
    events.extend(feed.touchpad(MotionAction::Down, 2, &[pinch(1.0, 100.0)]));
    events.extend(feed.touchpad(
        MotionAction::PointerDown,
        2,
        &[pinch(1.0, 100.0), at(300.0, 100.0)],
    ));
    events.extend(feed.touchpad(MotionAction::Move, 3, &[pinch(1.5, 50.0), at(350.0, 100.0)]));
    events.extend(feed.touchpad(MotionAction::Move, 4, &[pinch(2.0, 0.0), at(400.0, 100.0)]));
    events.extend(feed.touchpad(
        MotionAction::PointerUp,
        5,
        &[pinch(1.0, 0.0), at(400.0, 100.0)],
    ));
    events.extend(feed.touchpad(MotionAction::Up, 5, &[pinch(1.0, 0.0)]));
    events.extend(feed.touchpad(MotionAction::HoverEnter, 5, &[at(200.0, 100.0)]));
    assert_eq!(
        verbs(&events),
        [
            "enter 1",
            "panzoom 2 start",
            "panzoom 2 scale 1.5",
            "panzoom 2 scale 3",
            "panzoom 2 end",
            "move 1",
        ]
    );
    let kinds: Vec<PointerKind> = events
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .filter_map(|event| match event {
            PointerEvent::Enter(signal) => Some(signal.pointer.kind),
            PointerEvent::PanZoom(gesture) => Some(gesture.pointer().kind),
            _ => None,
        })
        .collect();
    assert!(kinds.contains(&PointerKind::Mouse) && kinds.contains(&PointerKind::Trackpad));
    let focal = events.iter().find_map(|event| match event.as_pointer() {
        Some(PointerEvent::PanZoom(gesture)) => Some(gesture.position.get()),
        _ => None,
    });
    let focal = focal.expect("a pinch");
    assert_eq!(
        (focal.x, focal.y),
        (100.0, 50.0),
        "the cursor, in logical pixels"
    );
}

/// A two-finger scroll is phased `Scroll` from the cursor by the gesture's
/// scroll distance, in logical pixels and the owned sign: fingers moving
/// down scroll up.
fn a_touchpad_scroll_is_phased_from_its_cursor() {
    let mut feed = Feed::new();
    let mut events = feed.touchpad(MotionAction::HoverMove, 1, &[at(200.0, 100.0)]);
    events.extend(feed.touchpad(MotionAction::HoverExit, 2, &[at(200.0, 100.0)]));
    events.extend(feed.touchpad(MotionAction::Down, 2, &[at(200.0, 100.0)]));
    let moved = Axes {
        gesture_scroll_x: 4.0,
        gesture_scroll_y: -16.0,
        ..at(200.0, 116.0)
    };
    events.extend(feed.touchpad(MotionAction::Move, 3, &[moved]));
    events.extend(feed.touchpad(MotionAction::Up, 4, &[at(200.0, 116.0)]));
    assert_eq!(
        verbs(&events),
        [
            "move 1",
            "scroll 1 Some(Began) 0 0",
            "scroll 1 Some(Changed) 2 -8",
            "scroll 1 Some(Ended) 0 0",
        ]
    );
}

/// An amount that is not finite moves nothing, and the step keeps its phase:
/// the gesture it is of still goes on.
fn a_touchpad_scroll_that_is_not_finite_keeps_its_phase() {
    for (x, y) in [(f32::NAN, 0.0), (0.0, f32::INFINITY)] {
        let mut feed = Feed::new();
        feed.touchpad(MotionAction::HoverMove, 1, &[at(200.0, 100.0)]);
        feed.touchpad(MotionAction::Down, 2, &[at(200.0, 100.0)]);
        let moved = Axes {
            gesture_scroll_x: x,
            gesture_scroll_y: y,
            ..at(200.0, 116.0)
        };
        let events = feed.touchpad(MotionAction::Move, 3, &[moved]);
        assert_eq!(verbs(&events), ["scroll 1 Some(Changed) 0 0"], "({x}, {y})");
    }
}

/// A touchpad click presses the cursor's button; a three-finger swipe,
/// which the system navigates with, delivers nothing; a touchscreen finger
/// with a pinch axis is still a touch.
fn touchpad_clicks_swipes_and_touches_stay_what_they_are() {
    let mut feed = Feed::new();
    feed.touchpad(MotionAction::HoverMove, 1, &[at(200.0, 100.0)]);
    let click = feed.event(
        SOURCE_MOUSE,
        MotionAction::Down,
        2,
        button::PRIMARY,
        &[pointer(0, Tool::Finger, at(200.0, 100.0))],
    );
    assert_eq!(verbs(&click), ["down 1"]);

    let mut feed = Feed::new();
    let swipe = Axes {
        swipe_fingers: 3.0,
        ..at(200.0, 100.0)
    };
    let mut events = feed.touchpad(MotionAction::Down, 1, &[swipe]);
    events.extend(feed.touchpad(MotionAction::Move, 2, &[swipe]));
    events.extend(feed.touchpad(MotionAction::Up, 3, &[swipe]));
    assert!(verbs(&events).is_empty(), "{events:?}");

    let mut feed = Feed::new();
    let touch = feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Down,
        1,
        0,
        &[pointer(
            0,
            Tool::Finger,
            Axes {
                pinch_scale: 1.0,
                ..at(10.0, 10.0)
            },
        )],
    );
    assert_eq!(verbs(&touch), ["down 1"]);
    assert!(touch.iter().any(|event| matches!(
        event.as_pointer(),
        Some(PointerEvent::Down(press)) if press.pointer.kind == PointerKind::Touch
    )));
}

/// A device Android names before it says what it is counts from its first
/// reading, a tablet's one digitizer as both the finger and the pen it reads,
/// and no more once its removal is discovered.
fn the_devices_present_are_what_the_events_came_from() {
    let mut feed = Feed::new();
    assert_eq!(feed.motion.devices_present(), PointerKindSet::empty());
    let _ = feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Down,
        1,
        0,
        &[pointer(0, Tool::Finger, at(1.0, 1.0))],
    );
    assert_eq!(feed.motion.devices_present(), PointerKindSet::TOUCH);
    let _ = feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Up,
        2,
        0,
        &[pointer(0, Tool::Finger, at(1.0, 1.0))],
    );
    let _ = feed.pen(MotionAction::Down, 3, at(1.0, 1.0));
    assert_eq!(
        feed.motion.devices_present(),
        PointerKindSet::TOUCH | PointerKindSet::PEN
    );
    let gone = feed.motion.decode(
        &Motion {
            device: 4,
            source: SOURCE_STYLUS,
            action: MotionAction::Move,
            action_index: 0,
            action_button: 0,
            buttons: 0,
            canceled: false,
            modifiers: Modifiers::NONE,
            time: Some(EventTime::from_nanos(4_000_000)),
            pointers: &[pointer(0, Tool::Stylus, at(2.0, 2.0))],
        },
        SCALE,
        &|_, _| None,
        DeviceDiscovery::Removed,
        feed.now,
    );
    assert!(
        matches!(
            gone.last(),
            Some(PlatformInput::Pointer(PointerEvent::DeviceRemoved(_)))
        ),
        "{gone:?}"
    );
    assert_eq!(feed.motion.devices_present(), PointerKindSet::empty());
}

/// Tools, buttons, pen angles and sensor presence by the device's motion
/// ranges, not by whether an axis reads zero.
fn readings_follow_the_device_and_its_ranges() {
    assert_eq!(
        pointer_kind(Tool::Eraser),
        PointerKind::Pen {
            tool: PenTool::Eraser
        }
    );
    assert_eq!(pointer_kind(Tool::Unknown), PointerKind::Unknown);
    let held = native_buttons(button::STYLUS_PRIMARY | button::STYLUS_SECONDARY, true);
    for expected in [
        PointerButton::PRIMARY,
        PointerButton::SECONDARY,
        PointerButton::AUXILIARY,
    ] {
        assert!(held.contains(expected));
    }
    assert_eq!(native_buttons(0, false), PointerButtons::NONE);
    assert_eq!(
        pen_angles(Some(core::f64::consts::FRAC_PI_4), Some(0.0)),
        Some(PenAngles::Spherical {
            altitude: Some(core::f64::consts::FRAC_PI_4),
            azimuth: Some(-core::f64::consts::FRAC_PI_2),
        })
    );
    assert_eq!(pen_angles(Some(f64::NAN), None), None);
    let pen = PointerKind::Pen { tool: PenTool::Tip };
    let zero = Axes::default();
    let all = native_sensors(pen, Some(DeviceCapabilities::new(0, axis::SENSORS)), &zero);
    assert_eq!(all.pressure, Some(0.0), "a known zero is a reading");
    assert_eq!(all.contact_size, Some((0.0, 0.0)));
    assert!(all.angles.is_some());
    assert_eq!(
        native_sensors(pen, Some(DeviceCapabilities::new(0, [])), &zero),
        native_sensors(pen, None, &zero),
        "no range, no sensor"
    );
    let overshoot = Axes {
        pressure: 1.4,
        ..zero
    };
    assert_eq!(
        native_sensors(
            PointerKind::Touch,
            Some(DeviceCapabilities::new(0, [axis::PRESSURE])),
            &overshoot
        )
        .pressure,
        Some(1.0)
    );
    assert_ne!(native_device(1), native_device(-1));
}

/// A pointer the system takes back (`ACTION_POINTER_UP` with
/// `FLAG_CANCELED`, a rejected palm) is cancelled, not lifted: a tap under
/// the palm must not accept, and the finger that stays is untouched.
fn a_cancelled_pointer_up_is_a_cancel_not_a_lift() {
    let mut motion = decoder();
    let now = Instant::now();
    let finger = pointer(0, Tool::Finger, at(10.0, 10.0));
    let palm = pointer(1, Tool::Finger, at(80.0, 80.0));
    let mut event = |action, index, canceled, ms: u64, pointers: &[PointerFacts<'_>]| {
        motion.decode(
            &Motion {
                device: 4,
                source: SOURCE_TOUCHSCREEN,
                action,
                action_index: index,
                action_button: 0,
                buttons: 0,
                canceled,
                modifiers: Modifiers::NONE,
                time: Some(EventTime::from_nanos(ms * 1_000_000)),
                pointers,
            },
            SCALE,
            &|_, _| None,
            sensing(SOURCE_TOUCHSCREEN),
            now,
        )
    };
    let both = [finger.clone(), palm];
    let mut events = event(
        MotionAction::Down,
        0,
        false,
        1,
        std::slice::from_ref(&finger),
    );
    events.extend(event(MotionAction::PointerDown, 1, false, 2, &both));
    let rejected = event(MotionAction::PointerUp, 1, true, 3, &both);
    events.extend(rejected.iter().cloned());
    events.extend(event(
        MotionAction::Up,
        0,
        false,
        4,
        std::slice::from_ref(&finger),
    ));
    assert_eq!(verbs(&events), ["down 1", "down 2", "cancel 2", "up 1"]);
    assert!(rejected.iter().any(|event| matches!(
        event.as_pointer(),
        Some(PointerEvent::Cancel(cancel)) if cancel.reason == CancelReason::Platform
    )));
}

/// The Java device query runs for every event but a move, so a device the
/// OS reset or removed is seen where a sequence starts and where it ends (a
/// reset cancels it), and wherever the cache does not answer.
fn the_device_is_queried_for_every_event_but_a_move() {
    let cached = Some(DeviceCapabilities::new(SOURCE_TOUCHSCREEN, axis::SENSORS));
    for (action, cache, source, queries) in [
        (MotionAction::Move, None, SOURCE_TOUCHSCREEN, true),
        (MotionAction::Move, cached, SOURCE_STYLUS, true),
        (MotionAction::Down, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::HoverEnter, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::Move, cached, SOURCE_TOUCHSCREEN, false),
        (MotionAction::HoverMove, cached, SOURCE_TOUCHSCREEN, false),
        (MotionAction::PointerDown, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::PointerUp, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::Up, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::Cancel, cached, SOURCE_TOUCHSCREEN, true),
        (MotionAction::HoverExit, cached, SOURCE_TOUCHSCREEN, true),
    ] {
        assert_eq!(
            needs_device_query(cache, source, action),
            queries,
            "{action:?} from {source:#x} with {cache:?}"
        );
    }
}

/// Pausing ends every admitted contact with the lifecycle's reason, once.
fn lifecycle_cancellation_retires_contacts() {
    let mut feed = Feed::new();
    assert!(
        feed.motion
            .cancel_contacts(NativeCancel::FocusLost)
            .is_empty()
    );
    feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Down,
        5,
        0,
        &[pointer(4, Tool::Finger, at(1.0, 1.0))],
    );
    let cancelled = feed.motion.cancel_contacts(NativeCancel::FocusLost);
    assert!(matches!(
        cancelled.iter().find_map(PlatformInput::as_pointer),
        Some(PointerEvent::Cancel(cancel)) if cancel.reason == CancelReason::FocusLost
    ));
    assert!(
        feed.motion
            .cancel_contacts(NativeCancel::FocusLost)
            .is_empty()
    );
}

/// What one packet of a mouse wheel at (40, 20) physical pixels scrolls by, in lines.
fn wheel(hscroll: f32, vscroll: f32) -> ScrollEvent {
    let mut motion = decoder();
    let events = motion.decode(
        &Motion {
            device: 2,
            source: SOURCE_MOUSE,
            action: MotionAction::Scroll,
            action_index: 0,
            action_button: 0,
            buttons: 0,
            canceled: false,
            modifiers: Modifiers::NONE,
            time: Some(EventTime::from_nanos(7)),
            pointers: &[pointer(
                0,
                Tool::Mouse,
                Axes {
                    hscroll,
                    vscroll,
                    ..at(40.0, 20.0)
                },
            )],
        },
        SCALE,
        &|horizontal, vertical| {
            ScrollDelta::try_new(
                flui_platform::input::pointer::ScrollUnit::Lines,
                f64::from(-horizontal),
                f64::from(-vertical),
            )
            .ok()
        },
        DeviceDiscovery::Unavailable,
        Instant::now(),
    );
    let scroll = events.iter().find_map(|event| match event.as_pointer() {
        Some(PointerEvent::Scroll(scroll)) => Some(*scroll),
        _ => None,
    });
    scroll.expect("a wheel step")
}

/// A wheel reports through the projection the backend hands in, from where
/// the cursor hovers, with no phase.
fn a_wheel_scrolls_unphased_from_the_cursor() {
    let scroll = wheel(0.0, 1.0);
    assert_eq!(
        (scroll.delta.y(), scroll.phase),
        (-1.0, None::<ScrollPhase>)
    );
    assert_eq!(scroll.position.get().x, 20.0);
}

/// A whole detent on the larger axis is a click of the wheel, several at once too; a part of one, as
/// a high-resolution wheel sends, is not.
fn an_android_wheel_packet_of_a_whole_detent_is_notched() {
    for (hscroll, vscroll, precision) in [
        (0.0, 1.0, ScrollPrecision::Notched),
        (0.0, -1.0, ScrollPrecision::Notched),
        (-1.0, 0.0, ScrollPrecision::Notched),
        (0.25, 4.0, ScrollPrecision::Notched),
        (0.0, 0.5, ScrollPrecision::Unknown),
        (-0.99, 0.99, ScrollPrecision::Unknown),
    ] {
        let scroll = wheel(hscroll, vscroll);
        assert_eq!(scroll.precision, precision, "{hscroll}, {vscroll}");
        assert_eq!(scroll.delta.y(), f64::from(-vscroll), "the distance stays");
    }
}

/// Two fingers' moves with batched samples are one frame, each move with its
/// own finger's samples, and the list that carries what an event delivers is
/// not on the heap: only the frame and the samples are.
fn a_batched_move_of_two_fingers_is_one_frame_delivered_inline() {
    let mut feed = Feed::new();
    let finger = |id, x| pointer(id, Tool::Finger, at(x, 10.0));
    feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Down,
        1,
        0,
        &[finger(0, 10.0)],
    );
    let mut second = [finger(1, 80.0), finger(0, 10.0)];
    feed.event(SOURCE_TOUCHSCREEN, MotionAction::PointerDown, 2, 0, &second);
    let batched = |x| {
        [3, 4].map(|ms: u64| {
            (
                EventTime::from_nanos(ms * 1_000_000),
                at(x + ms as f32, 10.0),
            )
        })
    };
    let (first_samples, second_samples) = (batched(80.0), batched(10.0));
    second[0].history = &first_samples;
    second[1].history = &second_samples;
    let moved = feed.event(SOURCE_TOUCHSCREEN, MotionAction::Move, 5, 0, &second);
    assert!(!moved.spilled());
    let [PlatformInput::PointerFrame(frame)] = moved.as_slice() else {
        panic!("one frame, got {moved:?}")
    };
    let samples: Vec<Vec<f64>> = frame
        .events()
        .iter()
        .map(|event| match event {
            PointerEvent::Move(movement) => movement
                .coalesced()
                .iter()
                .map(|sample| sample.position.get().x)
                .collect(),
            other => panic!("a finger's move, not {other:?}"),
        })
        .collect();
    assert_eq!(samples, [[41.5, 42.0], [6.5, 7.0]]);
}

/// The OS stamps an event in nanoseconds since the device started; the window
/// hears it on the timeline its frames are on, whatever the device's uptime
/// was when the process started.
fn an_uptime_stamp_lands_on_the_event_timeline() {
    const SECOND: i64 = 1_000_000_000;
    let clock = NativeClock::new(
        EventTime::from_nanos(2_000_000_000),
        Duration::from_secs(400_000),
        None,
    );
    let motion =
        AndroidMotion::with_registry(ContactRegistry::new(clock), AndroidApi::from_level(34));
    for (case, uptime, expected) in [
        ("at the reading", 400_000 * SECOND, Some(2_000_000_000)),
        ("after it", 400_000 * SECOND + 7, Some(2_000_000_007)),
        ("before it", 399_999 * SECOND, Some(1_000_000_000)),
        ("older than the timeline", 399_000 * SECOND, Some(0)),
        ("no uptime at all", -1, None),
    ] {
        assert_eq!(
            motion.event_time(uptime).map(EventTime::as_nanos),
            expected,
            "{case}"
        );
    }
}

/// A clock anchored as a host starts puts the uptime it was given at the
/// moment it was made, on the timeline of `EventTime::now`.
fn an_anchored_clock_reads_its_uptime_as_now() {
    let uptime = Duration::from_secs(400_000);
    let before = EventTime::now();
    let motion = AndroidMotion::with_registry(
        ContactRegistry::new(NativeClock::anchored(uptime, None)),
        AndroidApi::from_level(34),
    );
    let after = EventTime::now();
    let stamp = motion
        .event_time(uptime.as_nanos().try_into().expect("an uptime in range"))
        .expect("a stamp");
    assert!(
        (before..=after).contains(&stamp),
        "{before:?} <= {stamp:?} <= {after:?}"
    );
}

/// The captured mouse (`SOURCE_MOUSE_RELATIVE`) reports motion, not a
/// position: each move and each of its batched samples is one raw motion by
/// the mouse's counts, of the pointer that hovered, at the place it rests,
/// and never a move; a click acts at that place.
fn a_captured_mouse_moves_by_raw_motion_and_clicks_where_it_rests() {
    let mut feed = Feed::new();
    let hovering = feed.event(
        SOURCE_MOUSE,
        MotionAction::HoverMove,
        1,
        0,
        &[pointer(0, Tool::Mouse, at(40.0, 20.0))],
    );
    let mouse = hovering
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .find_map(|event| match event {
            PointerEvent::Move(movement) => Some(movement.pointer.id),
            _ => None,
        })
        .expect("the hover is a move");

    feed.motion.capture_changed(true);
    let captured = PointerFacts {
        history: &[(EventTime::from_nanos(1_500_000), at(2.0, 0.0))],
        ..pointer(0, Tool::Mouse, at(3.0, -1.0))
    };
    let events = feed.event(SOURCE_MOUSE_RELATIVE, MotionAction::Move, 2, 0, &[captured]);
    let motions: Vec<_> = events
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .map(|event| match event {
            PointerEvent::RawMotion(raw) => (
                raw.pointer.id,
                raw.delta.x(),
                raw.delta.y(),
                raw.acceleration,
                raw.position.map(|at| at.get().x),
            ),
            other => panic!("a captured mouse moves by raw motion only, not {other:?}"),
        })
        .collect();
    assert_eq!(
        motions,
        [
            (mouse, 2.0, 0.0, MotionAcceleration::None, Some(20.0)),
            (mouse, 3.0, -1.0, MotionAcceleration::None, Some(20.0)),
        ]
    );

    let pressed = feed.event(
        SOURCE_MOUSE_RELATIVE,
        MotionAction::Down,
        3,
        button::PRIMARY,
        &[pointer(0, Tool::Mouse, at(0.0, 0.0))],
    );
    let press = pressed
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .find_map(|event| match event {
            PointerEvent::Down(press) => {
                let at = press.sample.position.get();
                Some((press.pointer.id, at.x, at.y))
            }
            _ => None,
        })
        .expect("a captured click presses");
    assert_eq!(
        press,
        (mouse, 20.0, 10.0),
        "the click acts where the pointer rests, not at the motion's zero"
    );
}

/// An `ACTION_MOVE` carries every finger: the contacts it reports are one
/// frame, and a move of a lone finger stays a plain event.
fn the_fingers_of_one_move_are_one_frame() {
    let mut feed = Feed::new();
    let first = pointer(0, Tool::Finger, at(10.0, 10.0));
    let second = pointer(1, Tool::Finger, at(80.0, 80.0));
    // The action index of `Feed::event` is the first pointer: lead with the new finger.
    let second_first = [second, first.clone()];
    feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Down,
        1,
        0,
        std::slice::from_ref(&first),
    );
    feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::PointerDown,
        2,
        0,
        &second_first,
    );

    let spread = [
        pointer(0, Tool::Finger, at(5.0, 10.0)),
        pointer(1, Tool::Finger, at(90.0, 80.0)),
    ];
    let moved = feed.event(SOURCE_TOUCHSCREEN, MotionAction::Move, 3, 0, &spread);
    let [PlatformInput::PointerFrame(frame)] = moved.as_slice() else {
        panic!("one frame, got {moved:?}")
    };
    assert_eq!(frame.len(), 2);
    assert!(
        frame
            .events()
            .iter()
            .all(|event| matches!(event, PointerEvent::Move(_)))
    );

    let alone = feed.event(
        SOURCE_TOUCHSCREEN,
        MotionAction::Move,
        4,
        0,
        &[pointer(0, Tool::Finger, at(2.0, 10.0))],
    );
    assert!(matches!(
        alone.as_slice(),
        [PlatformInput::Pointer(PointerEvent::Move(_))]
    ));
}

/// A finger hovering over the touchscreen is TalkBack exploring by touch and
/// goes to the accessibility adapter with its action code; a pen's or a
/// mouse's hover, and a finger's touch, stay input.
fn only_a_finger_hovering_the_touchscreen_explores_by_touch() {
    let cases = [
        (
            MotionAction::HoverEnter,
            Tool::Finger,
            SOURCE_TOUCHSCREEN,
            Some(9),
        ),
        (
            MotionAction::HoverMove,
            Tool::Finger,
            SOURCE_TOUCHSCREEN,
            Some(7),
        ),
        (
            MotionAction::HoverExit,
            Tool::Finger,
            SOURCE_TOUCHSCREEN,
            Some(10),
        ),
        (MotionAction::Down, Tool::Finger, SOURCE_TOUCHSCREEN, None),
        (MotionAction::Move, Tool::Finger, SOURCE_TOUCHSCREEN, None),
        (MotionAction::HoverMove, Tool::Stylus, SOURCE_STYLUS, None),
        (
            MotionAction::HoverMove,
            Tool::Stylus,
            SOURCE_TOUCHSCREEN,
            None,
        ),
        (MotionAction::HoverMove, Tool::Mouse, SOURCE_MOUSE, None),
        // A touchpad's finger in pointer mode hovers from the mouse source.
        (MotionAction::HoverMove, Tool::Finger, SOURCE_MOUSE, None),
    ];
    for (action, tool, source, expected) in cases {
        assert_eq!(
            touch_exploration(action, tool, source),
            expected,
            "{action:?} by {tool:?} from {source:#x}"
        );
    }
}

#[test]
fn android_motion_translation() {
    crate::table_test::run_table(
        "android_motion_translation",
        &[
            (
                "a_pen_keeps_its_identity_from_hover_through_contact",
                a_pen_keeps_its_identity_from_hover_through_contact,
            ),
            (
                "an_exit_no_press_continues_is_a_leave",
                an_exit_no_press_continues_is_a_leave,
            ),
            (
                "a_samsung_pen_draws_with_its_side_button_held",
                a_samsung_pen_draws_with_its_side_button_held,
            ),
            (
                "a_touchpad_pinch_is_pan_zoom_about_its_cursor",
                a_touchpad_pinch_is_pan_zoom_about_its_cursor,
            ),
            (
                "a_touchpad_scroll_is_phased_from_its_cursor",
                a_touchpad_scroll_is_phased_from_its_cursor,
            ),
            (
                "a_touchpad_scroll_that_is_not_finite_keeps_its_phase",
                a_touchpad_scroll_that_is_not_finite_keeps_its_phase,
            ),
            (
                "touchpad_clicks_swipes_and_touches_stay_what_they_are",
                touchpad_clicks_swipes_and_touches_stay_what_they_are,
            ),
            (
                "the_devices_present_are_what_the_events_came_from",
                the_devices_present_are_what_the_events_came_from,
            ),
            (
                "readings_follow_the_device_and_its_ranges",
                readings_follow_the_device_and_its_ranges,
            ),
            (
                "a_cancelled_pointer_up_is_a_cancel_not_a_lift",
                a_cancelled_pointer_up_is_a_cancel_not_a_lift,
            ),
            (
                "the_device_is_queried_for_every_event_but_a_move",
                the_device_is_queried_for_every_event_but_a_move,
            ),
            (
                "lifecycle_cancellation_retires_contacts",
                lifecycle_cancellation_retires_contacts,
            ),
            (
                "an_uptime_stamp_lands_on_the_event_timeline",
                an_uptime_stamp_lands_on_the_event_timeline,
            ),
            (
                "an_anchored_clock_reads_its_uptime_as_now",
                an_anchored_clock_reads_its_uptime_as_now,
            ),
            (
                "a_batched_move_of_two_fingers_is_one_frame_delivered_inline",
                a_batched_move_of_two_fingers_is_one_frame_delivered_inline,
            ),
            (
                "a_wheel_scrolls_unphased_from_the_cursor",
                a_wheel_scrolls_unphased_from_the_cursor,
            ),
            (
                "an_android_wheel_packet_of_a_whole_detent_is_notched",
                an_android_wheel_packet_of_a_whole_detent_is_notched,
            ),
            (
                "a_captured_mouse_moves_by_raw_motion_and_clicks_where_it_rests",
                a_captured_mouse_moves_by_raw_motion_and_clicks_where_it_rests,
            ),
            (
                "the_fingers_of_one_move_are_one_frame",
                the_fingers_of_one_move_are_one_frame,
            ),
            (
                "only_a_finger_hovering_the_touchscreen_explores_by_touch",
                only_a_finger_hovering_the_touchscreen_explores_by_touch,
            ),
        ],
    );
}

/// `events` as the raw motions among them (each its movement and the place it
/// rests at, in logical pixels) and the other verbs.
fn moved_and_done(events: &[PlatformInput]) -> (Vec<Moved>, Vec<String>) {
    let motions = events
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .filter_map(|event| match event {
            PointerEvent::RawMotion(raw) => Some((
                (raw.delta.x(), raw.delta.y()),
                raw.position.map(|at| (at.get().x, at.get().y)),
            )),
            _ => None,
        })
        .collect();
    (motions, verbs(events))
}

/// A raw motion's movement, and the place its pointer rests at.
type Moved = ((f64, f64), Option<(f64, f64)>);

/// The system ends the hover and configures the device again as it gives the
/// pointer capture (`CursorInputMapper::configureOnPointerCapture`): the locked
/// mouse still rests where it was, so its motion and its clicks reach what is
/// there. A mouse that never hovered the window rests nowhere.
///
/// Red-check: forget the place with the device's old description.
/// ```diff
/// src/input/android.rs
/// -                self.forget_fingers(id);
/// +                self.cursor = None;
/// ```
#[test]
fn a_mouse_captured_out_of_its_hover_rests_where_it_was() {
    let mouse = |axes| [pointer(0, Tool::Mouse, axes)];
    let mut feed = Feed::new();
    let place = mouse(at(40.0, 20.0));
    feed.event(SOURCE_MOUSE, MotionAction::HoverMove, 1, 0, &place);
    feed.event(SOURCE_MOUSE, MotionAction::HoverExit, 2, 0, &place);
    feed.reconfigured = true;
    feed.motion.capture_changed(true);

    let counts = mouse(at(3.0, -1.0));
    let moved = feed.event(SOURCE_MOUSE_RELATIVE, MotionAction::Move, 3, 0, &counts);
    let (motions, _) = moved_and_done(&moved);
    assert_eq!(motions, [((3.0, -1.0), Some((20.0, 10.0)))]);
    let pressed = feed.event(
        SOURCE_MOUSE_RELATIVE,
        MotionAction::Down,
        4,
        button::PRIMARY,
        &mouse(at(0.0, 0.0)),
    );
    assert_eq!(verbs(&pressed).len(), 1, "one press: {pressed:?}");

    let mut unseen = Feed::new();
    unseen.motion.capture_changed(true);
    let moved = unseen.event(SOURCE_MOUSE_RELATIVE, MotionAction::Move, 1, 0, &counts);
    assert_eq!(
        moved_and_done(&moved),
        (vec![((3.0, -1.0), None)], Vec::new())
    );
}

/// A captured touchpad says where its fingers are on itself: a finger's step
/// is the locked pointer's motion and never a touch in the window, a finger
/// that lands again starts from there, and two fingers together move nothing
/// unless the touchpad is pressed.
///
/// Red-check: read the touchpad as fingers on the window.
/// ```diff
/// src/input/android.rs
/// -                || (motion.source & SOURCE_TOUCHPAD == SOURCE_TOUCHPAD
/// +                || (motion.source == 0
/// ```
#[test]
fn a_captured_touchpad_moves_the_locked_pointer() {
    let finger = |id, x, y| pointer(id, Tool::Finger, at(x, y));
    let mut feed = Feed::new();
    let place = [finger(0, 40.0, 20.0)];
    feed.event(SOURCE_MOUSE, MotionAction::HoverMove, 1, 0, &place);
    feed.event(SOURCE_MOUSE, MotionAction::HoverExit, 2, 0, &place);
    feed.reconfigured = true;
    feed.motion.capture_changed(true);

    let rest = Some((20.0, 10.0));
    let entered = ["leave 1", "move 2"].map(String::from).to_vec();
    let one = button::PRIMARY;
    for (step, action, buttons, fingers, expected) in [
        (
            "a finger lands",
            MotionAction::Down,
            0,
            vec![finger(0, 900.0, 500.0)],
            (vec![], entered),
        ),
        (
            "it moves",
            MotionAction::Move,
            0,
            vec![finger(0, 907.0, 498.0)],
            (vec![((7.0, -2.0), rest)], vec![]),
        ),
        (
            "a second lands",
            MotionAction::PointerDown,
            0,
            vec![finger(1, 300.0, 300.0), finger(0, 907.0, 498.0)],
            (vec![], vec![]),
        ),
        (
            "both move",
            MotionAction::Move,
            0,
            vec![finger(1, 310.0, 300.0), finger(0, 917.0, 498.0)],
            (vec![], vec![]),
        ),
        (
            "the touchpad is pressed",
            MotionAction::ButtonPress,
            one,
            vec![finger(1, 310.0, 300.0), finger(0, 917.0, 498.0)],
            (vec![], vec!["down 2".to_owned()]),
        ),
        (
            "one drags as the other all but rests",
            MotionAction::Move,
            one,
            vec![finger(1, 315.0, 304.0), finger(0, 918.0, 498.0)],
            (vec![((5.0, 4.0), rest)], vec![]),
        ),
        (
            "it is let go",
            MotionAction::ButtonRelease,
            one,
            vec![finger(1, 315.0, 304.0), finger(0, 918.0, 498.0)],
            (vec![], vec!["up 2".to_owned()]),
        ),
        (
            "the last finger lifts",
            MotionAction::Up,
            0,
            vec![finger(0, 917.0, 498.0)],
            (vec![], vec![]),
        ),
        (
            "a finger lands elsewhere",
            MotionAction::Down,
            0,
            vec![finger(0, 100.0, 100.0)],
            (vec![], vec![]),
        ),
        (
            "and moves from there",
            MotionAction::Move,
            0,
            vec![finger(0, 101.0, 100.0)],
            (vec![((1.0, 0.0), rest)], vec![]),
        ),
    ] {
        let events = feed.event(SOURCE_TOUCHPAD, action, 3, buttons, &fingers);
        assert_eq!(moved_and_done(&events), expected, "{step}: {events:?}");
    }
}

/// A gamepad's stick, a rotary encoder and a trackball state how far they
/// moved, not a place: none of them is a pointer at the window's corner.
///
/// Red-check: read every source as a pointer.
/// ```diff
/// src/input/android.rs
/// -            if motion.source & SOURCE_CLASS_POINTER == 0 {
/// +            if motion.source == 0 {
/// ```
#[test]
fn a_source_with_no_place_in_the_window_is_no_pointer() {
    const SOURCE_JOYSTICK: u32 = 0x0100_0010;
    const SOURCE_ROTARY_ENCODER: u32 = 0x0040_0000;
    const SOURCE_TRACKBALL: u32 = 0x0001_0004;
    /// What a remote's touch pad names itself (`TouchInputMapper`).
    const SOURCE_REMOTE_PAD: u32 = 0x0030_0008;
    for (source, action) in [
        (SOURCE_JOYSTICK, MotionAction::Move),
        (SOURCE_ROTARY_ENCODER, MotionAction::Scroll),
        (SOURCE_TRACKBALL, MotionAction::Down),
        (SOURCE_REMOTE_PAD, MotionAction::Move),
        (SOURCE_TRACKBALL, MotionAction::Move),
    ] {
        let mut feed = Feed::new();
        feed.motion.capture_changed(true);
        let stick = [pointer(0, Tool::Unknown, at(0.5, -0.25))];
        // A pad's first event only says where its finger is.
        feed.event(source, action, 1, 0, &stick);
        let stick = [pointer(0, Tool::Unknown, at(9.5, 7.75))];
        let events = feed.event(source, action, 2, 0, &stick);
        assert_eq!(
            moved_and_done(&events),
            (Vec::new(), Vec::new()),
            "{action:?} from {source:#x}"
        );
    }
}

/// The system sends a key beside a mouse's Back and Forward button, and the key
/// is the press: the button is none, or one click would go back twice.
///
/// Red-check: deliver Back as a button too.
/// ```diff
/// src/input/android.rs
/// -                const SIDES: u32 = button::BACK | button::FORWARD;
/// +                const SIDES: u32 = button::FORWARD;
/// ```
#[test]
fn a_mouse_back_button_is_left_to_its_key() {
    let mut feed = Feed::new();
    let mouse = [pointer(0, Tool::Mouse, at(40.0, 20.0))];
    feed.event(SOURCE_MOUSE, MotionAction::HoverMove, 1, 0, &mouse);
    for side in [button::BACK, button::FORWARD] {
        for action in [MotionAction::ButtonPress, MotionAction::ButtonRelease] {
            let events = feed.event(SOURCE_MOUSE, action, 2, side, &mouse);
            assert_eq!(verbs(&events), Vec::<String>::new(), "{action:?} of {side}");
        }
    }
    let pressed = feed.event(
        SOURCE_MOUSE,
        MotionAction::ButtonPress,
        3,
        button::SECONDARY,
        &mouse,
    );
    assert_eq!(verbs(&pressed).len(), 1, "another button is one press");
}

/// A click of a side button under the lock is its key alone too.
#[test]
fn a_locked_mouse_back_button_is_left_to_its_key() {
    let mut feed = Feed::new();
    let mouse = [pointer(0, Tool::Mouse, at(40.0, 20.0))];
    feed.event(SOURCE_MOUSE, MotionAction::HoverMove, 1, 0, &mouse);
    feed.motion.capture_changed(true);
    let still = [pointer(0, Tool::Mouse, at(0.0, 0.0))];
    let action = MotionAction::ButtonPress;
    let events = feed.event(SOURCE_MOUSE_RELATIVE, action, 2, button::BACK, &still);
    assert_eq!(verbs(&events), Vec::<String>::new());
}

/// Before Android 14 the system sends a key beside a touchpad's Back button
/// as beside a mouse's; from it on the button is all there is.
#[test]
fn a_touchpad_back_button_is_a_button_where_no_key_comes() {
    for (level, expected) in [(33, vec![]), (34, vec!["down 1"])] {
        let mut feed = Feed::new();
        feed.motion = AndroidMotion::with_registry(
            ContactRegistry::new(NativeClock::epoch_only()),
            AndroidApi::from_level(level),
        );
        feed.touchpad(MotionAction::HoverMove, 1, &[at(40.0, 20.0)]);
        let finger = [pointer(0, Tool::Finger, at(40.0, 20.0))];
        let action = MotionAction::ButtonPress;
        let pressed = feed.event(SOURCE_MOUSE, action, 2, button::BACK, &finger);
        assert_eq!(verbs(&pressed), expected, "API {level}");
    }
}

/// A press of a captured touchpad the system cancels ends there.
#[test]
fn a_cancelled_press_of_a_captured_touchpad_ends() {
    let mut feed = Feed::new();
    feed.touchpad(MotionAction::HoverMove, 1, &[at(40.0, 20.0)]);
    feed.motion.capture_changed(true);
    let finger = [pointer(0, Tool::Finger, at(900.0, 500.0))];
    let one = button::PRIMARY;
    feed.event(SOURCE_TOUCHPAD, MotionAction::Down, 2, 0, &finger);
    let pressed = feed.event(SOURCE_TOUCHPAD, MotionAction::ButtonPress, 3, one, &finger);
    assert_eq!(verbs(&pressed), ["down 1"]);
    let cancelled = feed.event(SOURCE_TOUCHPAD, MotionAction::Cancel, 4, 0, &finger);
    assert_eq!(verbs(&cancelled), ["cancel 1"]);
}

/// The system moves one cursor with every mouse and touchpad: a mouse that
/// never hovered the window, moved under the lock, clicks where the touchpad
/// left the cursor.
///
/// Red-check: keep no place of the touchpad's.
/// ```diff
/// src/input/android.rs
/// -                self.cursor = Some(Cursor {
/// +                self.cursor = (motion.device == 9).then_some(Cursor {
/// ```
#[test]
fn a_locked_mouse_clicks_where_the_touchpad_left_the_cursor() {
    let mut feed = Feed::new();
    feed.touchpad(MotionAction::HoverMove, 1, &[at(40.0, 20.0)]);
    feed.motion.capture_changed(true);
    let pressed = feed.motion.decode(
        &Motion {
            device: 5,
            source: SOURCE_MOUSE_RELATIVE,
            action: MotionAction::Down,
            action_index: 0,
            action_button: 0,
            buttons: button::PRIMARY,
            canceled: false,
            modifiers: Modifiers::NONE,
            time: Some(EventTime::from_nanos(2_000_000)),
            pointers: &[pointer(0, Tool::Mouse, at(0.0, 0.0))],
        },
        SCALE,
        &|_, _| None,
        sensing(SOURCE_MOUSE_RELATIVE),
        feed.now,
    );
    let place = pressed
        .iter()
        .filter_map(PlatformInput::as_pointer)
        .find_map(|event| match event {
            PointerEvent::Down(press) => Some(press.sample.position.get()),
            _ => None,
        })
        .expect("a click of the locked mouse");
    assert_eq!((place.x, place.y), (20.0, 10.0));
}

/// The system tells no release of a button held as the capture ends: the press
/// is cancelled with the capture, and an event of the mouse read after it, or
/// before the grant, is of no lock and delivers nothing.
///
/// Red-check: forget the press with the capture.
/// ```diff
/// src/input/android.rs
/// -            if !std::mem::replace(&mut self.captured, held) || held {
/// +            if !std::mem::replace(&mut self.captured, held) || !held {
/// ```
#[test]
fn a_press_held_as_the_capture_ends_is_cancelled() {
    let mut feed = Feed::new();
    let mouse = |x, y| [pointer(0, Tool::Mouse, at(x, y))];
    let relative = |feed: &mut Feed, action, ms, buttons| {
        let events = feed.event(SOURCE_MOUSE_RELATIVE, action, ms, buttons, &mouse(3.0, 0.0));
        moved_and_done(&events)
    };
    let nothing = (Vec::new(), Vec::new());
    feed.event(
        SOURCE_MOUSE,
        MotionAction::HoverMove,
        1,
        0,
        &mouse(40.0, 20.0),
    );
    assert_eq!(relative(&mut feed, MotionAction::Move, 2, 0), nothing);

    assert_eq!(
        verbs(&feed.motion.capture_changed(true)),
        Vec::<String>::new()
    );
    let pressed = relative(&mut feed, MotionAction::Down, 3, button::PRIMARY);
    assert_eq!(pressed.1, ["down 1"]);
    assert_eq!(verbs(&feed.motion.capture_changed(false)), ["cancel 1"]);
    assert_eq!(relative(&mut feed, MotionAction::Move, 4, 0), nothing);
    assert_eq!(
        verbs(&feed.motion.capture_changed(false)),
        Vec::<String>::new()
    );
}
