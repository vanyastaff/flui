//! A sequence lowered into the host input a host with no agent delivers (ADR-0400 §2): each
//! planned input as a platform row at its instant, a frame row at the end of each tick, the
//! agent's pointers, and a refusal of what only an input lease could let go of later.

use std::time::Duration;

use flui_platform::input::pointer::{DeviceId, PointerEvent, PointerKind};
use flui_platform::{EventTime, PlatformInput};
use flui_protocol::error::ErrorCode;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, InputSource, KeyAction, PointerAction, PointerButton, PointerDevice,
    TrackpadAction,
};
use flui_protocol::tree::WindowId;
use flui_runtime::HostInput;
use flui_runtime::input_lowering::{LoweringError, TimedHostInput, host_input};

/// Where the rows of these tests start on the event timeline: past zero, so a time that drops
/// it shows.
const START: EventTime = EventTime::from_nanos(5_000_000_000);

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn mouse(actions: Vec<PointerAction>) -> ActionSequence {
    ActionSequence::new(vec![InputSource::Pointer {
        id: "mouse".to_owned(),
        device: PointerDevice::Mouse,
        actions,
    }])
}

fn to(x: f64, y: f64, duration_ms: u64) -> PointerAction {
    PointerAction::Move {
        to: LogicalPoint::new(x, y),
        duration_ms,
        pressure: None,
    }
}

fn down() -> PointerAction {
    PointerAction::Down {
        button: PointerButton::Primary,
        pressure: None,
    }
}

fn up() -> PointerAction {
    PointerAction::Up {
        button: PointerButton::Primary,
    }
}

/// One row as the test compares it: its offset, what it is, the instant its event or its vsync
/// carries, and the pointer's position for a pointer row.
fn shape(row: &TimedHostInput) -> (Duration, &'static str, EventTime, Option<(f64, f64)>) {
    let point = |sample: &flui_platform::input::pointer::PointerSample| {
        let at = sample.position.get();
        Some((at.x, at.y))
    };
    match &row.input {
        HostInput::Platform(PlatformInput::Pointer(event)) => match event {
            PointerEvent::Move(motion) => {
                let sample = motion.current();
                (row.at, "move", sample.time, point(sample))
            }
            PointerEvent::Down(press) => (row.at, "down", press.sample.time, point(&press.sample)),
            PointerEvent::Up(release) => {
                (row.at, "up", release.sample.time, point(&release.sample))
            }
            other => panic!("a pointer row this test does not expect: {other:?}"),
        },
        HostInput::Frame {
            vsync,
            target_present: None,
            presented: None,
        } => (row.at, "frame", *vsync, None),
        other => panic!("a row this test does not expect: {other:?}"),
    }
}

/// Every pointer row's pointer: its id, kind and device.
fn pointers(rows: &[TimedHostInput]) -> Vec<(u64, PointerKind, Option<DeviceId>)> {
    rows.iter()
        .filter_map(|row| match &row.input {
            HostInput::Platform(PlatformInput::Pointer(event)) => {
                let source = match event {
                    PointerEvent::Move(motion) => motion.pointer,
                    PointerEvent::Down(press) => press.pointer,
                    PointerEvent::Up(release) => release.pointer,
                    _ => return None,
                };
                Some((source.id.get().get(), source.kind, source.device))
            }
            _ => None,
        })
        .collect::<Vec<(u64, PointerKind, Option<DeviceId>)>>()
}

/// A mouse tap is a move, a press and a release, each tick ending in a frame at the tick's end:
/// the move's tick lasts a frame, and the press and the release are each a tick of their own
/// at that instant, in order. Every event is stamped the start plus its offset, and every row
/// names one injected mouse on the agent's device.
///
/// Fails if a tick's frame row is dropped or placed before its inputs, if a time is counted from
/// zero rather than the start, or if the pointer is numbered or named apart from the agent's.
#[test]
fn a_mouse_tap_lowers_into_its_inputs_with_a_frame_at_each_tick_end() {
    let rows = host_input(&mouse(vec![to(10.0, 20.0, 0), down(), up()]), START)
        .expect("a tap lets go of what it presses");
    let shown = rows.iter().map(shape).collect::<Vec<_>>();
    let at = Some((10.0, 20.0));
    assert_eq!(
        shown,
        [
            (ms(0), "move", START, at),
            (ms(16), "frame", START + ms(16), None),
            (ms(16), "down", START + ms(16), at),
            (ms(16), "frame", START + ms(16), None),
            (ms(16), "up", START + ms(16), at),
            (ms(16), "frame", START + ms(16), None),
        ]
    );
    let first = (1_u64 << 62) + 1;
    assert_eq!(
        pointers(&rows),
        [(first, PointerKind::Mouse, Some(DeviceId::AGENT)); 3],
        "one mouse, numbered and named as the agent's first injected pointer"
    );
}

