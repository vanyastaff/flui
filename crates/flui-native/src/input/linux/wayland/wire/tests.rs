//! The Wayland wire translation: what each kind of seat object's events
//! become, as a transcript of the input each window hears.

use std::time::Duration;

use flui_platform::input::pointer::{PanZoomPhase, PenTool, PointerEvent, TouchpadSwipePhase};

use super::*;

const WINDOW: NativeSurface = NativeSurface(1);
const OTHER: NativeSurface = NativeSurface(2);
const POINTER: NativeDevice = NativeDevice(1);
const TOUCHSCREEN: NativeDevice = NativeDevice(2);
const PEN: NativeDevice = NativeDevice(3);
const PINCHER: NativeDevice = NativeDevice(4);
const EPOCH: EventTime = EventTime::from_nanos(1_000_000_000);
const SEAT: SeatKey = SeatKey(1);
const OTHER_SEAT: SeatKey = SeatKey(2);

/// A seat's assembly whose clock's epoch is monotonic time zero.
fn assembly() -> SeatAssembly {
    SeatAssembly::new(NativeClock::new(EPOCH, Duration::ZERO, None))
}

/// The time of an event stamped at `ms` that arrived then.
fn at(ms: u32) -> WireTime {
    WireTime::stamped(
        ms,
        u64::from(ms),
        EventTime::from_nanos(EPOCH.as_nanos() + u64::from(ms) * 1_000_000),
    )
}

/// An assembly whose seat announced its pointer, touchscreen and eraser, as
/// the dispatch does when the seat's capabilities and tools arrive.
fn seated() -> SeatAssembly {
    let mut assembly = assembly();
    for (device, kind) in [
        (POINTER, PointerKind::Mouse),
        (TOUCHSCREEN, PointerKind::Touch),
        (PEN, ERASER),
    ] {
        let _announced = assembly.assemble(SeatWire {
            time: at(1),
            event: SeatEvent::DeviceAdded {
                device,
                kind,
                seat: SEAT,
            },
        });
    }
    assembly
}

/// Feed `events` at increasing times and transcribe what each window heard.
fn feed(assembly: &mut SeatAssembly, events: &[SeatEvent]) -> Vec<String> {
    let mut lines = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let ms = 10 + 2 * u32::try_from(index).expect("few events");
        for input_route in assembly.assemble(SeatWire {
            time: at(ms),
            event: *event,
        }) {
            let line = match input_route {
                InputRoute::To(surface, input) => format!("s{} {}", surface.0, describe(&input)),
                InputRoute::Everywhere(input) => format!("all {}", describe(&input)),
            };
            lines.push(line);
        }
    }
    lines
}

fn describe(input: &PlatformInput) -> String {
    match input {
        PlatformInput::Pointer(event) => pointer(event),
        PlatformInput::PointerFrame(frame) => format!(
            "frame[{}]",
            frame
                .events()
                .iter()
                .map(pointer)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => format!("{other:?}"),
    }
}

fn pointer(event: &PointerEvent) -> String {
    let head = |verb: &str, info: &flui_platform::input::pointer::PointerSource| {
        format!("{verb} p{} {:?}", info.id.get(), info.kind)
    };
    match event {
        PointerEvent::Enter(signal) => head("enter", &signal.pointer),
        PointerEvent::Leave(signal) => head("leave", &signal.pointer),
        PointerEvent::Down(press) => {
            let pressure = press
                .sample
                .pressure
                .map_or_default(|pressure| format!(" pressure {}", pressure.get()));
            let size = press
                .sample
                .contact_size
                .map_or_default(|size| format!(" size {:?}", size.get()));
            format!(
                "{} {:?} at {:?}{pressure}{size}",
                head("down", &press.pointer),
                press.button(),
                press.sample.position.get()
            )
        }
        PointerEvent::Up(release) => {
            format!("{} {:?}", head("up", &release.pointer), release.button())
        }
        PointerEvent::Move(movement) => format!(
            "{} at {:?}",
            head("move", &movement.pointer),
            movement.current().position.get()
        ),
        PointerEvent::Cancel(cancel) => {
            format!("{} {:?}", head("cancel", &cancel.pointer), cancel.reason)
        }
        PointerEvent::Scroll(scroll) => format!(
            "{} {:?} {},{} {:?} {:?}",
            head("scroll", &scroll.pointer),
            scroll.delta.unit(),
            scroll.delta.x(),
            scroll.delta.y(),
            scroll.precision,
            scroll.phase
        ),
        PointerEvent::PanZoom(gesture) => {
            let position = gesture.position.get();
            let phase = match gesture.phase {
                PanZoomPhase::Start => "start".to_owned(),
                PanZoomPhase::Update(transform) => {
                    format!(
                        "update {:.3} {:.3}",
                        transform.scale(),
                        transform.rotation()
                    )
                }
                PanZoomPhase::End => "end".to_owned(),
                _ => "cancelled".to_owned(),
            };
            format!(
                "{} {phase} at {},{}",
                head("pinch", gesture.pointer()),
                position.x,
                position.y
            )
        }
        PointerEvent::TouchpadHold(hold) => {
            let position = hold.position.get();
            format!(
                "{} {:?} at {},{}",
                head("hold", hold.pointer()).replace(" Trackpad", ""),
                hold.phase,
                position.x,
                position.y
            )
        }
        PointerEvent::TouchpadSwipe(swipe) => {
            let position = swipe.position.get();
            let phase = match swipe.phase {
                TouchpadSwipePhase::Update(travel) => {
                    format!("travel ({}, {})", travel.get().dx, travel.get().dy)
                }
                phase => format!("{phase:?}"),
            };
            format!(
                "{} {} {phase} at {},{}",
                head("swipe", swipe.pointer()).replace(" Trackpad", ""),
                swipe.fingers,
                position.x,
                position.y
            )
        }
        PointerEvent::RawMotion(motion) => format!(
            "{} {},{} {:?} resting at {:?}",
            head("raw", &motion.pointer),
            motion.delta.x(),
            motion.delta.y(),
            motion.acceleration,
            motion
                .position
                .map(flui_platform::input::pointer::PointerPosition::get)
        ),
        PointerEvent::DeviceAdded(change) => format!("added {:?}", change.kind),
        PointerEvent::DeviceRemoved(change) => format!("removed {:?}", change.kind),
        other => format!("{other:?}"),
    }
}

fn mouse(event: PointerWire) -> SeatEvent {
    SeatEvent::Pointer {
        device: POINTER,
        event,
    }
}

fn touch(event: TouchWire) -> SeatEvent {
    SeatEvent::Touch {
        device: TOUCHSCREEN,
        event,
    }
}

const ERASER: PointerKind = PointerKind::Pen {
    tool: PenTool::Eraser,
};

fn eraser(event: ToolWire) -> SeatEvent {
    SeatEvent::Tool {
        device: PEN,
        kind: ERASER,
        event,
    }
}

fn pinch(event: PinchWire) -> SeatEvent {
    SeatEvent::Pinch {
        device: PINCHER,
        pointer: POINTER,
        event,
    }
}

const BTN_LEFT: u32 = 0x110;

/// A mouse is one pointer from its enter to its leave, its buttons pressed
/// and released where it is.
#[test]
fn a_mouse_is_one_pointer_from_enter_to_leave() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 10.0,
                y: 20.0,
            }),
            mouse(PointerWire::Frame),
            mouse(PointerWire::Motion { x: 12.5, y: 21.0 }),
            mouse(PointerWire::Frame),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: true,
                serial: 0,
            }),
            mouse(PointerWire::Frame),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: false,
                serial: 0,
            }),
            mouse(PointerWire::Frame),
            mouse(PointerWire::Leave),
            mouse(PointerWire::Frame),
        ],
    );
    assert_eq!(
        lines,
        [
            "s1 enter p1 Mouse",
            "s1 move p1 Mouse at Point { x: 12.5, y: 21.0 }",
            "s1 down p1 Mouse PRIMARY at Point { x: 12.5, y: 21.0 }",
            "s1 up p1 Mouse PRIMARY",
            "s1 leave p1 Mouse",
        ]
    );
}

