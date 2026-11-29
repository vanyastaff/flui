//! One composition, three paths (ADR-0400 §2, "Confirmation"): each gesture kind's action
//! sequence, planned once by `input::plan`, gives the same routed events through the app agent's
//! injection, read back from the window's input journal; through the driver's OS lowering
//! (`steps::os_events`), wherever both paths carry the event; and through the conformance rows
//! `flui_runtime::input_lowering::host_input` lowers it into, played on a headless host with no
//! agent as `Tester<Headless<Unobserved>>::perform` plays them and read back from the host's
//! input tap.
//!
//! What the paths cannot be compared on: the instants (the journal keeps the runtime's clock, the
//! lowering only the pauses between events), a key's name (the journal records its kind), and a
//! touch contact's moves while it is up, which a window never sees and an OS lane sends to place
//! the contact.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_driver::coordinates::WindowGeometry;
use flui_driver::protocol::geometry::{LogicalPoint, LogicalRect, LogicalSize};
use flui_driver::protocol::input::gestures::{self, Aim, Defaults};
use flui_driver::protocol::input::{
    ActionSequence, DeviceClass, Direction, InputKind, InputParams, PointerButton, PointerDevice,
};
use flui_driver::protocol::method;
use flui_driver::steps::{OsEvent, os_events};
use flui_driver::{Driver, Launch};
use flui_interaction::events::PointerEventExt;
use flui_platform::input::keyboard::KeyState;
use flui_platform::input::pointer::{ButtonChange, PointerEvent, PointerKind};
use flui_platform::{EventTime, ImeEvent, PlatformInput};
use flui_runtime::{HostInput, InputRecord};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::fixtures::{Counter, Probe};

/// One event as every path can say it: what it is, from what kind of device, and where for a
/// pointer, in the whole device pixels a window at scale 1 and origin 0 maps it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Routed {
    kind: InputKind,
    device: DeviceClass,
    at: Option<(i64, i64)>,
}

/// The device pixel `at` falls in at scale 1, as `coordinates::to_device` maps it: its floor.
fn device_pixel(at: LogicalPoint) -> (i64, i64) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a point inside an 800 × 600 window"
    )]
    let pixel = (at.x.floor() as i64, at.y.floor() as i64);
    pixel
}

fn class_of(device: PointerDevice) -> DeviceClass {
    match device {
        PointerDevice::Touch => DeviceClass::Touch,
        PointerDevice::Pen => DeviceClass::Pen,
        _ => DeviceClass::Mouse,
    }
}

/// The events the OS lowering sends for `sequence` at scale 1, as the window would see them: a
/// press and a release where its pointer is, a move of a mouse or of a contact that is down, a
/// key, committed text and a scroll.
fn through_the_lane(sequence: &ActionSequence) -> Vec<Routed> {
    let geometry = WindowGeometry::new(
        LogicalPoint::new(0.0, 0.0),
        LogicalSize::new(800.0, 600.0),
        1.0,
    );
    let events = os_events(sequence, &geometry).expect("the lane sends it");
    let mut at: Vec<(String, (i64, i64))> = Vec::new();
    let mut down: Vec<String> = Vec::new();
    let mut routed = Vec::new();
    let place = |at: &Vec<(String, (i64, i64))>, pointer: &str| {
        at.iter()
            .find(|(id, _)| id == pointer)
            .map(|(_, point)| *point)
    };
    for event in events {
        match event {
            OsEvent::PointerMove {
                pointer,
                device,
                to,
            } => {
                let point = (i64::from(to.x), i64::from(to.y));
                at.retain(|(id, _)| *id != pointer);
                at.push((pointer.clone(), point));
                if device != PointerDevice::Touch || down.contains(&pointer) {
                    routed.push(Routed {
                        kind: InputKind::PointerMove,
                        device: class_of(device),
                        at: Some(point),
                    });
                }
            }
            OsEvent::PointerDown {
                pointer, device, ..
            } => {
                routed.push(Routed {
                    kind: InputKind::PointerDown,
                    device: class_of(device),
                    at: place(&at, &pointer),
                });
                down.push(pointer);
            }
            OsEvent::PointerUp {
                pointer, device, ..
            } => {
                routed.push(Routed {
                    kind: InputKind::PointerUp,
                    device: class_of(device),
                    at: place(&at, &pointer),
                });
                down.retain(|id| *id != pointer);
            }
            OsEvent::KeyDown(_) => routed.push(Routed {
                kind: InputKind::KeyDown,
                device: DeviceClass::Keyboard,
                at: None,
            }),
            OsEvent::KeyUp(_) => routed.push(Routed {
                kind: InputKind::KeyUp,
                device: DeviceClass::Keyboard,
                at: None,
            }),
            OsEvent::Text(_) => routed.push(Routed {
                kind: InputKind::Text,
                device: DeviceClass::Ime,
                at: None,
            }),
            OsEvent::Scroll { at, .. } => routed.push(Routed {
                kind: InputKind::Scroll,
                device: DeviceClass::Mouse,
                at: Some((i64::from(at.x), i64::from(at.y))),
            }),
            _ => {}
        }
    }
    routed
}