/// A drag whose stroke lasts two frames moves in two steps a frame apart, from the start of the
/// stroke's tick, between the press and the release; the stroke's tick ends a frame after its
/// last step, in one frame row.
///
/// Fails if a stroke's steps are played at one instant, or its tick is closed by a frame per step.
#[test]
fn a_two_frame_drag_moves_a_step_a_frame_between_its_press_and_release() {
    let rows = host_input(
        &mouse(vec![to(10.0, 10.0, 0), down(), to(50.0, 10.0, 32), up()]),
        START,
    )
    .expect("a drag lets go of what it presses");
    let shown = rows.iter().map(shape).collect::<Vec<_>>();
    assert_eq!(
        shown,
        [
            (ms(0), "move", START, Some((10.0, 10.0))),
            (ms(16), "frame", START + ms(16), None),
            (ms(16), "down", START + ms(16), Some((10.0, 10.0))),
            (ms(16), "frame", START + ms(16), None),
            (ms(16), "move", START + ms(16), Some((30.0, 10.0))),
            (ms(32), "move", START + ms(32), Some((50.0, 10.0))),
            (ms(48), "frame", START + ms(48), None),
            (ms(48), "up", START + ms(48), Some((50.0, 10.0))),
            (ms(48), "frame", START + ms(48), None),
        ]
    );
}

/// A sequence that ends holding a key or a pointer's press is refused, naming what it holds: a
/// host with no agent has no input lease to keep it for a later release. One that lets go of
/// what it pressed lowers.
///
/// Fails if a lowering plays a held key or contact and leaves nothing to release it.
#[test]
fn a_sequence_that_ends_holding_input_is_refused() {
    let key_left_down = ActionSequence::new(vec![InputSource::Keys {
        id: "keys".to_owned(),
        actions: vec![KeyAction::Down {
            key: "a".to_owned(),
        }],
    }]);
    assert_eq!(
        host_input(&key_left_down, START).map(|rows| rows.len()),
        Err(LoweringError::LeftHeld {
            pointers: 0,
            keys: 1
        })
    );
    let pressed = mouse(vec![to(10.0, 10.0, 0), down()]);
    assert_eq!(
        host_input(&pressed, START).map(|rows| rows.len()),
        Err(LoweringError::LeftHeld {
            pointers: 1,
            keys: 0
        })
    );
    let typed = ActionSequence::new(vec![InputSource::Keys {
        id: "keys".to_owned(),
        actions: vec![
            KeyAction::Down {
                key: "a".to_owned(),
            },
            KeyAction::Up {
                key: "a".to_owned(),
            },
        ],
    }]);
    assert!(
        host_input(&typed, START).is_ok(),
        "a key pressed and let go"
    );
    let refused = host_input(&pressed, START).expect_err("a press left down");
    let window = WindowId::from_u64(1).expect("a window id");
    assert_eq!(
        refused.into_error(window).code,
        ErrorCode::InvalidArgument,
        "refused as input the window cannot play"
    );
}

/// A trackpad gesture is refused as not supported, as the agent refuses to inject one, and its
/// error object names `input.inject` as the capability that does not take it.
///
/// Fails if a trackpad source is dropped and the rest played, or refused as another kind.
#[test]
fn a_trackpad_source_is_refused_as_not_supported() {
    let pinch = ActionSequence::new(vec![InputSource::Trackpad {
        id: "pad".to_owned(),
        actions: vec![
            TrackpadAction::Begin {
                at: LogicalPoint::new(10.0, 10.0),
            },
            TrackpadAction::Pinch { scale: 1.5 },
            TrackpadAction::End,
        ],
    }]);
    let refused = host_input(&pinch, START).expect_err("a trackpad gesture");
    assert!(
        matches!(refused, LoweringError::NotSupported { .. }),
        "{refused:?}"
    );
    let error = refused.into_error(WindowId::from_u64(1).expect("a window id"));
    assert_eq!(error.code, ErrorCode::NotSupported);
    assert_eq!(error.capability.as_deref(), Some("input.inject"));
}