/// A pointer the window holds in place moves by its relative motion: raw
/// motion of the pointer it is, unaccelerated, at the place it rests, and
/// no move.
#[test]
fn a_locked_pointer_moves_by_its_raw_motion() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 10.0,
                y: 20.0,
            }),
            mouse(PointerWire::Frame),
            mouse(PointerWire::RawMotion {
                surface: WINDOW,
                dx: 3.5,
                dy: -2.0,
            }),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: true,
                serial: 0,
            }),
            mouse(PointerWire::Frame),
        ],
    );
    assert_eq!(
        lines,
        [
            "s1 enter p1 Mouse",
            "s1 raw p1 Mouse 3.5,-2 None resting at Some(Point { x: 10.0, y: 20.0 })",
            "s1 down p1 Mouse PRIMARY at Point { x: 10.0, y: 20.0 }",
        ]
    );
}

/// A compositor that takes the pointer while a button is held sends no
/// release: the press is cancelled at the leave, before it.
#[test]
fn a_leave_with_a_button_held_cancels_the_press() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 1.0,
                y: 1.0,
            }),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: true,
                serial: 0,
            }),
            mouse(PointerWire::Leave),
            mouse(PointerWire::Frame),
        ],
    );
    assert_eq!(
        &lines[2..],
        ["s1 cancel p1 Mouse CaptureLost", "s1 leave p1 Mouse"],
        "{lines:?}"
    );
}

/// A wheel frame is one step in detents from its `value120`, notched when
/// whole and precise when not, or from its discrete notches; its pixel
/// value is not added on top.
#[test]
fn a_wheel_frame_is_one_step_in_detents() {
    let enter = mouse(PointerWire::Enter {
        surface: WINDOW,
        x: 5.0,
        y: 5.0,
    });
    for (case, events, expected) in [
        (
            "a notch down",
            vec![
                PointerWire::AxisSource(AxisSource::Wheel),
                PointerWire::Axis {
                    axis: Axis::Vertical,
                    value: 15.0,
                },
                PointerWire::AxisValue120 {
                    axis: Axis::Vertical,
                    value120: 120,
                },
            ],
            "s1 scroll p1 Mouse Detents 0,1 Notched None",
        ),
        (
            "half a notch right",
            vec![
                PointerWire::AxisSource(AxisSource::WheelTilt),
                PointerWire::Axis {
                    axis: Axis::Horizontal,
                    value: 7.5,
                },
                PointerWire::AxisValue120 {
                    axis: Axis::Horizontal,
                    value120: 60,
                },
            ],
            "s1 scroll p1 Mouse Detents 0.5,0 Precise None",
        ),
        (
            "two notches up, discrete",
            vec![
                PointerWire::AxisSource(AxisSource::Wheel),
                PointerWire::Axis {
                    axis: Axis::Vertical,
                    value: -30.0,
                },
                PointerWire::AxisDiscrete {
                    axis: Axis::Vertical,
                    discrete: -2,
                },
            ],
            "s1 scroll p1 Mouse Detents 0,-2 Notched None",
        ),
        (
            "a continuous source",
            vec![
                PointerWire::AxisSource(AxisSource::Continuous),
                PointerWire::Axis {
                    axis: Axis::Vertical,
                    value: 3.25,
                },
            ],
            "s1 scroll p1 Mouse Pixels 0,3.25 Precise None",
        ),
    ] {
        let mut wire = vec![enter, mouse(PointerWire::Frame)];
        wire.extend(events.into_iter().map(mouse));
        wire.push(mouse(PointerWire::Frame));
        let lines = feed(&mut seated(), &wire);
        assert_eq!(&lines[1..], [expected], "{case}: {lines:?}");
    }
}

