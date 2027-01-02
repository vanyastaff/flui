use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::EventTime;
use flui_platform::PlatformInput;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::pointer::{
    CancelReason, PenTool, PointerButton, PointerEvent, PointerKind, ScrollPrecision, ScrollUnit,
};

use super::{
    Axis, AxisLabel, DeviceDescription, DeviceRole, HierarchyInfo, ScrollAxis, X11Pointers,
    XiAction, XiEvent, XiMaster, XiSlave, XiTime, button, role, valuators,
};
use crate::input::assembly::{NativeCancel, NativeClock, NativeSurface};

const MASTER: u16 = 2;
const XTEST: u16 = 4;
const TOUCHPAD: u16 = 9;
const SCREEN: u16 = 10;
const STYLUS: u16 = 11;
const SURFACE: NativeSurface = NativeSurface(1);

fn device(id: u16, name: &str) -> DeviceDescription {
    DeviceDescription {
        id,
        master: false,
        pointer: true,
        name: name.to_owned(),
        direct_touch: false,
        axes: Vec::new(),
        scrolls: Vec::new(),
    }
}

fn master() -> DeviceDescription {
    DeviceDescription {
        master: true,
        pointer: false,
        ..device(MASTER, "Virtual core pointer")
    }
}

/// A touchpad whose valuators 2 and 3 scroll, 15 to a detent, as
/// xf86-input-libinput reports one.
fn touchpad() -> DeviceDescription {
    DeviceDescription {
        scrolls: vec![
            ScrollAxis {
                number: 2,
                horizontal: true,
                increment: 15.0,
            },
            ScrollAxis {
                number: 3,
                horizontal: false,
                increment: 15.0,
            },
        ],
        ..device(TOUCHPAD, "SynPS/2 Synaptics TouchPad")
    }
}

fn screen() -> DeviceDescription {
    DeviceDescription {
        direct_touch: true,
        ..device(SCREEN, "ELAN Touchscreen")
    }
}

/// A Wacom stylus: pressure 0..65535 and tilt in degrees.
fn stylus() -> DeviceDescription {
    let axis = |number, label, min, max| Axis {
        number,
        label,
        min,
        max,
    };
    DeviceDescription {
        axes: vec![
            axis(0, AxisLabel::Other, 0.0, 30_000.0),
            axis(1, AxisLabel::Other, 0.0, 20_000.0),
            axis(2, AxisLabel::Pressure, 0.0, 65_535.0),
            axis(3, AxisLabel::TiltX, -64.0, 63.0),
            axis(4, AxisLabel::TiltY, -64.0, 63.0),
        ],
        ..device(STYLUS, "Wacom Intuos S Pen stylus")
    }
}

/// The use the server sends for a slave pointer (`XISlavePointer`).
const SLAVE_POINTER: u16 = 3;
/// The use the server sends for a detached slave (`XIFloatingSlave`).
const FLOATING_SLAVE: u16 = 5;
/// The use the server sends for a device a change removed: none.
const NO_USE: u16 = 0;
/// `XISlaveDetached`.
const SLAVE_DETACHED: u32 = 1 << 5;

/// One device of a hierarchy change as the server sends it.
const fn info(id: u16, device_use: u16, flags: u32) -> HierarchyInfo {
    HierarchyInfo {
        id,
        device_use,
        flags,
    }
}

fn pointers() -> X11Pointers {
    let mut pointers = X11Pointers::new(NativeClock::epoch_only());
    let _ = pointers.devices(
        &[
            master(),
            device(XTEST, "Virtual core XTEST pointer"),
            touchpad(),
            screen(),
            stylus(),
        ],
        EventTime::from_nanos(1),
    );
    pointers
}

/// An event's time: the server's `ms` read as it arrives at the same
/// millisecond of the monotonic clock.
fn at_ms(ms: u32) -> XiTime {
    XiTime {
        server_ms: ms,
        observed_ms: u64::from(ms),
        arrival: EventTime::from_nanos(u64::from(ms) * 1_000_000),
    }
}

fn event(action: XiAction, source: u16, at: (f64, f64)) -> XiEvent {
    XiEvent {
        action,
        master: XiMaster(MASTER),
        source: XiSlave(source),
        detail: 0,
        position: at,
        emulated: false,
        modifiers: 0,
        valuators: Vec::new(),
        time: at_ms(1),
    }
}

fn pointer_events(inputs: Vec<(Option<NativeSurface>, PlatformInput)>) -> Vec<PointerEvent> {
    inputs
        .into_iter()
        .map(|(_, input)| match input {
            PlatformInput::Pointer(event) => event,
            other => panic!("not a pointer event: {other:?}"),
        })
        .collect()
}

fn feed(pointers: &mut X11Pointers, events: &[XiEvent]) -> Vec<PointerEvent> {
    pointer_events(
        events
            .iter()
            .flat_map(|event| pointers.event(SURFACE, DevicePixelRatio::ONE, event).inputs)
            .collect(),
    )
}

/// The detents and precision of each scroll in `events`.
fn scrolls(events: &[PointerEvent]) -> Vec<(f64, f64, ScrollPrecision)> {
    events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Scroll(scroll) => {
                assert_eq!(scroll.delta.unit(), ScrollUnit::Detents);
                assert_eq!(scroll.phase, None, "X11 scrolling has no phases");
                Some((scroll.delta.x(), scroll.delta.y(), scroll.precision))
            }
            _ => None,
        })
        .collect()
}

/// A scroll valuator's change is that many detents of its increment,
/// fractional and precise for a touchpad; the first value after the pointer
/// enters only sets where it starts. A legacy wheel button of a device with
/// no scroll valuator is a whole detent, and one the server emulated from a
/// valuator is not read twice.
#[test]
fn a_wheel_is_detents_and_a_touchpad_scrolls_precisely() {
    let mut pointers = pointers();
    let at = (10.0, 10.0);
    let scrolled = |vertical: f64, horizontal: f64| XiEvent {
        valuators: vec![(2, horizontal), (3, vertical)],
        ..event(XiAction::Motion, TOUCHPAD, at)
    };
    let wheel = |button: u32, emulated: bool| XiEvent {
        detail: button,
        emulated,
        ..event(XiAction::ButtonPress, XTEST, at)
    };
    let events = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, TOUCHPAD, at),
            scrolled(1000.0, 500.0),
            scrolled(1015.0, 500.0),
            scrolled(1022.5, 470.0),
            wheel(5, false),
            wheel(4, true),
            wheel(6, false),
        ],
    );
    assert_eq!(
        scrolls(&events),
        [
            (0.0, 1.0, ScrollPrecision::Notched),
            (-2.0, 0.5, ScrollPrecision::Precise),
            (0.0, 1.0, ScrollPrecision::Notched),
            (-1.0, 0.0, ScrollPrecision::Notched),
        ]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PointerEvent::Move(_))),
        "a scroll that leaves the cursor where it was moves nothing: {events:?}"
    );
}