/// The events the app's agent delivered for `sequence`, as its window's journal recorded them.
fn through_the_agent(driver: &mut Driver, sequence: ActionSequence) -> Vec<Routed> {
    let window = driver
        .windows()
        .expect("the app lists its windows")
        .into_iter()
        .next()
        .expect("one window");
    let before = driver
        .window(window)
        .journal()
        .expect("the journal reads")
        .span
        .map_or(0, |span| span.to);
    driver
        .call::<method::InputInject>(InputParams::new(window, sequence))
        .expect("the agent plays it");
    driver
        .window(window)
        .journal()
        .expect("the journal reads")
        .entries
        .into_iter()
        .filter(|entry| entry.seq > before)
        .map(|entry| Routed {
            kind: entry.kind,
            device: entry.device,
            at: entry.at.map(device_pixel),
        })
        .collect::<Vec<Routed>>()
}

/// What the window's journal makes of `input`: an entry for each press, release, move, cancel
/// and scroll of a pointer, each key and each composition or commit, from the device class of
/// its pointer's kind, at its position (`agent_journal::steps_of` in `flui-runtime`).
fn routed_of(input: &PlatformInput) -> Vec<Routed> {
    let pointer = |event: &PointerEvent| {
        let kind = match event {
            PointerEvent::Down(_) | PointerEvent::ButtonChange(ButtonChange::Pressed(_)) => {
                InputKind::PointerDown
            }
            PointerEvent::Up(_) | PointerEvent::ButtonChange(ButtonChange::Released(_)) => {
                InputKind::PointerUp
            }
            PointerEvent::Move(_) => InputKind::PointerMove,
            PointerEvent::Cancel(_) => InputKind::PointerCancel,
            PointerEvent::Scroll(_) => InputKind::Scroll,
            _ => return None,
        };
        let device = match event.pointer_kind() {
            Some(PointerKind::Mouse) => DeviceClass::Mouse,
            Some(PointerKind::Touch) => DeviceClass::Touch,
            Some(PointerKind::Pen { .. }) => DeviceClass::Pen,
            Some(PointerKind::Trackpad) => DeviceClass::Trackpad,
            Some(_) | None => DeviceClass::Other,
        };
        Some(Routed {
            kind,
            device,
            at: event
                .position()
                .map(|at| device_pixel(LogicalPoint::new(at.dx, at.dy))),
        })
    };
    let other = |kind: InputKind, device: DeviceClass| {
        vec![Routed {
            kind,
            device,
            at: None,
        }]
    };
    match input {
        PlatformInput::Pointer(event) => pointer(event).into_iter().collect(),
        PlatformInput::PointerFrame(frame) => frame.events().iter().filter_map(pointer).collect(),
        PlatformInput::Keyboard(key) => match key.state {
            KeyState::Down(_) => other(InputKind::KeyDown, DeviceClass::Keyboard),
            KeyState::Up => other(InputKind::KeyUp, DeviceClass::Keyboard),
        },
        PlatformInput::Ime(ImeEvent::Commit(_)) => other(InputKind::Text, DeviceClass::Ime),
        PlatformInput::Ime(ImeEvent::Preedit { .. }) => {
            other(InputKind::Composition, DeviceClass::Ime)
        }
        _ => Vec::new(),
    }
}