/// A version 9 seat says whether the fingers moved against the scroll
/// (natural scrolling): the scroll carries it, the stop that ends the scroll
/// keeps it, and a seat that never says leaves it unknown.
#[test]
fn a_scroll_carries_the_direction_the_compositor_reports() {
    use flui_platform::input::pointer::ScrollInversion;

    let directions = |frames: &[&[PointerWire]]| {
        let mut assembly = seated();
        let mut wire = vec![
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 5.0,
                y: 5.0,
            }),
            mouse(PointerWire::Frame),
        ];
        for frame in frames {
            wire.extend(frame.iter().copied().map(mouse));
            wire.push(mouse(PointerWire::Frame));
        }
        let mut out = Vec::new();
        for (index, event) in wire.into_iter().enumerate() {
            let ms = 10 + 2 * u32::try_from(index).expect("few events");
            for input_route in assembly.assemble(SeatWire {
                time: at(ms),
                event,
            }) {
                if let InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Scroll(scroll))) =
                    input_route
                {
                    out.push(scroll.inversion);
                }
            }
        }
        out
    };
    let finger = |inverted: Option<bool>| {
        let mut frame = vec![PointerWire::AxisSource(AxisSource::Finger)];
        frame.extend(inverted.map(|inverted| PointerWire::AxisRelativeDirection {
            axis: Axis::Vertical,
            inverted,
        }));
        frame.push(PointerWire::Axis {
            axis: Axis::Vertical,
            value: 4.0,
        });
        frame
    };
    let stop = [
        PointerWire::AxisSource(AxisSource::Finger),
        PointerWire::AxisStop(Axis::Vertical),
    ];
    assert_eq!(
        directions(&[&finger(Some(true)), &stop]),
        [
            ScrollInversion::InvertedFromDevice,
            ScrollInversion::InvertedFromDevice
        ],
        "natural scrolling, and the stop that ends it"
    );
    assert_eq!(
        directions(&[&finger(Some(false))]),
        [ScrollInversion::FromDevice]
    );
    assert_eq!(
        directions(&[&finger(None), &stop]),
        [ScrollInversion::Unknown, ScrollInversion::Unknown],
        "a seat before version 9 does not say"
    );
}

/// Fingers on a touchpad scroll in phases: the first frame begins, the next
/// change, and the stop at the lift ends; a leave mid-scroll cancels it.
#[test]
fn a_finger_scroll_is_phased_until_its_stop() {
    let fingers = |value: f64| {
        [
            mouse(PointerWire::AxisSource(AxisSource::Finger)),
            mouse(PointerWire::Axis {
                axis: Axis::Vertical,
                value,
            }),
            mouse(PointerWire::Frame),
        ]
    };
    let mut wire = vec![
        mouse(PointerWire::Enter {
            surface: WINDOW,
            x: 5.0,
            y: 5.0,
        }),
        mouse(PointerWire::Frame),
    ];
    wire.extend(fingers(4.0));
    wire.extend(fingers(8.0));
    wire.extend([
        mouse(PointerWire::AxisSource(AxisSource::Finger)),
        mouse(PointerWire::AxisStop(Axis::Vertical)),
        mouse(PointerWire::Frame),
    ]);
    wire.extend(fingers(2.0));
    wire.push(mouse(PointerWire::Leave));
    let lines = feed(&mut seated(), &wire);
    assert_eq!(
        &lines[1..],
        [
            "s1 scroll p1 Mouse Pixels 0,4 Precise Some(Began)",
            "s1 scroll p1 Mouse Pixels 0,8 Precise Some(Changed)",
            "s1 scroll p1 Mouse Pixels 0,0 Precise Some(Ended)",
            "s1 scroll p1 Mouse Pixels 0,2 Precise Some(Began)",
            "s1 scroll p1 Mouse Pixels 0,0 Precise Some(Cancelled)",
            "s1 leave p1 Mouse",
        ],
        "{lines:?}"
    );
}

/// The touches one frame closes are one pointer frame, each with the
/// contact size its shape gave; a lifted label is a new pointer when it
/// comes back; a cancel ends every touch still down.
#[test]
fn the_touches_of_a_frame_are_one_pointer_frame() {
    let lines = feed(
        &mut seated(),
        &[
            touch(TouchWire::Down {
                surface: WINDOW,
                id: 0,
                x: 10.0,
                y: 10.0,
                serial: 0,
            }),
            touch(TouchWire::Down {
                surface: WINDOW,
                id: 1,
                x: 30.0,
                y: 10.0,
                serial: 0,
            }),
            touch(TouchWire::Shape {
                id: 1,
                major: 8.0,
                minor: 6.0,
            }),
            touch(TouchWire::Frame),
            touch(TouchWire::Up { id: 0 }),
            touch(TouchWire::Frame),
            touch(TouchWire::Down {
                surface: WINDOW,
                id: 0,
                x: 12.0,
                y: 12.0,
                serial: 0,
            }),
            touch(TouchWire::Frame),
            touch(TouchWire::Cancel),
        ],
    );
    assert_eq!(
        lines,
        [
            "s1 frame[down p2 Touch PRIMARY at Point { x: 10.0, y: 10.0 }, \
             down p3 Touch PRIMARY at Point { x: 30.0, y: 10.0 } size Size { width: 8.0, height: 6.0 }]",
            "s1 up p2 Touch PRIMARY",
            "s1 down p4 Touch PRIMARY at Point { x: 12.0, y: 12.0 }",
            "s1 cancel p3 Touch Platform",
            "s1 cancel p4 Touch Platform",
        ],
        "{lines:?}"
    );
}