/// One row as the table compares it: its offset in milliseconds and what it delivers, with the
/// pointer's kind and role on a press, the modifiers an event carries, and a key's state.
fn row_line(row: &TimedHostInput) -> String {
    use flui_platform::input::keyboard::{Key, KeyPress, KeyState, Modifiers};
    use flui_platform::input::pointer::{PointerKind, PointerSource};

    let ms = row.at.as_millis();
    let kind = |pointer: &PointerSource| match pointer.kind {
        PointerKind::Mouse => "mouse",
        PointerKind::Touch => "touch",
        PointerKind::Pen { .. } => "pen",
        _ => "other",
    };
    let shift = |modifiers: Modifiers| {
        if modifiers.contains(Modifiers::SHIFT) {
            " +shift"
        } else {
            ""
        }
    };
    let at = |sample: &flui_platform::input::pointer::PointerSample| {
        let point = sample.position.get();
        format!("({}, {})", point.x, point.y)
    };
    match &row.input {
        HostInput::Frame { .. } => format!("{ms} frame"),
        HostInput::Platform(PlatformInput::Pointer(event)) => match event {
            PointerEvent::Down(press) => format!(
                "{ms} down {} {:?} {}{}{}",
                kind(&press.pointer),
                press.pointer.role,
                at(&press.sample),
                press
                    .sample
                    .pressure
                    .map_or_else(String::new, |pressure| format!(
                        " pressure {}",
                        pressure.get()
                    )),
                shift(press.modifiers),
            ),
            PointerEvent::Up(release) => format!(
                "{ms} up {} {}{}",
                kind(&release.pointer),
                at(&release.sample),
                shift(release.modifiers)
            ),
            PointerEvent::Move(motion) => format!(
                "{ms} move {} {}{}",
                kind(&motion.pointer),
                at(motion.current()),
                shift(motion.modifiers)
            ),
            PointerEvent::Cancel(cancel) => format!("{ms} cancel {}", kind(&cancel.pointer)),
            PointerEvent::Scroll(scroll) => format!(
                "{ms} scroll {} ({}, {}) by ({}, {}) {:?}",
                kind(&scroll.pointer),
                scroll.position.get().x,
                scroll.position.get().y,
                scroll.delta.x(),
                scroll.delta.y(),
                scroll.delta.unit(),
            ),
            other => format!("{ms} pointer {other:?}"),
        },
        HostInput::Platform(PlatformInput::Keyboard(key)) => {
            let state = match key.state {
                KeyState::Down(KeyPress::First) => "down",
                KeyState::Down(KeyPress::AutoRepeat) => "repeat",
                KeyState::Up => "up",
                KeyState::Down(KeyPress::Unpaired) => "unpaired",
            };
            let name = match &key.key {
                Key::Named(named) => named.as_str().to_owned(),
                Key::Character(text) => text.as_str().to_owned(),
                other => format!("{other:?}"),
            };
            format!("{ms} key {state} {name}{}", shift(key.modifiers))
        }
        HostInput::Platform(PlatformInput::Ime(event)) => format!("{ms} ime {event:?}"),
        other => format!("{ms} {other:?}"),
    }
}

fn source(id: &str, device: PointerDevice, actions: Vec<PointerAction>) -> InputSource {
    InputSource::Pointer {
        id: id.to_owned(),
        device,
        actions,
    }
}

fn keys(actions: Vec<KeyAction>) -> InputSource {
    InputSource::Keys {
        id: "keys".to_owned(),
        actions,
    }
}

fn key_down(key: &str) -> KeyAction {
    KeyAction::Down {
        key: key.to_owned(),
    }
}

fn key_up(key: &str) -> KeyAction {
    KeyAction::Up {
        key: key.to_owned(),
    }
}

/// One case of the table: its name, its sources, where it starts, and the rows it lowers into or
/// its refusal.
type Case = (
    &'static str,
    Vec<InputSource>,
    EventTime,
    Result<Vec<&'static str>, LoweringError>,
);

fn key_pause() -> KeyAction {
    KeyAction::Pause { duration_ms: 0 }
}