/// A pen moves the master's cursor, but is a contact of its own: the cursor
/// leaves as the pen takes over, and the pen as the mouse takes it back. The
/// pen's pressure and tilt come from its valuators.
#[test]
fn a_pen_takes_the_cursor_over_and_gives_it_back() {
    let mut pointers = pointers();
    let pen = |action, at| XiEvent {
        valuators: vec![(2, 32_767.5), (3, 30.0), (4, -64.0)],
        ..event(action, STYLUS, at)
    };
    let events = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, XTEST, (5.0, 5.0)),
            event(XiAction::Motion, XTEST, (6.0, 5.0)),
            pen(XiAction::Motion, (40.0, 40.0)),
            XiEvent {
                detail: 1,
                ..pen(XiAction::ButtonPress, (40.0, 40.0))
            },
            XiEvent {
                detail: 1,
                ..pen(XiAction::ButtonRelease, (41.0, 40.0))
            },
            event(XiAction::Motion, XTEST, (7.0, 5.0)),
        ],
    );
    let kinds: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Enter(signal) => Some(("enter", signal.pointer.kind)),
            PointerEvent::Leave(signal) => Some(("leave", signal.pointer.kind)),
            PointerEvent::Down(press) => Some(("down", press.pointer.kind)),
            PointerEvent::Up(release) => Some(("up", release.pointer.kind)),
            PointerEvent::Move(movement) => Some(("move", movement.pointer.kind)),
            _ => None,
        })
        .collect();
    let tip = PointerKind::Pen { tool: PenTool::Tip };
    assert_eq!(
        kinds,
        [
            ("enter", PointerKind::Mouse),
            ("move", PointerKind::Mouse),
            ("leave", PointerKind::Mouse),
            ("enter", tip),
            ("move", tip),
            ("down", tip),
            ("up", tip),
            ("leave", tip),
            ("enter", PointerKind::Mouse),
            ("move", PointerKind::Mouse),
        ],
        "{events:?}"
    );
    let down = events
        .iter()
        .find_map(|event| match event {
            PointerEvent::Down(press) => Some(press),
            _ => None,
        })
        .expect("the pen's press");
    let pressure = down.sample.pressure.expect("pressure").get();
    assert!((pressure - 0.5).abs() < 1e-9, "{pressure}");
    assert!(down.sample.orientation.is_some(), "the tilt is read");
}

/// A touch screen's touches are contacts of their own, by touch id; the
/// pointer events the server emulates from the first one are not read.
#[test]
fn a_touch_is_its_own_contact() {
    let mut pointers = pointers();
    let touch = |action, id, x| XiEvent {
        detail: id,
        ..event(action, SCREEN, (x, 30.0))
    };
    let events = feed(
        &mut pointers,
        &[
            touch(XiAction::TouchBegin, 7, 10.0),
            XiEvent {
                emulated: true,
                detail: 1,
                ..event(XiAction::ButtonPress, SCREEN, (10.0, 30.0))
            },
            touch(XiAction::TouchBegin, 8, 50.0),
            touch(XiAction::TouchUpdate, 7, 12.0),
            touch(XiAction::TouchEnd, 7, 12.0),
            touch(XiAction::TouchEnd, 8, 50.0),
        ],
    );
    let downs: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Down(press) => Some(press.pointer),
            _ => None,
        })
        .collect();
    assert_eq!(downs.len(), 2, "{events:?}");
    assert!(
        downs
            .iter()
            .all(|pointer| pointer.kind == PointerKind::Touch)
    );
    assert_ne!(downs[0].id, downs[1].id, "two touches, two pointers");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, PointerEvent::Up(_)))
            .count(),
        2
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PointerEvent::Down(press) if press.pointer.kind == PointerKind::Mouse)),
        "an emulated press is not read: {events:?}"
    );
}

/// A grab that takes the pointer mid-press ends the press as the platform's;
/// a leave after the release only leaves.
#[test]
fn a_grab_that_takes_a_pressed_pointer_cancels_it() {
    let mut pointers = pointers();
    let at = (20.0, 20.0);
    let pressed = |action| XiEvent {
        detail: 1,
        ..event(action, XTEST, at)
    };
    let grabbed = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, XTEST, at),
            pressed(XiAction::ButtonPress),
            event(XiAction::Leave { grabbed: true }, XTEST, at),
        ],
    );
    assert!(
        matches!(
            grabbed.as_slice(),
            [
                PointerEvent::Enter(_),
                PointerEvent::Down(_),
                PointerEvent::Cancel(cancel),
                PointerEvent::Leave(_),
            ] if cancel.reason == CancelReason::Platform
        ),
        "{grabbed:?}"
    );
    let released = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, XTEST, at),
            pressed(XiAction::ButtonPress),
            pressed(XiAction::ButtonRelease),
            event(XiAction::Leave { grabbed: false }, XTEST, at),
        ],
    );
    assert!(
        !released
            .iter()
            .any(|event| matches!(event, PointerEvent::Cancel(_))),
        "{released:?}"
    );
}