/// A tablet tool's frame becomes its enter, its press with the axes it
/// holds, its lift and its leave; an eraser is the pen's eraser.
#[test]
fn a_tablet_frame_is_one_reading_per_change() {
    let lines = feed(
        &mut seated(),
        &[
            eraser(ToolWire::ProximityIn { surface: WINDOW }),
            eraser(ToolWire::Motion { x: 40.0, y: 50.0 }),
            eraser(ToolWire::Frame),
            eraser(ToolWire::Pressure(65_535)),
            eraser(ToolWire::Down { serial: 0 }),
            eraser(ToolWire::Frame),
            eraser(ToolWire::Up),
            eraser(ToolWire::ProximityOut),
            eraser(ToolWire::Frame),
        ],
    );
    assert_eq!(
        lines,
        [
            "s1 enter p2 Pen { tool: Eraser }",
            "s1 move p2 Pen { tool: Eraser } at Point { x: 40.0, y: 50.0 }",
            "s1 down p2 Pen { tool: Eraser } PRIMARY at Point { x: 40.0, y: 50.0 } pressure 1",
            "s1 up p2 Pen { tool: Eraser } PRIMARY",
            "s1 leave p2 Pen { tool: Eraser }",
        ],
        "{lines:?}"
    );
}

/// A pinch is one pan-zoom about the cursor: each update's scale is taken
/// as its own factor of the scale since the start, its rotation in
/// clockwise radians, and its translation moves the focal point; one update
/// reaches the window as one update, its scale and rotation together.
#[test]
fn a_pinch_is_one_pan_zoom_about_the_cursor() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 100.0,
                y: 80.0,
            }),
            mouse(PointerWire::Frame),
            pinch(PinchWire::Begin { surface: WINDOW }),
            pinch(PinchWire::Update {
                dx: 0.0,
                dy: 0.0,
                scale: 1.5,
                rotation: 0.0,
            }),
            pinch(PinchWire::Update {
                dx: 10.0,
                dy: -5.0,
                scale: 3.0,
                rotation: 90.0,
            }),
            pinch(PinchWire::End { cancelled: false }),
        ],
    );
    assert_eq!(
        &lines[1..],
        [
            // A pinch's gesture object is announced by its first reading.
            "all added Trackpad",
            "s1 pinch p2 Trackpad start at 100,80",
            "s1 pinch p2 Trackpad update 1.500 0.000 at 100,80",
            "s1 pinch p2 Trackpad update 3.000 1.571 at 110,75",
            "s1 pinch p2 Trackpad end at 110,75",
        ],
        "{lines:?}"
    );
}

fn swiper(event: SwipeWire) -> SeatEvent {
    SeatEvent::Swipe {
        device: PINCHER,
        pointer: POINTER,
        event,
    }
}

fn holder(event: HoldWire) -> SeatEvent {
    SeatEvent::Hold {
        device: PINCHER,
        pointer: POINTER,
        event,
    }
}

/// A swipe is one gesture of its finger count where the cursor rests: its
/// steps sum into its travel, the cursor stays put, and its end is its own;
/// a step of a swipe that never began reaches no window.
#[test]
fn a_swipe_is_one_gesture_where_the_cursor_rests() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 100.0,
                y: 80.0,
            }),
            mouse(PointerWire::Frame),
            swiper(SwipeWire::Update { dx: 5.0, dy: 0.0 }),
            swiper(SwipeWire::Begin {
                surface: WINDOW,
                fingers: 3,
            }),
            swiper(SwipeWire::Update { dx: -12.5, dy: 2.0 }),
            swiper(SwipeWire::Update { dx: -20.0, dy: 0.0 }),
            swiper(SwipeWire::End { cancelled: false }),
            swiper(SwipeWire::Begin {
                surface: WINDOW,
                fingers: 4,
            }),
            swiper(SwipeWire::End { cancelled: true }),
        ],
    );
    assert_eq!(
        &lines[1..],
        [
            "all added Trackpad",
            "s1 swipe p2 3 Start at 100,80",
            "s1 swipe p2 3 travel (-12.5, 2) at 100,80",
            "s1 swipe p2 3 travel (-32.5, 2) at 100,80",
            "s1 swipe p2 3 End at 100,80",
            "s1 swipe p3 4 Start at 100,80",
            "s1 swipe p3 4 Cancelled at 100,80",
        ],
        "{lines:?}"
    );
}

/// Fingers resting on the touchpad are a hold where the cursor is, until
/// they lift or start another gesture; a seat removed mid-hold ends it.
#[test]
fn a_hold_rests_until_it_lifts_or_a_gesture_starts() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 40.0,
                y: 30.0,
            }),
            mouse(PointerWire::Frame),
            holder(HoldWire::End { cancelled: false }),
            holder(HoldWire::Begin { surface: WINDOW }),
            holder(HoldWire::End { cancelled: false }),
            holder(HoldWire::Begin { surface: WINDOW }),
            holder(HoldWire::End { cancelled: true }),
            holder(HoldWire::Begin { surface: WINDOW }),
            SeatEvent::SeatRemoved(SEAT),
        ],
    );
    let held: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| line.contains("hold"))
        .collect();
    assert_eq!(
        held,
        [
            "s1 hold p2 Begin at 40,30",
            "s1 hold p2 End at 40,30",
            "s1 hold p3 Begin at 40,30",
            "s1 hold p3 Cancelled at 40,30",
            "s1 hold p4 Begin at 40,30",
            "s1 hold p4 Cancelled at 40,30",
        ],
        "{lines:?}"
    );
}