/// The events a headless host with no agent applied for the conformance rows `sequence` lowers
/// into (`input_lowering::host_input`), played by a loop of this file: the clock advanced to each
/// row's offset from now, a platform row dispatched to the window and a frame row pumped. The
/// host's own player, `HeadlessHost::play`, which `Tester<Headless<Unobserved>>::perform` runs,
/// is crate-private; `flui-testing`'s `a_gesture_taps_alike_with_and_without_an_agent` pins it
/// against the agent. The host's input tap records each input the runtime applied.
fn through_the_rows(sequence: &ActionSequence) -> Vec<Routed> {
    let probe = Probe::default();
    // The window the headless driver's app opens: 800 by 600, with text input.
    let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600).with_text_input());
    host.attach(&Counter { probe })
        .expect("the counter attaches");
    // The two frames the headless app runs before its first call.
    for _ in 0..2 {
        let _ = host.pump(Duration::from_millis(16));
    }
    let applied: Rc<RefCell<Vec<PlatformInput>>> = Rc::default();
    let tap = {
        let applied = Rc::clone(&applied);
        move |record: &InputRecord| {
            if let InputRecord::Input(row) = record
                && let HostInput::Platform(input) = &row.input
            {
                applied.borrow_mut().push(input.clone());
            }
        }
    };
    let _tap = host.input_taps().install(tap).expect("a tap installs");
    // The host's event timeline is its clock's reading since it started.
    let start = host.clock().elapsed();
    let base = EventTime::from_nanos(u64::try_from(start.as_nanos()).expect("a test's time fits"));
    let rows = flui_runtime::input_lowering::host_input(sequence, base)
        .expect("the sequence lowers into rows");
    let window = host.primary_window();
    for row in rows {
        let due = start.saturating_add(row.at);
        host.advance(due.saturating_sub(host.clock().elapsed()));
        match row.input {
            HostInput::Platform(input) => host.dispatch_to(window, input),
            HostInput::Frame { .. } => {
                let _ = host.pump(Duration::ZERO);
            }
            other => panic!("a lowered sequence holds platform input and frames: {other:?}"),
        }
    }
    let applied = applied.borrow();
    applied.iter().flat_map(routed_of).collect::<Vec<Routed>>()
}

/// Each gesture kind's sequence, as `gestures` composes it, routes the same events through the
/// agent's injection, the OS lowering and the conformance rows played on a host with no agent:
/// a table whose row fails when any path diverges from the agent's.
#[test]
fn each_gesture_kind_routes_the_same_events_through_the_agent_the_os_lowering_and_the_host_rows() {
    let point = LogicalPoint::new(200.0, 150.0);
    let aim = Aim::new(point, Some(LogicalRect::new(150.0, 100.0, 100.0, 100.0)));
    let cases: [(&str, ActionSequence); 9] = [
        (
            "tap",
            gestures::tap(point, PointerButton::Primary, &Defaults::WINDOWLESS),
        ),
        (
            "double tap",
            gestures::double_tap(point, PointerButton::Primary, &Defaults::WINDOWLESS),
        ),
        (
            "long press",
            gestures::long_press(point, Some(100), &Defaults::WINDOWLESS),
        ),
        (
            "drag",
            gestures::drag(
                point,
                LogicalPoint::new(300.0, 260.0),
                &Defaults::WINDOWLESS,
            )
            .expect("a drag"),
        ),
        (
            "swipe",
            gestures::swipe(aim, Direction::Up, None, None, false, &Defaults::WINDOWLESS)
                .expect("a swipe"),
        ),
        (
            "fling",
            gestures::swipe(
                aim,
                Direction::Left,
                Some(120.0),
                None,
                true,
                &Defaults::WINDOWLESS,
            )
            .expect("a fling"),
        ),
        ("pinch", gestures::pinch(aim, 0.5).expect("a pinch")),
        (
            "chords",
            gestures::chords(&["Shift+a".to_owned(), "Enter".to_owned()]).expect("chords"),
        ),
        ("text", gestures::text("hi")),
    ];
    for (case, sequence) in cases {
        let probe = Probe::default();
        let mut driver = Driver::launch(Launch::headless(move || Counter { probe }))
            .expect("the headless app starts");
        let lane = through_the_lane(&sequence);
        let rows = through_the_rows(&sequence);
        let agent = through_the_agent(&mut driver, sequence);
        assert!(!agent.is_empty(), "{case} routes something");
        assert_eq!(
            lane, agent,
            "{case}: the OS lowering against the agent's injection"
        );
        assert_eq!(
            rows, agent,
            "{case}: the host rows against the agent's injection"
        );
    }
}