/// The server's device list is what is present: a pen plugged in is
/// announced, one unplugged mid-stroke ends its stroke and is removed, and
/// an id the server gives a different device is a new device.
#[test]
fn devices_come_and_go_with_the_hierarchy() {
    let time = EventTime::from_nanos(5);
    let mut pointers = X11Pointers::new(NativeClock::epoch_only());
    let added = pointers.devices(
        &[master(), device(XTEST, "Virtual core XTEST pointer")],
        time,
    );
    assert_eq!(added.len(), 1, "the master's cursor: {added:?}");
    assert_eq!(pointers.present(), PointerKindSet::MOUSE);
    let plugged = pointers.devices(
        &[
            master(),
            device(XTEST, "Virtual core XTEST pointer"),
            stylus(),
        ],
        time,
    );
    assert!(matches!(
        plugged.as_slice(),
        [(None, PlatformInput::Pointer(PointerEvent::DeviceAdded(change)))]
            if matches!(change.kind, PointerKind::Pen { .. })
    ));
    let down = XiEvent {
        detail: 1,
        ..event(XiAction::ButtonPress, STYLUS, (3.0, 3.0))
    };
    let _ = pointers.event(SURFACE, DevicePixelRatio::ONE, &down);
    let unplugged = pointers.devices(
        &[master(), device(XTEST, "Virtual core XTEST pointer")],
        time,
    );
    assert!(
        matches!(
            unplugged.as_slice(),
            [
                (Some(SURFACE), PlatformInput::Pointer(PointerEvent::Cancel(cancel))),
                (Some(SURFACE), PlatformInput::Pointer(PointerEvent::Leave(_))),
                (None, PlatformInput::Pointer(PointerEvent::DeviceRemoved(_))),
            ] if cancel.reason == CancelReason::DeviceRemoved
        ),
        "the stroke ends, the pen leaves the window it entered: {unplugged:?}"
    );
    assert_eq!(pointers.present(), PointerKindSet::MOUSE);
    // The stylus's id, now an eraser's.
    let eraser = DeviceDescription {
        name: "Wacom Intuos S Pen eraser".to_owned(),
        ..stylus()
    };
    let _ = pointers.devices(&[master(), stylus()], time);
    let swapped = pointers.devices(&[master(), eraser], time);
    assert!(
        matches!(
            swapped.as_slice(),
            [
                (None, PlatformInput::Pointer(PointerEvent::DeviceRemoved(_))),
                (None, PlatformInput::Pointer(PointerEvent::DeviceAdded(change))),
            ] if change.kind == PointerKind::Pen { tool: PenTool::Eraser }
        ),
        "{swapped:?}"
    );
}

#[test]
fn a_device_s_role_is_read_from_its_classes_and_name() {
    // (case, device, role)
    let table = [
        ("a touch screen", screen(), DeviceRole::Touchscreen),
        ("a stylus", stylus(), DeviceRole::Pen(PenTool::Tip)),
        (
            "an eraser",
            device(12, "Wacom Intuos S Pen eraser"),
            DeviceRole::Pen(PenTool::Eraser),
        ),
        (
            "a pen by its valuators alone",
            DeviceDescription {
                name: "tablet".to_owned(),
                ..stylus()
            },
            DeviceRole::Pen(PenTool::Tip),
        ),
        ("a touchpad", touchpad(), DeviceRole::Cursor),
        (
            "XTest",
            device(XTEST, "Virtual core XTEST pointer"),
            DeviceRole::Cursor,
        ),
    ];
    for (case, device, expected) in table {
        assert_eq!(role(&device), expected, "{case}");
    }
}

#[test]
fn x_buttons_are_flui_buttons() {
    // (X button, FLUI button)
    let table = [
        (1, PointerButton::PRIMARY),
        (2, PointerButton::AUXILIARY),
        (3, PointerButton::SECONDARY),
        (8, PointerButton::BACK),
        (9, PointerButton::FORWARD),
    ];
    for (x, expected) in table {
        assert_eq!(button(x), expected, "button {x}");
    }
    // Vendor buttons past 9 share the non-actuating band, and wrap in it.
    assert_eq!(button(10), button(36));
    assert_ne!(button(10), button(11));
}

/// What a hierarchy change takes away and what it asks the server about are
/// read from each device's flags as the server sends them. A removed device
/// arrives with no use (the server has none for it any more), so its flag
/// alone says it went; only a disabled one, which the server still lists, is
/// told apart by its use.
#[test]
fn a_hierarchy_change_is_read_from_its_flags() {
    use HierarchyInfo as Info;

    /// A second master pointer, as `xinput create-master` makes one.
    const SECOND_MASTER: u16 = 14;
    /// A device the decoder has not met.
    const NEW: u16 = 30;

    let mouse = PointerKind::Mouse;
    let pen = PointerKind::Pen { tool: PenTool::Tip };
    let touch = PointerKind::Touch;
    // (case, the device as the change reports it, the kinds removed, the ids
    //  asked of the server)
    let table: &[(&str, HierarchyInfo, &[PointerKind], &[u16])] = &[
        (
            "a master pointer removed",
            info(SECOND_MASTER, NO_USE, Info::MASTER_REMOVED),
            &[mouse],
            &[],
        ),
        (
            "a pen unplugged",
            info(STYLUS, NO_USE, Info::SLAVE_REMOVED),
            &[pen],
            &[],
        ),
        (
            "a touch screen disabled",
            info(SCREEN, SLAVE_POINTER, Info::DEVICE_DISABLED),
            &[touch],
            &[],
        ),
        (
            "a detached pen disabled",
            info(STYLUS, FLOATING_SLAVE, Info::DEVICE_DISABLED),
            &[pen],
            &[],
        ),
        (
            "a master pointer disabled",
            info(SECOND_MASTER, Info::MASTER_POINTER, Info::DEVICE_DISABLED),
            &[mouse],
            &[],
        ),
        (
            "a device the decoder never knew removed (a keyboard)",
            info(20, NO_USE, Info::SLAVE_REMOVED),
            &[],
            &[],
        ),
        (
            "a master the decoder never knew removed (a master keyboard)",
            info(15, NO_USE, Info::MASTER_REMOVED),
            &[],
            &[],
        ),
        (
            "a pen detached, which is still plugged in",
            info(STYLUS, FLOATING_SLAVE, SLAVE_DETACHED),
            &[],
            &[],
        ),
        (
            "a pen attached again",
            info(STYLUS, SLAVE_POINTER, Info::SLAVE_ATTACHED),
            &[],
            &[STYLUS],
        ),
        (
            "a pointer plugged in",
            info(NEW, SLAVE_POINTER, Info::SLAVE_ADDED | Info::DEVICE_ENABLED),
            &[],
            &[NEW],
        ),
        (
            "a pointer plugged in and unplugged by one change",
            info(NEW, NO_USE, Info::SLAVE_ADDED | Info::SLAVE_REMOVED),
            &[],
            &[],
        ),
    ];
    let time = EventTime::from_nanos(9);
    for (case, change, removed, asked) in table {
        let mut pointers = pointers();
        let _ = pointers.described(
            &DeviceDescription {
                master: true,
                pointer: false,
                ..device(SECOND_MASTER, "second pointer")
            },
            time,
        );
        let known = pointers.devices.len() + pointers.masters.len();
        let mut queried = Vec::new();
        let changes = pointers.hierarchy(
            &[*change],
            |id| {
                queried.push(id);
                None
            },
            time,
        );
        let gone: Vec<PointerKind> = changes
            .into_iter()
            .filter_map(|(_, input)| match input {
                PlatformInput::Pointer(PointerEvent::DeviceRemoved(change)) => Some(change.kind),
                _ => None,
            })
            .collect();
        assert_eq!(gone, *removed, "{case}: removed");
        assert_eq!(queried, *asked, "{case}: asked of the server");
        assert_eq!(
            pointers.devices.len() + pointers.masters.len(),
            known - removed.len(),
            "{case}: a device that went no longer counts against the devices known"
        );
    }
}