/// A device that goes ends its contacts' sequences first; every window
/// hears a device come and go.
#[test]
fn a_device_that_goes_ends_its_contacts() {
    let lines = feed(
        &mut assembly(),
        &[
            SeatEvent::DeviceAdded {
                device: POINTER,
                kind: PointerKind::Mouse,
                seat: SEAT,
            },
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 1.0,
                y: 1.0,
            }),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: true,
                serial: 0,
            }),
            SeatEvent::DeviceRemoved { device: POINTER },
        ],
    );
    assert_eq!(lines[0], "all added Mouse");
    assert_eq!(
        &lines[3..],
        [
            "s1 cancel p1 Mouse DeviceRemoved",
            "s1 leave p1 Mouse",
            "all removed Mouse"
        ],
        "{lines:?}"
    );
}

/// What a closed window held open ends unheard, and nothing of it reaches
/// another window.
#[test]
fn a_closed_windows_contacts_end_unheard() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: OTHER,
                x: 1.0,
                y: 1.0,
            }),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: true,
                serial: 0,
            }),
            SeatEvent::SurfaceGone(OTHER),
            mouse(PointerWire::Button {
                code: BTN_LEFT,
                pressed: false,
                serial: 0,
            }),
            mouse(PointerWire::Leave),
            mouse(PointerWire::Frame),
        ],
    );
    assert_eq!(lines.len(), 2, "only the enter and press: {lines:?}");
}

/// The compositor's stamp is placed on the event timeline through the
/// monotonic clock while it lies near it, wrap included; a stamp on another
/// clock, and an event without one, take the arrival.
#[test]
fn a_stamp_off_the_monotonic_clock_takes_the_arrival() {
    let arrival = EventTime::from_nanos(77);
    let wrap = 1_u64 << 32;
    for (case, time, expected) in [
        (
            "on the clock",
            WireTime::stamped(5_000, 5_004, arrival),
            ReadingTime::coarse(NativeTime::TickMillis {
                tick: 5_000,
                observed_ms: 5_004,
            }),
        ),
        (
            "across the wrap",
            WireTime::stamped(u32::MAX - 1, wrap + 2, arrival),
            ReadingTime::coarse(NativeTime::TickMillis {
                tick: u32::MAX - 1,
                observed_ms: wrap + 2,
            }),
        ),
        (
            "another clock",
            WireTime::stamped(5_000, 9_000_000, arrival),
            ReadingTime::epoch(arrival),
        ),
        (
            "no stamp",
            WireTime::arrived(5_000, arrival),
            ReadingTime::epoch(arrival),
        ),
    ] {
        assert_eq!(time.reading_time(), expected, "{case}");
    }
}

/// The kernel's button codes are the owned buttons; a pen's barrel buttons
/// are the secondary and auxiliary ones, and the rest share the band.
#[test]
fn a_button_code_is_its_owned_button() {
    for (code, expected) in [
        (0x110, PointerButton::PRIMARY),
        (0x111, PointerButton::SECONDARY),
        (0x112, PointerButton::AUXILIARY),
        (0x113, PointerButton::BACK),
        (0x116, PointerButton::BACK),
        (0x114, PointerButton::FORWARD),
        (0x115, PointerButton::FORWARD),
        (0x14b, PointerButton::SECONDARY),
        (0x14c, PointerButton::AUXILIARY),
        (0x117, PointerButton::try_from(14).expect("in band")),
    ] {
        assert_eq!(button_of(code), expected, "{code:#x}");
    }
}

/// A cancelled pinch ends whole: its scale and its rotation both go, so the
/// next pinch starts a gesture of its own.
#[test]
fn a_cancelled_pinch_ends_whole() {
    let lines = feed(
        &mut seated(),
        &[
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 100.0,
                y: 80.0,
            }),
            pinch(PinchWire::Begin { surface: WINDOW }),
            pinch(PinchWire::Update {
                dx: 0.0,
                dy: 0.0,
                scale: 2.0,
                rotation: 30.0,
            }),
            pinch(PinchWire::End { cancelled: true }),
            pinch(PinchWire::Begin { surface: WINDOW }),
            pinch(PinchWire::Update {
                dx: 0.0,
                dy: 0.0,
                scale: 1.5,
                rotation: 0.0,
            }),
        ],
    );
    let pinches: Vec<&String> = lines.iter().filter(|line| line.contains("pinch")).collect();
    assert_eq!(
        pinches,
        [
            "s1 pinch p2 Trackpad start at 100,80",
            "s1 pinch p2 Trackpad update 2.000 0.524 at 100,80",
            "s1 pinch p2 Trackpad cancelled at 100,80",
            "s1 pinch p3 Trackpad start at 100,80",
            "s1 pinch p3 Trackpad update 1.500 0.000 at 100,80",
        ],
        "{lines:?}"
    );
}

/// A removed seat takes every device of it: a pen still down is cancelled as
/// removed, and every window hears the pen go; another seat's devices stay.
#[test]
fn a_removed_seat_ends_its_pens() {
    let mut assembly = seated();
    let other_pen = NativeDevice(9);
    let _announced = assembly.assemble(SeatWire {
        time: at(2),
        event: SeatEvent::DeviceAdded {
            device: other_pen,
            kind: ERASER,
            seat: OTHER_SEAT,
        },
    });
    let lines = feed(
        &mut assembly,
        &[
            eraser(ToolWire::ProximityIn { surface: WINDOW }),
            eraser(ToolWire::Motion { x: 4.0, y: 4.0 }),
            eraser(ToolWire::Down { serial: 0 }),
            eraser(ToolWire::Frame),
            SeatEvent::SeatRemoved(SEAT),
        ],
    );
    let ending: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("cancel") || line.contains("removed"))
        .collect();
    assert_eq!(
        ending,
        [
            "all removed Mouse",
            "all removed Touch",
            "s1 cancel p2 Pen { tool: Eraser } DeviceRemoved",
            "all removed Pen { tool: Eraser }",
        ],
        "{lines:?}"
    );
    let other = assembly.assemble(SeatWire {
        time: at(100),
        event: SeatEvent::DeviceRemoved { device: other_pen },
    });
    assert_eq!(other.len(), 1, "the other seat's pen was still present");
}