/// Each kind of input lowers into the rows a platform would deliver for it: a touch contact
/// that is up has no position the window sees, so its move makes no row; a pen press carries its
/// pressure; a wheel scrolls at its point; a key held carries its modifier onto a pointer's
/// events and its own release carries none; a key pressed again repeats; text and a composition
/// are input-method rows; a cancel ends a contact; a release of a button that is up makes no
/// row; a second pointer of a kind is its kind's additional one; and a sequence that would end
/// past the event timeline from its start is refused.
///
/// Fails if a row is made for input the window would not see, if the held state misses a
/// modifier, a repeat or a role, or if a time past the timeline wraps or saturates.
#[test]
fn each_kind_of_input_lowers_into_the_rows_a_platform_delivers() {
    use flui_protocol::input::{ImeAction, ScrollUnit, WheelAction};

    let cases: Vec<Case> = vec![
        (
            "a touch tap",
            vec![source(
                "finger",
                PointerDevice::Touch,
                vec![to(10.0, 20.0, 0), down(), up()],
            )],
            EventTime::from_nanos(0),
            Ok(vec![
                "16 frame",
                "16 down touch Primary (10, 20)",
                "16 frame",
                "16 up touch (10, 20)",
                "16 frame",
            ]),
        ),
        (
            "a pen press with its pressure",
            vec![source(
                "pen",
                PointerDevice::Pen,
                vec![
                    to(5.0, 5.0, 0),
                    PointerAction::Down {
                        button: PointerButton::Primary,
                        pressure: Some(0.5),
                    },
                    up(),
                ],
            )],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 move pen (5, 5)",
                "16 frame",
                "16 down pen Primary (5, 5) pressure 0.5",
                "16 frame",
                "16 up pen (5, 5)",
                "16 frame",
            ]),
        ),
        (
            "a wheel scroll",
            vec![InputSource::Wheel {
                id: "wheel".to_owned(),
                actions: vec![WheelAction::Scroll {
                    at: LogicalPoint::new(30.0, 40.0),
                    delta_x: 0.0,
                    delta_y: 120.0,
                    unit: ScrollUnit::Pixel,
                }],
            }],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 120) Pixels",
                "0 frame",
            ]),
        ),
        (
            "a held key's modifier on a click",
            vec![
                keys(vec![
                    key_down("Shift"),
                    key_pause(),
                    key_pause(),
                    key_up("Shift"),
                ]),
                source(
                    "mouse",
                    PointerDevice::Mouse,
                    vec![to(1.0, 2.0, 0), down(), up()],
                ),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 key down Shift +shift",
                "0 move mouse (1, 2) +shift",
                "16 frame",
                "16 down mouse Primary (1, 2) +shift",
                "16 frame",
                "16 up mouse (1, 2) +shift",
                "16 frame",
                "16 key up Shift",
                "16 frame",
            ]),
        ),
        (
            "a key pressed twice",
            vec![keys(vec![key_down("a"), key_down("a"), key_up("a")])],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 key down a",
                "0 frame",
                "0 key repeat a",
                "0 frame",
                "0 key up a",
                "0 frame",
            ]),
        ),
        (
            "text and a composition",
            vec![
                InputSource::Text {
                    text: "hé".to_owned(),
                },
                InputSource::Ime {
                    actions: vec![
                        ImeAction::SetComposition {
                            text: "ni".to_owned(),
                            cursor: None,
                            caret_hidden: false,
                        },
                        ImeAction::Commit {
                            text: "你".to_owned(),
                        },
                    ],
                },
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 ime Commit(\"hé\")",
                "0 ime Preedit { text: \"ni\", cursor: Some((2, 2)) }",
                "0 frame",
                "0 ime Commit(\"你\")",
                "0 frame",
            ]),
        ),
        (
            "a cancelled contact",
            vec![source(
                "finger",
                PointerDevice::Touch,
                vec![to(10.0, 10.0, 0), down(), PointerAction::Cancel],
            )],
            EventTime::from_nanos(0),
            Ok(vec![
                "16 frame",
                "16 down touch Primary (10, 10)",
                "16 frame",
                "16 cancel touch",
                "16 frame",
            ]),
        ),
        (
            "a release of a button that is up",
            vec![source(
                "mouse",
                PointerDevice::Mouse,
                vec![to(3.0, 4.0, 0), up()],
            )],
            EventTime::from_nanos(0),
            Ok(vec!["0 move mouse (3, 4)", "16 frame", "16 frame"]),
        ),
        (
            "two contacts at once",
            vec![
                source(
                    "left",
                    PointerDevice::Touch,
                    vec![to(10.0, 10.0, 0), down(), up()],
                ),
                source(
                    "right",
                    PointerDevice::Touch,
                    vec![to(90.0, 10.0, 0), down(), up()],
                ),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "16 frame",
                "16 down touch Primary (10, 10)",
                "16 down touch Additional (90, 10)",
                "16 frame",
                "16 up touch (10, 10)",
                "16 up touch (90, 10)",
                "16 frame",
            ]),
        ),
        (
            "a pointer that goes down before a move of its own",
            vec![source("mouse", PointerDevice::Mouse, vec![down(), up()])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a pointer goes down before it has moved",
            }),
        ),
        (
            "a sequence past the end of the event timeline",
            vec![source("mouse", PointerDevice::Mouse, vec![to(1.0, 1.0, 0)])],
            EventTime::from_nanos(u64::MAX - 1_000_000),
            Err(LoweringError::InvalidArgument {
                reason: "a sequence ends within the event timeline",
            }),
        ),
    ];
    for (case, sources, start, expected) in cases {
        let lowered = host_input(&ActionSequence::new(sources), start)
            .map(|rows| rows.iter().map(row_line).collect::<Vec<String>>());
        let expected = expected.map(|lines| {
            lines
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<String>>()
        });
        assert_eq!(lowered, expected, "{case}");
    }
}