/// A master pointer removed with a button held ends its press and leaves the
/// window: the server sends its removal with no use, and nothing else tells
/// the window the cursor is gone.
#[test]
fn a_removed_master_pointer_ends_its_press() {
    const SECOND_MASTER: u16 = 14;
    let time = EventTime::from_nanos(9);
    let mut pointers = pointers();
    let _ = pointers.described(
        &DeviceDescription {
            master: true,
            pointer: false,
            ..device(SECOND_MASTER, "second pointer")
        },
        time,
    );
    let on_second = |action| XiEvent {
        master: XiMaster(SECOND_MASTER),
        detail: 1,
        ..event(action, XTEST, (3.0, 3.0))
    };
    let _ = pointers.event(SURFACE, DevicePixelRatio::ONE, &on_second(XiAction::Enter));
    let _ = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &on_second(XiAction::ButtonPress),
    );
    let removed = pointers.hierarchy(
        &[info(SECOND_MASTER, NO_USE, HierarchyInfo::MASTER_REMOVED)],
        |_| None,
        time,
    );
    let events = pointer_events(removed);
    assert!(
        matches!(
            events.as_slice(),
            [
                PointerEvent::Cancel(cancel),
                PointerEvent::Leave(_),
                PointerEvent::DeviceRemoved(_),
            ] if cancel.reason == CancelReason::DeviceRemoved
        ),
        "{events:?}"
    );
}

/// A pen unplugged and plugged back in before the list is read again (the
/// hierarchy reports both, the server lists it under the same id) ends its
/// stroke and comes back as a new device: no press stays down.
#[test]
fn a_pen_plugged_back_in_under_its_id_is_a_new_pen() {
    let mut pointers = pointers();
    let pressed = XiEvent {
        detail: 1,
        ..event(XiAction::ButtonPress, STYLUS, (3.0, 3.0))
    };
    let down = |events: &[PointerEvent]| {
        events.iter().find_map(|event| match event {
            PointerEvent::Down(press) => Some(press.pointer),
            _ => None,
        })
    };
    let first = down(&pointer_events(
        pointers
            .event(SURFACE, DevicePixelRatio::ONE, &pressed)
            .inputs,
    ))
    .expect("the pen's press");
    let time = EventTime::from_nanos(9);
    let mut changes = pointers.hierarchy(
        &[info(STYLUS, NO_USE, HierarchyInfo::SLAVE_REMOVED)],
        |_| None,
        time,
    );
    changes.extend(pointers.hierarchy(
        &[info(
            STYLUS,
            SLAVE_POINTER,
            HierarchyInfo::SLAVE_ADDED | HierarchyInfo::DEVICE_ENABLED,
        )],
        |id| (id == STYLUS).then(stylus),
        time,
    ));
    let events = pointer_events(changes);
    assert!(
        matches!(
            events.as_slice(),
            [
                PointerEvent::Cancel(cancel),
                PointerEvent::Leave(_),
                PointerEvent::DeviceRemoved(_),
                PointerEvent::DeviceAdded(added),
            ] if cancel.reason == CancelReason::DeviceRemoved
                && cancel.pointer == first
                && Some(added.device) != first.device
        ),
        "{events:?}"
    );
    // The pen's next press is the new device's: a new pointer.
    let again = down(&pointer_events(
        pointers
            .event(SURFACE, DevicePixelRatio::ONE, &pressed)
            .inputs,
    ))
    .expect("the new pen's press");
    assert_ne!(again.id, first.id);
    assert_ne!(again.device, first.device);
}

/// A window losing the focus ends its own contacts only: the pen hovering
/// another window keeps its contact, and leaves that window when the mouse
/// takes the cursor back.
#[test]
fn a_window_losing_the_focus_leaves_another_windows_pen_alone() {
    let mut pointers = pointers();
    let window_a = NativeSurface(1);
    let window_b = NativeSurface(2);
    let pen = event(XiAction::Motion, STYLUS, (40.0, 40.0));
    let _ = pointers.event(window_b, DevicePixelRatio::ONE, &pen);
    let cancelled =
        pointers.cancel_surface(window_a, NativeCancel::FocusLost, EventTime::from_nanos(2));
    assert!(
        cancelled.is_empty(),
        "nothing moved on window A: {cancelled:?}"
    );
    let mouse = event(XiAction::Motion, XTEST, (5.0, 5.0));
    let events = pointer_events(
        pointers
            .event(window_b, DevicePixelRatio::ONE, &mouse)
            .inputs,
    );
    assert!(
        matches!(
            events.first(),
            Some(PointerEvent::Leave(signal)) if matches!(signal.pointer.kind, PointerKind::Pen { .. })
        ),
        "the pen leaves as the mouse takes the cursor back: {events:?}"
    );
}

/// A touch screen's crossing is no contact: it makes no hover pointer.
#[test]
fn a_touch_screens_crossing_is_no_contact() {
    let mut pointers = pointers();
    let decoded = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &event(XiAction::Enter, SCREEN, (1.0, 1.0)),
    );
    assert!(decoded.inputs.is_empty(), "{:?}", decoded.inputs);
    assert_eq!(decoded.hover, None);
}

/// Motions the loop reads in one turn keep the spacing of the server's
/// times; a server whose clock is not the monotonic one is read by arrival,
/// and the server's time is its own across the wrap.
#[test]
fn a_burst_keeps_the_spacing_of_the_servers_times() {
    use crate::input::assembly::{NativeTime, ReadingTime};
    let mut pointers = pointers();
    let arrived: u64 = 1_000;
    let burst: Vec<XiEvent> = (0..4_u32)
        .map(|step| XiEvent {
            time: XiTime {
                server_ms: 960 + step * 4,
                observed_ms: arrived,
                arrival: EventTime::from_nanos(arrived * 1_000_000),
            },
            ..event(XiAction::Motion, XTEST, (f64::from(step), 0.0))
        })
        .collect();
    let times: Vec<u64> = feed(&mut pointers, &burst)
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Move(movement) => Some(movement.current().time.as_nanos()),
            _ => None,
        })
        .collect();
    let gaps: Vec<u64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(gaps, [4_000_000; 3], "{times:?}");

    let remote = XiTime {
        server_ms: 5,
        observed_ms: 100_000,
        arrival: EventTime::from_nanos(77),
    };
    assert_eq!(
        remote.reading_time(),
        ReadingTime::epoch(EventTime::from_nanos(77))
    );
    let wrapped = XiTime {
        server_ms: 3,
        observed_ms: u64::from(u32::MAX) + 2,
        arrival: EventTime::from_nanos(1),
    };
    assert!(matches!(
        wrapped.reading_time().coarse,
        NativeTime::TickMillis { tick: 3, .. }
    ));
}