/// The modifiers a keyboard held leave with it: a click after the keyboard
/// left the window carries none.
#[test]
fn modifiers_leave_with_the_keyboard() {
    let mut assembly = seated();
    let modifiers_of_down = |input_routes: Vec<InputRoute>| {
        input_routes
            .into_iter()
            .find_map(|input_route| match input_route {
                InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Down(press))) => {
                    Some(press.modifiers)
                }
                _ => None,
            })
    };
    let mut step = |ms, event| {
        assembly.assemble(SeatWire {
            time: at(ms),
            event,
        })
    };
    let click = |pressed| {
        mouse(PointerWire::Button {
            code: BTN_LEFT,
            pressed,
            serial: 0,
        })
    };
    step(
        10,
        mouse(PointerWire::Enter {
            surface: WINDOW,
            x: 1.0,
            y: 1.0,
        }),
    );
    step(
        11,
        SeatEvent::Modifiers {
            seat: SEAT,
            modifiers: Modifiers::ALT,
        },
    );
    assert_eq!(
        modifiers_of_down(step(12, click(true))),
        Some(Modifiers::ALT)
    );
    step(13, click(false));
    step(14, SeatEvent::KeyboardLeft(SEAT));
    assert_eq!(
        modifiers_of_down(step(15, click(true))),
        Some(Modifiers::NONE),
        "the keyboard left with Alt"
    );
}

/// Every button change of a tablet frame is delivered, the fifth included,
/// so none is left held.
#[test]
fn every_button_of_a_tablet_frame_is_delivered() {
    let mut events = vec![
        eraser(ToolWire::ProximityIn { surface: WINDOW }),
        eraser(ToolWire::Motion { x: 4.0, y: 4.0 }),
        eraser(ToolWire::Frame),
    ];
    for pressed in [true, false] {
        events.extend((0..5).map(|index| {
            eraser(ToolWire::Button {
                code: 0x14b + index,
                pressed,
            })
        }));
        events.push(eraser(ToolWire::Frame));
    }
    let lines = feed(&mut seated(), &events);
    let pressed = lines.iter().filter(|line| line.contains("Pressed")).count();
    let released = lines
        .iter()
        .filter(|line| line.contains("Released"))
        .count();
    assert_eq!((pressed, released), (5, 5), "{lines:?}");
}

#[test]
/// A compositor that sends touch ids it never lifts, in a frame it never
/// closes, leaves `MAX_TOUCHES` open and a bounded frame: the rest are
/// refused, and a cancel ends exactly the held ones.
fn a_touchscreen_holds_a_bounded_number_of_touches() {
    let mut assembly = seated();
    let downs: Vec<SeatEvent> = (0..10_000)
        .map(|id| {
            touch(TouchWire::Down {
                surface: WINDOW,
                id,
                x: 10.0,
                y: 10.0,
                serial: 0,
            })
        })
        .collect();
    let mut lines = feed(&mut assembly, &downs);
    let state = &assembly.touches[0];
    assert!(state.open.len() <= MAX_TOUCHES, "{} open", state.open.len());
    assert!(
        state.steps.len() <= MAX_TOUCH_STEPS,
        "{} steps",
        state.steps.len()
    );

    lines.extend(feed(
        &mut assembly,
        &[touch(TouchWire::Frame), touch(TouchWire::Cancel)],
    ));
    let count = |verb: &str| {
        lines
            .iter()
            .map(|line| line.matches(verb).count())
            .sum::<usize>()
    };
    assert_eq!(count("down p"), MAX_TOUCHES, "{lines:?}");
    assert_eq!(count("cancel p"), MAX_TOUCHES, "{lines:?}");
}

#[test]
/// A compositor that sends tablet buttons in a frame it never closes has the
/// frame delivered in parts: what it gathers stays bounded.
fn a_tablet_frame_gathers_a_bounded_number_of_buttons() {
    let mut assembly = seated();
    let mut events = vec![
        eraser(ToolWire::ProximityIn { surface: WINDOW }),
        eraser(ToolWire::Motion { x: 4.0, y: 4.0 }),
        eraser(ToolWire::Frame),
    ];
    events.extend((0..10_000).map(|code| {
        eraser(ToolWire::Button {
            code,
            pressed: code % 2 == 0,
        })
    }));
    let lines = feed(&mut assembly, &events);
    let gathered = assembly.tools[0].frame.buttons.len();
    assert!(gathered <= MAX_FRAME_BUTTONS, "{gathered} buttons gathered");
    assert!(
        lines.iter().any(|line| line.contains("Pressed")),
        "the parts are delivered"
    );
}