/// A touchpad pinch is one pan-zoom: each update's own factor, compounding
/// to the scale the server says, about the cursor; one update event reaches
/// the window as one update, its scale and rotation together.
#[test]
fn a_touchpad_pinch_is_one_pan_zoom() {
    use flui_platform::input::pointer::PanZoomPhase;
    let mut pointers = pointers();
    let at = (30.0, 30.0);
    let update = |scale, rotation| event(XiAction::PinchUpdate { scale, rotation }, TOUCHPAD, at);
    let events = feed(
        &mut pointers,
        &[
            event(XiAction::PinchBegin, TOUCHPAD, at),
            update(1.5, 0.0),
            update(3.0, 90.0),
            event(XiAction::PinchEnd { cancelled: false }, TOUCHPAD, at),
        ],
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            PointerEvent::DeviceAdded(change) if change.kind == PointerKind::Trackpad
        )),
        "the touchpad's gestures are a device: {events:?}"
    );
    let phases: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::PanZoom(gesture) => Some(match gesture.phase {
                PanZoomPhase::Start => "start".to_owned(),
                PanZoomPhase::Update(transform) => format!(
                    "update {:.3} {:.3}",
                    transform.scale(),
                    transform.rotation()
                ),
                PanZoomPhase::End => "end".to_owned(),
                other => format!("{other:?}"),
            }),
            _ => None,
        })
        .collect();
    assert_eq!(
        phases,
        ["start", "update 1.500 0.000", "update 3.000 1.571", "end"],
        "{events:?}"
    );
}

/// A touchpad swipe is one gesture of the finger count the server names:
/// its accelerated steps, in device pixels, sum into its travel in logical
/// pixels at the window's scale, where the cursor rests; an update or end
/// of no swipe delivers nothing.
#[test]
fn a_touchpad_swipe_is_one_gesture_of_its_fingers() {
    use flui_platform::input::pointer::TouchpadSwipePhase;
    const TWO: DevicePixelRatio = match DevicePixelRatio::try_new(2.0) {
        Some(ratio) => ratio,
        None => panic!("BUG: 2 is a ratio a screen can have"),
    };
    let mut pointers = pointers();
    let at = (60.0, 40.0);
    let swipe = |action| event(action, TOUCHPAD, at);
    let begin = XiEvent {
        detail: 3,
        ..swipe(XiAction::SwipeBegin)
    };
    let events: Vec<PointerEvent> = [
        swipe(XiAction::SwipeUpdate { dx: 4.0, dy: 0.0 }),
        begin,
        swipe(XiAction::SwipeUpdate { dx: -20.0, dy: 6.0 }),
        swipe(XiAction::SwipeUpdate { dx: -10.0, dy: 0.0 }),
        swipe(XiAction::SwipeEnd { cancelled: false }),
        swipe(XiAction::SwipeEnd { cancelled: false }),
    ]
    .iter()
    .flat_map(|event| pointer_events(pointers.event(SURFACE, TWO, event).inputs))
    .collect();
    let swiped: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::TouchpadSwipe(swipe) => {
                let at = swipe.position.get();
                Some(match swipe.phase {
                    TouchpadSwipePhase::Update(travel) => format!(
                        "{} travel ({}, {}) at {},{}",
                        swipe.fingers,
                        travel.get().dx,
                        travel.get().dy,
                        at.x,
                        at.y
                    ),
                    phase => format!("{} {phase:?} at {},{}", swipe.fingers, at.x, at.y),
                })
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        swiped,
        [
            "3 Start at 30,20",
            "3 travel (-10, 3) at 30,20",
            "3 travel (-15, 3) at 30,20",
            "3 End at 30,20",
        ],
        "{events:?}"
    );
}

/// A swipe that ends, or starts again, on another window than its own is
/// cancelled on its own window: it is never left open, and the next swipe
/// is a whole swipe of its own fingers.
#[test]
fn a_swipe_ended_on_another_window_is_cancelled_on_its_own() {
    use flui_platform::input::pointer::TouchpadSwipePhase;
    const OTHER: NativeSurface = NativeSurface(2);
    let mut pointers = pointers();
    let at = (10.0, 10.0);
    let begin = |fingers| XiEvent {
        detail: fingers,
        ..event(XiAction::SwipeBegin, TOUCHPAD, at)
    };
    let mut swiped = Vec::new();
    for (surface, event) in [
        (SURFACE, begin(3)),
        (
            OTHER,
            event(XiAction::SwipeEnd { cancelled: false }, TOUCHPAD, at),
        ),
        (SURFACE, begin(3)),
        (OTHER, begin(4)),
        (
            OTHER,
            event(XiAction::SwipeUpdate { dx: 2.0, dy: 0.0 }, TOUCHPAD, at),
        ),
    ] {
        for (routed_surface, input) in pointers
            .event(surface, DevicePixelRatio::ONE, &event)
            .inputs
        {
            if let PlatformInput::Pointer(PointerEvent::TouchpadSwipe(swipe)) = input {
                let phase = match swipe.phase {
                    TouchpadSwipePhase::Update(travel) => format!("travel {}", travel.get().dx),
                    phase => format!("{phase:?}"),
                };
                let on = routed_surface.expect("swipe targets a surface").0;
                swiped.push(format!("s{on} {} {phase}", swipe.fingers));
            }
        }
    }
    assert_eq!(
        swiped,
        [
            "s1 3 Start",
            "s1 3 Cancelled",
            "s1 3 Start",
            "s1 3 Cancelled",
            "s2 4 Start",
            "s2 4 travel 2",
        ]
    );
}

#[test]
fn cross_surface_contact_switch_routes_leave_to_prior_surface() {
    const OTHER: NativeSurface = NativeSurface(2);
    for use_motions in [false, true] {
        let mut pointers = pointers();
        let pen = event(XiAction::Motion, STYLUS, (40.0, 40.0));
        let _ = pointers.event(SURFACE, DevicePixelRatio::ONE, &pen);

        let mouse = event(XiAction::Motion, XTEST, (5.0, 5.0));
        let routed = if use_motions {
            pointers.motions(OTHER, DevicePixelRatio::ONE, &[mouse])
        } else {
            pointers.event(OTHER, DevicePixelRatio::ONE, &mouse).inputs
        };
        let leaves: Vec<_> = routed
            .iter()
            .filter_map(|(on, input)| match input {
                PlatformInput::Pointer(PointerEvent::Leave(signal))
                    if matches!(signal.pointer.kind, PointerKind::Pen { .. }) =>
                {
                    Some(*on)
                }
                _ => None,
            })
            .collect();
        let mouse_events: Vec<_> = routed
            .iter()
            .filter_map(|(on, input)| match input {
                PlatformInput::Pointer(PointerEvent::Enter(s))
                    if s.pointer.kind == PointerKind::Mouse =>
                {
                    Some(*on)
                }
                PlatformInput::Pointer(PointerEvent::Move(m))
                    if m.pointer.kind == PointerKind::Mouse =>
                {
                    Some(*on)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            leaves,
            vec![Some(SURFACE)],
            "use_motions={use_motions}: pen Leave must route to SURFACE, not OTHER: {routed:?}"
        );
        assert!(
            !mouse_events.is_empty() && mouse_events.iter().all(|on| *on == Some(OTHER)),
            "use_motions={use_motions}: mouse Enter/Move must route to OTHER: {routed:?}"
        );
    }
}

#[test]
fn pinch_cancels_prior_surface_on_cross_surface_end_and_overlapping_begin() {
    use flui_platform::input::pointer::PanZoomPhase;
    const OTHER: NativeSurface = NativeSurface(2);
    let mut pointers = pointers();
    let at = (10.0, 10.0);

    // 1. PinchBegin on SURFACE, then PinchEnd on OTHER must emit Cancelled routed to SURFACE.
    let _ = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &event(XiAction::PinchBegin, TOUCHPAD, at),
    );
    let end_other = pointers
        .event(
            OTHER,
            DevicePixelRatio::ONE,
            &event(XiAction::PinchEnd { cancelled: false }, TOUCHPAD, at),
        )
        .inputs;
    assert!(
        end_other.iter().any(|(on, event)| matches!(
            (on, event),
            (Some(s), PlatformInput::Pointer(PointerEvent::PanZoom(pz)))
                if *s == SURFACE && matches!(pz.phase, PanZoomPhase::Cancelled)
        )),
        "PinchEnd on another surface must cancel the open pinch on SURFACE: {end_other:?}"
    );

    // 1b. Cross-surface overlapping PinchBegin (SURFACE -> OTHER) must route Cancelled to SURFACE
    // and Start to OTHER.
    let _ = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &event(XiAction::PinchBegin, TOUCHPAD, at),
    );
    let cross_begin: Vec<_> = pointers
        .event(
            OTHER,
            DevicePixelRatio::ONE,
            &event(XiAction::PinchBegin, TOUCHPAD, at),
        )
        .inputs
        .into_iter()
        .filter_map(|(on, input)| match input {
            PlatformInput::Pointer(PointerEvent::PanZoom(pz)) => Some((on, pz.phase)),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            cross_begin.as_slice(),
            [
                (Some(s1), PanZoomPhase::Cancelled),
                (Some(s2), PanZoomPhase::Start),
            ] if *s1 == SURFACE && *s2 == OTHER
        ),
        "cross-surface overlapping PinchBegin must cancel SURFACE before starting on OTHER: {cross_begin:?}"
    );
    let _ = pointers.event(
        OTHER,
        DevicePixelRatio::ONE,
        &event(XiAction::PinchEnd { cancelled: false }, TOUCHPAD, at),
    );

    // 2. Overlapping PinchBegin on same surface must cancel prior pinch and reset scale/rotation.
    let mut phases = Vec::new();
    for ev in [
        event(XiAction::PinchBegin, TOUCHPAD, at),
        event(
            XiAction::PinchUpdate {
                scale: 2.0,
                rotation: 30.0,
            },
            TOUCHPAD,
            at,
        ),
        event(XiAction::PinchBegin, TOUCHPAD, at),
        event(
            XiAction::PinchUpdate {
                scale: 1.5,
                rotation: 0.0,
            },
            TOUCHPAD,
            at,
        ),
    ] {
        for input in pointer_events(pointers.event(SURFACE, DevicePixelRatio::ONE, &ev).inputs) {
            if let PointerEvent::PanZoom(pz) = input {
                phases.push(pz.phase);
            }
        }
    }
    assert!(
        matches!(
            phases.as_slice(),
            [
                PanZoomPhase::Start,
                PanZoomPhase::Update(_),
                PanZoomPhase::Cancelled,
                PanZoomPhase::Start,
                PanZoomPhase::Update(t),
            ] if (t.scale() - 1.5).abs() < 1e-6 && t.rotation().abs() < 1e-6
        ),
        "overlapping PinchBegin must cancel prior pinch and start fresh at scale 1.5, rot 0: {phases:?}"
    );
}

/// The valuators a mask names: a bit past the 16 bits of a valuator's
/// number skips its value without a panic, as does a value the event lacks.
#[test]
fn a_valuator_mask_past_its_numbers_is_skipped() {
    assert_eq!(valuators(&[0b101], &[1.0, 2.0]), [(0, 1.0), (2, 2.0)]);
    assert_eq!(valuators(&[0, 1], &[7.0]), [(32, 7.0)]);
    // Word 2048 starts at number 65 536, past a `u16`.
    let mut mask = vec![0_u32; 2049];
    mask[0] = 1;
    mask[2048] = 1;
    assert_eq!(valuators(&mask, &[1.0, 2.0]), [(0, 1.0)]);
    assert_eq!(valuators(&[0b11], &[1.0]), [(0, 1.0)]);
}

/// The kind and verb of each contact event in `events`.
fn verbs(events: &[PointerEvent]) -> Vec<(&'static str, PointerKind)> {
    events
        .iter()
        .filter_map(|event| match event {
            PointerEvent::Down(press) => Some(("down", press.pointer.kind)),
            PointerEvent::Up(release) => Some(("up", release.pointer.kind)),
            PointerEvent::Move(movement) => Some(("move", movement.pointer.kind)),
            _ => None,
        })
        .collect()
}