/// Each press is named by the serial of the event that began it, whichever device made it and
/// whether it ended since, until its seat goes. A frame that brings two touches names each by its
/// own.
#[test]
fn a_press_keeps_the_serial_it_was_reported_by() {
    let mut assembly = seated();
    let button = |pressed, serial| PointerWire::Button {
        code: BTN_LEFT,
        pressed,
        serial,
    };
    let down = |id, serial| TouchWire::Down {
        surface: WINDOW,
        id,
        x: 10.0,
        y: 10.0,
        serial,
    };
    let events = [
        mouse(PointerWire::Enter {
            surface: WINDOW,
            x: 10.0,
            y: 20.0,
        }),
        mouse(button(true, 31)),
        mouse(button(false, 32)),
        touch(down(0, 41)),
        touch(down(1, 42)),
        touch(TouchWire::Frame),
        eraser(ToolWire::ProximityIn { surface: WINDOW }),
        eraser(ToolWire::Down { serial: 51 }),
        eraser(ToolWire::Frame),
        eraser(ToolWire::Up),
        eraser(ToolWire::Frame),
    ];
    let mut presses = Vec::new();
    for (index, event) in events.into_iter().enumerate() {
        let time = at(10 + u32::try_from(index).expect("few events"));
        for input_route in assembly.assemble(SeatWire { time, event }) {
            let InputRoute::To(_, input) = input_route else {
                continue;
            };
            let events = match input {
                PlatformInput::Pointer(event) => vec![event],
                PlatformInput::PointerFrame(frame) => frame.into_events(),
                _ => Vec::new(),
            };
            presses.extend(events.iter().filter_map(|event| match event {
                PointerEvent::Down(down) => down.press(),
                _ => None,
            }));
        }
    }
    let serials = |assembly: &SeatAssembly| -> Vec<Option<u32>> {
        let named = presses.iter().map(|press| assembly.press_named(*press));
        named.map(|named| Some(named?.serial)).collect()
    };
    assert_eq!(serials(&assembly), [Some(31), Some(41), Some(42), Some(51)]);
    let _ended = assembly.assemble(SeatWire {
        time: at(60),
        event: SeatEvent::SeatRemoved(SEAT),
    });
    assert_eq!(serials(&assembly), [None; 4]);
}

/// A seat clicked without end keeps its newest presses alone.
#[test]
fn the_oldest_press_is_forgotten() {
    let mut assembly = seated();
    let enter = PointerWire::Enter {
        surface: WINDOW,
        x: 10.0,
        y: 20.0,
    };
    let mut input = |event| {
        let time = at(10);
        assembly.assemble(SeatWire { time, event })
    };
    let _entered = input(mouse(enter));
    let mut presses = Vec::new();
    for serial in 0..40 {
        for pressed in [true, false] {
            let code = BTN_LEFT;
            let button = mouse(PointerWire::Button {
                code,
                pressed,
                serial,
            });
            presses.extend(
                input(button)
                    .iter()
                    .filter_map(|input_route| match input_route {
                        InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Down(down))) => {
                            down.press()
                        }
                        _ => None,
                    }),
            );
        }
    }
    let kept = (presses.iter()).filter_map(|press| Some(assembly.press_named(*press)?.serial));
    assert_eq!(kept.collect::<Vec<u32>>(), (8..40).collect::<Vec<u32>>());
}