#[test]
/// A tablet plugged in within one batch of events, after the mouse moved,
/// draws as a pen with its pressure: the hierarchy change asks the server for
/// the device it adds at once, so the pen's events that follow find it, and
/// the mouse never holds a button.
fn a_pen_plugged_in_mid_batch_draws_as_a_pen() {
    let time = EventTime::from_nanos(5);
    let mut pointers = X11Pointers::new(NativeClock::epoch_only());
    let _ = pointers.devices(
        &[master(), device(XTEST, "Virtual core XTEST pointer")],
        time,
    );
    let mut events = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, XTEST, (5.0, 5.0)),
            event(XiAction::Motion, XTEST, (6.0, 5.0)),
        ],
    );
    let mut asked = Vec::new();
    let plugged = pointers.hierarchy(
        &[info(
            STYLUS,
            SLAVE_POINTER,
            HierarchyInfo::SLAVE_ADDED | HierarchyInfo::DEVICE_ENABLED,
        )],
        |id| {
            asked.push(id);
            (id == STYLUS).then(stylus)
        },
        time,
    );
    let pen = |action, at| XiEvent {
        detail: 1,
        valuators: vec![(2, 32_767.5), (3, 30.0), (4, -64.0)],
        ..event(action, STYLUS, at)
    };
    events.extend(feed(
        &mut pointers,
        &[
            pen(XiAction::ButtonPress, (40.0, 40.0)),
            pen(XiAction::Motion, (41.0, 40.0)),
            pen(XiAction::ButtonRelease, (42.0, 40.0)),
        ],
    ));
    let tip = PointerKind::Pen { tool: PenTool::Tip };
    assert_eq!(
        verbs(&events),
        [
            ("move", PointerKind::Mouse),
            ("down", tip),
            ("move", tip),
            ("up", tip),
        ],
        "{events:?}"
    );
    assert_eq!(asked, [STYLUS], "the added device is asked of the server");
    assert!(
        plugged.iter().any(|(_, input)| matches!(
            input,
            PlatformInput::Pointer(PointerEvent::DeviceAdded(change))
                if matches!(change.kind, PointerKind::Pen { .. })
        )),
        "{plugged:?}"
    );
    let down = events
        .iter()
        .find_map(|event| match event {
            PointerEvent::Down(press) => Some(press),
            _ => None,
        })
        .expect("the pen's press");
    assert!(down.sample.pressure.is_some(), "the pen's pressure is read");
}

#[test]
/// A hierarchy change costs one query per device it names, never the whole
/// list, and none for a device the decoder has no room to know: 10 000
/// changes each adding a device ask until `MAX_DEVICES` are known and no
/// more, as does one change that names 10 000 devices, and one that names
/// 10 000 devices the server then lists no pointer for asks `MAX_DEVICES`
/// times.
fn a_hierarchy_change_asks_only_for_what_it_names() {
    let time = EventTime::from_nanos(5);
    let added = |id| {
        info(
            id,
            SLAVE_POINTER,
            HierarchyInfo::SLAVE_ADDED | HierarchyInfo::DEVICE_ENABLED,
        )
    };
    let spurious = |id| Some(device(id, "Spurious pointer"));
    let many: Vec<HierarchyInfo> = (100..10_100).map(added).collect();
    // The master is known before the changes come.
    let room = super::MAX_DEVICES - 1;
    // (case, the changes, what the server answers, queries made)
    type Answer = fn(u16) -> Option<DeviceDescription>;
    let one_each: Vec<&[HierarchyInfo]> = many.chunks(1).collect();
    let table: [(&str, Vec<&[HierarchyInfo]>, Answer, usize); 3] = [
        ("a change per device", one_each, spurious, room),
        ("one change naming them all", vec![&many], spurious, room),
        (
            "one change naming devices the server lists no pointer for",
            vec![&many],
            |_| None,
            super::MAX_DEVICES,
        ),
    ];
    for (case, changes, answer, expected) in table {
        let mut pointers = X11Pointers::new(NativeClock::epoch_only());
        let _ = pointers.devices(&[master()], time);
        let mut asked = 0;
        for change in changes {
            let _ = pointers.hierarchy(
                change,
                |queried| {
                    asked += 1;
                    answer(queried)
                },
                time,
            );
        }
        assert_eq!(asked, expected, "{case}: queries made");
        let known = pointers.devices.len() + pointers.masters.len();
        assert!(known <= super::MAX_DEVICES, "{case}: {known} devices known");
    }
}

#[test]
/// A pointer's run of motions (one device, nothing between them) is one
/// move at the last position, which carries the earlier ones as the
/// positions it came through, in order, the latest
/// `PointerMove::COALESCED_HISTORY_LIMIT` of them: a burst costs its window
/// one move, however long it is. A motion of the run that scrolls is
/// delivered where it came, between the moves around it; a scroll that
/// leaves the cursor where it was moves nothing.
fn a_run_of_motions_is_one_move_through_them() {
    let at = |x: f64| event(XiAction::Motion, TOUCHPAD, (x, 5.0));
    let scrolled = |x: f64, value: f64| XiEvent {
        valuators: vec![(3, value)],
        ..event(XiAction::Motion, TOUCHPAD, (x, 5.0))
    };
    /// What a run delivers: each move's position and the positions it
    /// carries, and each scroll's detents.
    #[derive(Debug, PartialEq)]
    enum DecodedInput {
        Move(f64, Vec<f64>),
        Scroll(f64),
    }
    let moved = |x: f64, through: &[f64]| DecodedInput::Move(x, through.to_vec());
    // The positions a long burst's move keeps: the latest before its own.
    let kept = u32::try_from(flui_platform::input::pointer::PointerMove::COALESCED_HISTORY_LIMIT)
        .expect("the limit fits");
    // (case, the run, what the window hears)
    let table: [(&str, Vec<XiEvent>, Vec<DecodedInput>); 5] = [
        ("one motion", vec![at(1.0)], vec![moved(1.0, &[])]),
        (
            "a burst",
            vec![at(1.0), at(2.0), at(3.0), at(4.0)],
            vec![moved(4.0, &[1.0, 2.0, 3.0])],
        ),
        (
            "a scroll between two bursts",
            vec![
                at(1.0),
                at(2.0),
                scrolled(2.0, 100.0),
                scrolled(2.0, 115.0),
                at(3.0),
                at(4.0),
            ],
            vec![
                moved(2.0, &[1.0]),
                DecodedInput::Scroll(1.0),
                moved(4.0, &[3.0]),
            ],
        ),
        (
            "an emulated motion is no input",
            vec![
                at(1.0),
                XiEvent {
                    emulated: true,
                    ..at(9.0)
                },
                at(2.0),
            ],
            vec![moved(2.0, &[1.0])],
        ),
        (
            "ten thousand motions",
            (0..10_000).map(|x| at(f64::from(x))).collect(),
            vec![moved(
                9_999.0,
                &(9_999 - kept..9_999).map(f64::from).collect::<Vec<_>>(),
            )],
        ),
    ];
    for (case, run, expected) in table {
        let mut pointers = pointers();
        let _ = feed(
            &mut pointers,
            &[
                event(XiAction::Enter, XTEST, (0.0, 5.0)),
                // Where the touchpad's scrolling starts.
                scrolled(0.0, 100.0),
            ],
        );
        let decoded_inputs: Vec<DecodedInput> =
            pointer_events(pointers.motions(SURFACE, DevicePixelRatio::ONE, &run))
                .into_iter()
                .map(|event| match event {
                    PointerEvent::Move(movement) => DecodedInput::Move(
                        movement.current().position.get().x,
                        movement
                            .coalesced()
                            .iter()
                            .map(|sample| sample.position.get().x)
                            .collect(),
                    ),
                    PointerEvent::Scroll(scroll) => DecodedInput::Scroll(scroll.delta.y()),
                    other => panic!("{case}: neither a move nor a scroll: {other:?}"),
                })
                .collect();
        assert_eq!(decoded_inputs, expected, "{case}");
    }
}