#[test]
fn overlapping_or_cross_surface_touchpad_gestures_cancel_prior_surface() {
    use flui_platform::input::pointer::{PanZoomPhase, TouchpadHoldPhase, TouchpadSwipePhase};
    const OTHER: NativeSurface = NativeSurface(2);

    // 1. Overlapping PinchWire::Begin on same surface cancels and resets scale/rotation.
    {
        let mut assembly = seated();
        let mut send = |ms: u32, event: SeatEvent| {
            assembly.assemble(SeatWire {
                time: at(ms),
                event,
            })
        };
        let _ = send(
            1,
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 10.0,
                y: 20.0,
            }),
        );
        let mut phases = Vec::new();
        for (ms, ev) in [
            (2, pinch(PinchWire::Begin { surface: WINDOW })),
            (
                3,
                pinch(PinchWire::Update {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 2.0,
                    rotation: 30.0,
                }),
            ),
            (4, pinch(PinchWire::Begin { surface: WINDOW })),
            (
                5,
                pinch(PinchWire::Update {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 1.5,
                    rotation: 0.0,
                }),
            ),
        ] {
            for input_route in send(ms, ev) {
                if let InputRoute::To(surface, PlatformInput::Pointer(PointerEvent::PanZoom(pz))) =
                    input_route
                {
                    phases.push((surface, pz.phase));
                }
            }
        }
        assert!(
            matches!(
                phases.as_slice(),
                [
                    (WINDOW, PanZoomPhase::Start),
                    (WINDOW, PanZoomPhase::Update(_)),
                    (WINDOW, PanZoomPhase::Cancelled),
                    (WINDOW, PanZoomPhase::Start),
                    (WINDOW, PanZoomPhase::Update(t)),
                ] if (t.scale() - 1.5).abs() < 1e-6 && t.rotation().abs() < 1e-6
            ),
            "overlapping Wayland PinchBegin must cancel prior pinch and reset transform: {phases:?}"
        );
    }

    // 2. Cross-surface Pinch/Swipe/Hold Begin must cancel prior surface before starting on OTHER.
    {
        let mut assembly = seated();
        let mut send = |ms: u32, event: SeatEvent| {
            assembly.assemble(SeatWire {
                time: at(ms),
                event,
            })
        };
        let _ = send(
            1,
            mouse(PointerWire::Enter {
                surface: WINDOW,
                x: 10.0,
                y: 20.0,
            }),
        );

        let _ = send(2, pinch(PinchWire::Begin { surface: WINDOW }));
        let cross_pinch = send(3, pinch(PinchWire::Begin { surface: OTHER }));
        let pz: Vec<_> = cross_pinch
            .into_iter()
            .filter_map(|r| match r {
                InputRoute::To(s, PlatformInput::Pointer(PointerEvent::PanZoom(p))) => {
                    Some((s, matches!(p.phase, PanZoomPhase::Cancelled)))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            pz,
            vec![(WINDOW, true), (OTHER, false)],
            "cross-surface PinchBegin must cancel WINDOW before starting on OTHER"
        );

        let _ = send(
            4,
            SeatEvent::Swipe {
                device: PINCHER,
                pointer: POINTER,
                event: SwipeWire::Begin {
                    surface: WINDOW,
                    fingers: 3,
                },
            },
        );
        let cross_swipe = send(
            5,
            SeatEvent::Swipe {
                device: PINCHER,
                pointer: POINTER,
                event: SwipeWire::Begin {
                    surface: OTHER,
                    fingers: 4,
                },
            },
        );
        let sw: Vec<_> = cross_swipe
            .into_iter()
            .filter_map(|r| match r {
                InputRoute::To(s, PlatformInput::Pointer(PointerEvent::TouchpadSwipe(ev))) => {
                    Some((s, ev.phase))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            sw,
            vec![
                (WINDOW, TouchpadSwipePhase::Cancelled),
                (OTHER, TouchpadSwipePhase::Start),
            ],
            "cross-surface SwipeBegin must cancel WINDOW before starting on OTHER"
        );

        let _ = send(6, holder(HoldWire::Begin { surface: WINDOW }));
        let cross_hold = send(7, holder(HoldWire::Begin { surface: OTHER }));
        let hd: Vec<_> = cross_hold
            .into_iter()
            .filter_map(|r| match r {
                InputRoute::To(s, PlatformInput::Pointer(PointerEvent::TouchpadHold(ev))) => {
                    Some((s, ev.phase))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            hd,
            vec![
                (WINDOW, TouchpadHoldPhase::Cancelled),
                (OTHER, TouchpadHoldPhase::Begin),
            ],
            "cross-surface HoldBegin must cancel WINDOW before starting on OTHER"
        );
    }
}

#[test]
fn tool_sensors_reset_on_proximity_out_and_surface_gone() {
    let mut assembly = seated();
    let mut send = |ms: u32, event| {
        assembly.assemble(SeatWire {
            time: at(ms),
            event,
        })
    };

    // Enter proximity, apply pressure, then leave proximity without Pressure(0).
    let _ = send(1, eraser(ToolWire::ProximityIn { surface: WINDOW }));
    let _ = send(1, eraser(ToolWire::Motion { x: 10.0, y: 10.0 }));
    let _ = send(1, eraser(ToolWire::Pressure(49_152)));
    let _ = send(1, eraser(ToolWire::Frame));
    let _ = send(2, eraser(ToolWire::ProximityOut));
    let _ = send(2, eraser(ToolWire::Frame));

    // Re-enter proximity hovering without any new pressure event: sensors must be cleared.
    let _ = send(3, eraser(ToolWire::ProximityIn { surface: WINDOW }));
    let _ = send(3, eraser(ToolWire::Motion { x: 20.0, y: 20.0 }));
    let reenter = send(3, eraser(ToolWire::Frame));
    let reenter_moves: Vec<_> = reenter
        .iter()
        .filter_map(|r| match r {
            InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Move(m))) => Some(m),
            _ => None,
        })
        .collect();
    assert!(
        !reenter_moves.is_empty(),
        "re-entering proximity must emit a hover Move"
    );
    assert!(
        reenter_moves.iter().all(|m| m.current().pressure.is_none()),
        "re-entering proximity after ProximityOut must not carry stale pressure"
    );

    // Apply pressure again, then close the surface without ProximityOut.
    let _ = send(4, eraser(ToolWire::Pressure(49_152)));
    let _ = send(4, eraser(ToolWire::Frame));
    let _ = send(5, SeatEvent::SurfaceGone(WINDOW));

    // Re-enter proximity on OTHER without a new pressure event: sensors must be cleared.
    let _ = send(6, eraser(ToolWire::ProximityIn { surface: OTHER }));
    let _ = send(6, eraser(ToolWire::Motion { x: 30.0, y: 30.0 }));
    let after_gone = send(6, eraser(ToolWire::Frame));
    let gone_moves: Vec<_> = after_gone
        .iter()
        .filter_map(|r| match r {
            InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Move(m))) => Some(m),
            _ => None,
        })
        .collect();
    assert!(
        !gone_moves.is_empty(),
        "re-entering proximity after SurfaceGone must emit a hover Move"
    );
    assert!(
        gone_moves.iter().all(|m| m.current().pressure.is_none()),
        "re-entering proximity after SurfaceGone must not carry stale pressure"
    );
}

#[test]
fn tablet_tool_distance_decodes_and_clamps_overshoot() {
    let mut assembly = seated();
    let eraser = |event| SeatEvent::Tool {
        device: PEN,
        kind: ERASER,
        event,
    };
    let mut send = |ms: u32, event| {
        assembly.assemble(SeatWire {
            time: at(ms),
            event,
        })
    };
    let _ = send(10, eraser(ToolWire::ProximityIn { surface: WINDOW }));
    let _ = send(10, eraser(ToolWire::Motion { x: 10.0, y: 20.0 }));
    let _ = send(10, eraser(ToolWire::Distance(32_768)));
    let mid = send(10, eraser(ToolWire::Frame));
    let mid_dist = mid
        .iter()
        .find_map(|r| match r {
            InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Move(m))) => m
                .current()
                .hover_distance
                .map(flui_platform::input::pointer::HoverDistance::get),
            _ => None,
        })
        .expect("hover move with distance");
    assert!((mid_dist - (32_768.0 / 65_535.0)).abs() < 1e-4);

    // Overshoot past 65_535 clamps to 1.0 instead of cancelling the pen contact.
    let _ = send(12, eraser(ToolWire::Motion { x: 12.0, y: 20.0 }));
    let _ = send(12, eraser(ToolWire::Distance(99_999)));
    let clamped = send(12, eraser(ToolWire::Frame));
    let max_dist = clamped
        .iter()
        .find_map(|r| match r {
            InputRoute::To(_, PlatformInput::Pointer(PointerEvent::Move(m))) => m
                .current()
                .hover_distance
                .map(flui_platform::input::pointer::HoverDistance::get),
            _ => None,
        })
        .expect("clamped hover move");
    assert_eq!(max_dist, 1.0_f32);
}