#[test]
/// A device's classes changed: the scroll valuators the change carries are
/// read from its next event, with no query.
fn a_device_change_brings_its_own_classes() {
    let mut pointers = pointers();
    let at = (10.0, 10.0);
    pointers.classes_changed(
        XiSlave(TOUCHPAD),
        &[],
        &[ScrollAxis {
            number: 7,
            horizontal: false,
            increment: 10.0,
        }],
    );
    let scrolled = |value: f64| XiEvent {
        valuators: vec![(7, value)],
        ..event(XiAction::Motion, TOUCHPAD, at)
    };
    let events = feed(
        &mut pointers,
        &[
            event(XiAction::Enter, TOUCHPAD, at),
            scrolled(100.0),
            scrolled(125.0),
        ],
    );
    assert_eq!(
        scrolls(&events),
        [(0.0, 2.5, ScrollPrecision::Precise)],
        "{events:?}"
    );
}

#[test]
/// A server that lists devices and valuators without end has the decoder
/// know `MAX_DEVICES` devices and read `MAX_VALUATORS` valuators of each.
fn the_devices_and_valuators_known_are_bounded() {
    let time = EventTime::from_nanos(5);
    let mut pointers = X11Pointers::new(NativeClock::epoch_only());
    let scroll = |number| ScrollAxis {
        number,
        horizontal: false,
        increment: 15.0,
    };
    let wide = DeviceDescription {
        scrolls: (0..10_000).map(scroll).collect(),
        ..touchpad()
    };
    let listed: Vec<DeviceDescription> = std::iter::once(master())
        .chain(std::iter::once(wide))
        .chain((100..10_100).map(|id| device(id, "Spurious pointer")))
        .collect();
    let _ = pointers.devices(&listed, time);
    let known = pointers.devices.len() + pointers.masters.len();
    assert!(known <= super::MAX_DEVICES, "{known} devices known");
    let scrolls = pointers.devices[&XiSlave(TOUCHPAD)].scrolls.len();
    assert!(scrolls <= super::MAX_VALUATORS, "{scrolls} valuators read");
}

#[test]
fn x11_pen_extended_valuators_and_touchscreen_sensors_decode() {
    let time = EventTime::from_nanos(5);
    let mut pointers = X11Pointers::new(NativeClock::epoch_only());
    let axis = |number, label, min, max| Axis {
        number,
        label,
        min,
        max,
    };
    let pen = DeviceDescription {
        axes: vec![
            axis(2, AxisLabel::Pressure, 0.0, 1000.0),
            axis(3, AxisLabel::Distance, 0.0, 64.0),
            axis(4, AxisLabel::Wheel, 0.0, 100.0),
            axis(5, AxisLabel::Rotation, 0.0, 360.0),
        ],
        ..device(STYLUS, "Wacom Art Pen stylus")
    };
    let touch = DeviceDescription {
        axes: vec![
            axis(2, AxisLabel::Pressure, 0.0, 255.0),
            axis(3, AxisLabel::TouchMajor, 0.0, 100.0),
            axis(4, AxisLabel::TouchMinor, 0.0, 100.0),
        ],
        ..screen()
    };
    let _ = pointers.devices(&[master(), pen, touch], time);

    let pen_events = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &XiEvent {
            valuators: vec![(2, 500.0), (3, 32.0), (4, 75.0), (5, 90.0)],
            time: at_ms(10),
            ..event(XiAction::Motion, STYLUS, (15.0, 25.0))
        },
    );
    let pen_move = pen_events
        .inputs
        .iter()
        .find_map(|(_, input)| match input {
            PlatformInput::Pointer(PointerEvent::Move(m)) => Some(m),
            _ => None,
        })
        .expect("pen move");
    assert_eq!(
        pen_move
            .current()
            .pressure
            .map(flui_platform::input::pointer::Pressure::get),
        Some(0.5)
    );
    assert_eq!(
        pen_move
            .current()
            .hover_distance
            .map(flui_platform::input::pointer::HoverDistance::get),
        Some(0.5)
    );
    assert_eq!(
        pen_move
            .current()
            .tangential_pressure
            .map(flui_platform::input::pointer::TangentialPressure::get),
        Some(0.5)
    );
    assert!(
        (pen_move.current().twist.expect("twist").radians() - std::f64::consts::FRAC_PI_2).abs()
            < 1e-6
    );

    let touch_events = pointers.event(
        SURFACE,
        DevicePixelRatio::ONE,
        &XiEvent {
            detail: 1,
            valuators: vec![(2, 127.5), (3, 18.0), (4, 12.0)],
            time: at_ms(12),
            ..event(XiAction::TouchBegin, SCREEN, (30.0, 40.0))
        },
    );
    let touch_down = touch_events
        .inputs
        .iter()
        .find_map(|(_, input)| match input {
            PlatformInput::Pointer(PointerEvent::Down(d)) => Some(d),
            _ => None,
        })
        .expect("touch down");
    assert_eq!(
        touch_down
            .sample
            .pressure
            .map(flui_platform::input::pointer::Pressure::get),
        Some(0.5)
    );
    let size = touch_down.sample.contact_size.expect("contact size").get();
    assert_eq!((size.width, size.height), (18.0, 12.0));
}
