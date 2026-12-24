//! A sequence lowered into the host input a host with no agent delivers (ADR-0400 §2): each
//! planned input as a platform row at its instant, a frame row at the end of each tick, the
//! agent's pointers, and a refusal of what only a driver lease could let go of later.

use std::time::Duration;

use flui_platform::input::pointer::{
    DeviceId, PanZoomPhase, PointerEvent, PointerKind, ScrollPrecision as Precision,
};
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
            interval: None,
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
/// host with no agent has no driver lease to keep it for a later release. One that lets go of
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
            gestures: 0,
            keys: 1
        })
    );
    let pressed = mouse(vec![to(10.0, 10.0, 0), down()]);
    assert_eq!(
        host_input(&pressed, START).map(|rows| rows.len()),
        Err(LoweringError::LeftHeld {
            pointers: 1,
            gestures: 0,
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
    let window = WindowId::nth(1).expect("a window id");
    assert_eq!(
        refused.into_error(window).code,
        ErrorCode::InvalidArgument,
        "refused as input the window cannot play"
    );
}

/// One row as the table compares it: its offset in milliseconds and what it delivers, with the
/// pointer's kind and role on a press, the modifiers an event carries, a key's state, a phased
/// scroll's precision and phase, and a pan-zoom's phase with its cumulative scale and rotation.
fn row_line(row: &TimedHostInput) -> String {
    use flui_platform::input::keyboard::{Key, KeyPress, KeyState, Modifiers};
    use flui_platform::input::pointer::{PointerKind, PointerSource};

    let ms = row.at.as_millis();
    let kind = |pointer: &PointerSource| match pointer.kind {
        PointerKind::Mouse => "mouse",
        PointerKind::Touch => "touch",
        PointerKind::Pen { .. } => "pen",
        PointerKind::Trackpad => "trackpad",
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
                "{ms} scroll {} ({}, {}) by ({}, {}) {:?}{}{}{}",
                kind(&scroll.pointer),
                scroll.position.get().x,
                scroll.position.get().y,
                scroll.delta.x(),
                scroll.delta.y(),
                scroll.delta.unit(),
                match scroll.precision {
                    Precision::Unknown => String::new(),
                    known => format!(" {known:?}"),
                },
                scroll
                    .phase
                    .map_or_else(String::new, |phase| format!(" {phase:?}")),
                shift(scroll.modifiers),
            ),
            PointerEvent::PanZoom(gesture) => {
                let phase = match gesture.phase {
                    PanZoomPhase::Start => "start".to_owned(),
                    PanZoomPhase::Update(transform) => format!(
                        "update x{} {}deg",
                        transform.scale(),
                        transform.rotation().to_degrees().round()
                    ),
                    PanZoomPhase::End => "end".to_owned(),
                    other => format!("{other:?}"),
                };
                format!(
                    "{ms} pan_zoom ({}, {}) {phase}{}",
                    gesture.position.get().x,
                    gesture.position.get().y,
                    shift(gesture.modifiers)
                )
            }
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
    use flui_protocol::input::{ImeAction, ScrollPhase, ScrollPrecision, ScrollUnit, WheelAction};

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
                    precision: ScrollPrecision::Unknown,
                    phase: None,
                }],
            }],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 120) Pixels",
                "0 frame",
            ]),
        ),
        (
            "a wheel that names its precision, and a scroll gesture's phases",
            vec![InputSource::Wheel {
                id: "wheel".to_owned(),
                actions: vec![
                    WheelAction::Scroll {
                        at: LogicalPoint::new(30.0, 40.0),
                        delta_x: 0.0,
                        delta_y: 3.0,
                        unit: ScrollUnit::Line,
                        precision: ScrollPrecision::Notched,
                        phase: None,
                    },
                    WheelAction::Scroll {
                        at: LogicalPoint::new(30.0, 40.0),
                        delta_x: 0.0,
                        delta_y: 0.0,
                        unit: ScrollUnit::Pixel,
                        precision: ScrollPrecision::Precise,
                        phase: Some(ScrollPhase::Began),
                    },
                    WheelAction::Scroll {
                        at: LogicalPoint::new(30.0, 40.0),
                        delta_x: 0.0,
                        delta_y: 24.0,
                        unit: ScrollUnit::Pixel,
                        precision: ScrollPrecision::Precise,
                        phase: Some(ScrollPhase::Changed),
                    },
                    WheelAction::Scroll {
                        at: LogicalPoint::new(30.0, 40.0),
                        delta_x: 0.0,
                        delta_y: 8.0,
                        unit: ScrollUnit::Pixel,
                        precision: ScrollPrecision::Precise,
                        phase: Some(ScrollPhase::MomentumChanged),
                    },
                    WheelAction::Scroll {
                        at: LogicalPoint::new(30.0, 40.0),
                        delta_x: 0.0,
                        delta_y: 0.0,
                        unit: ScrollUnit::Pixel,
                        precision: ScrollPrecision::Precise,
                        phase: Some(ScrollPhase::MomentumEnded),
                    },
                ],
            }],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 3) Lines Notched",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 24) Pixels Precise Changed",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 8) Pixels Precise MomentumChanged",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise MomentumEnded",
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
        (
            "a stroke whose second step is past the end of the event timeline",
            vec![source(
                "mouse",
                PointerDevice::Mouse,
                vec![to(1.0, 1.0, 32)],
            )],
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

fn trackpad(actions: Vec<TrackpadAction>) -> InputSource {
    InputSource::Trackpad {
        id: "pad".to_owned(),
        actions,
    }
}

fn begin(x: f64, y: f64) -> TrackpadAction {
    TrackpadAction::Begin {
        at: LogicalPoint::new(x, y),
    }
}

/// A trackpad gesture lowers into the two streams a platform reports a trackpad's fingers as: a
/// pinch and a rotation are pan-zoom updates of the cumulative transform, between a start made
/// with the first of them and an end; a pan is a precise scroll in pixels at a phase, begun by an
/// event that scrolls nothing and ended by another. A gesture that only pans starts no pan-zoom,
/// one with nothing between its begin and its end makes no row, and a held modifier is on every
/// event. A step outside a gesture, a gesture begun inside another, a pinch that takes the
/// cumulative scale past the finite numbers and a gesture left begun are refused, with no row.
///
/// Fails if a pinch is reported as its own factor and not the product so far, if a rotation is
/// left in degrees, if a stream starts or ends that the gesture did not use, if the pan loses its
/// phase or its precision, or if a refused gesture plays the steps before the refusal.
#[test]
fn a_trackpad_gesture_lowers_into_a_pan_zoom_and_a_phased_scroll() {
    let cases: Vec<Case> = vec![
        (
            "a pinch, a turn, a pan and a second pinch",
            vec![trackpad(vec![
                begin(10.0, 20.0),
                TrackpadAction::Pinch { scale: 1.5 },
                TrackpadAction::Rotate { degrees: 90.0 },
                TrackpadAction::Pan { dx: 3.0, dy: 12.0 },
                TrackpadAction::Pinch { scale: 2.0 },
                TrackpadAction::End,
            ])],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 frame",
                "0 pan_zoom (10, 20) start",
                "0 pan_zoom (10, 20) update x1.5 0deg",
                "0 frame",
                "0 pan_zoom (10, 20) update x1.5 90deg",
                "0 frame",
                "0 scroll trackpad (10, 20) by (0, 0) Pixels Precise Began",
                "0 scroll trackpad (10, 20) by (3, 12) Pixels Precise Changed",
                "0 frame",
                "0 pan_zoom (10, 20) update x3 90deg",
                "0 frame",
                "0 pan_zoom (10, 20) end",
                "0 scroll trackpad (10, 20) by (0, 0) Pixels Precise Ended",
                "0 frame",
            ]),
        ),
        (
            "a pan alone, a frame between its two steps",
            vec![trackpad(vec![
                begin(5.0, 5.0),
                TrackpadAction::Pan { dx: 0.0, dy: 8.0 },
                TrackpadAction::Pause { duration_ms: 16 },
                TrackpadAction::Pan { dx: 0.0, dy: -2.0 },
                TrackpadAction::End,
            ])],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 frame",
                "0 scroll trackpad (5, 5) by (0, 0) Pixels Precise Began",
                "0 scroll trackpad (5, 5) by (0, 8) Pixels Precise Changed",
                "0 frame",
                "16 frame",
                "16 scroll trackpad (5, 5) by (0, -2) Pixels Precise Changed",
                "16 frame",
                "16 scroll trackpad (5, 5) by (0, 0) Pixels Precise Ended",
                "16 frame",
            ]),
        ),
        (
            "a gesture with nothing between its begin and its end",
            vec![trackpad(vec![begin(5.0, 5.0), TrackpadAction::End])],
            EventTime::from_nanos(0),
            Ok(vec!["0 frame", "0 frame"]),
        ),
        (
            "a pinch under a held modifier",
            vec![
                keys(vec![
                    key_down("Shift"),
                    key_pause(),
                    key_pause(),
                    key_up("Shift"),
                ]),
                trackpad(vec![
                    begin(1.0, 2.0),
                    TrackpadAction::Pinch { scale: 0.5 },
                    TrackpadAction::End,
                ]),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 key down Shift +shift",
                "0 frame",
                "0 pan_zoom (1, 2) start +shift",
                "0 pan_zoom (1, 2) update x0.5 0deg +shift",
                "0 frame",
                "0 pan_zoom (1, 2) end +shift",
                "0 frame",
                "0 key up Shift",
                "0 frame",
            ]),
        ),
        (
            "a pinch with no gesture begun",
            vec![trackpad(vec![TrackpadAction::Pinch { scale: 1.5 }])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a trackpad gesture begins before it pinches, rotates, pans or ends",
            }),
        ),
        (
            "a pan with no gesture begun",
            vec![trackpad(vec![TrackpadAction::Pan { dx: 0.0, dy: 8.0 }])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a trackpad gesture begins before it pinches, rotates, pans or ends",
            }),
        ),
        (
            "an end with no gesture begun, after one that ended",
            vec![trackpad(vec![
                begin(5.0, 5.0),
                TrackpadAction::Pan { dx: 0.0, dy: 8.0 },
                TrackpadAction::End,
                TrackpadAction::End,
            ])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a trackpad gesture begins before it pinches, rotates, pans or ends",
            }),
        ),
        (
            "a gesture begun inside another",
            vec![trackpad(vec![begin(5.0, 5.0), begin(6.0, 6.0)])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a trackpad gesture ends before the next begins",
            }),
        ),
        (
            "two pinches whose product is past the largest scale",
            vec![trackpad(vec![
                begin(5.0, 5.0),
                TrackpadAction::Pinch { scale: f64::MAX },
                TrackpadAction::Pinch { scale: 2.0 },
                TrackpadAction::End,
            ])],
            START,
            Err(LoweringError::InvalidArgument {
                reason: "a trackpad gesture's cumulative scale is positive and finite, and its rotation finite",
            }),
        ),
        (
            "a gesture left begun",
            vec![trackpad(vec![
                begin(5.0, 5.0),
                TrackpadAction::Pinch { scale: 1.5 },
            ])],
            START,
            Err(LoweringError::LeftHeld {
                pointers: 0,
                gestures: 1,
                keys: 0,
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

/// The agent's device carries one scroll or trackpad gesture at a time, and what a wheel's
/// phase opens is held as a trackpad gesture is: a sequence that leaves a scroll gesture open
/// is refused as one that leaves a contact down, a second source's scroll or gesture is refused
/// while the first's is under way, and a pointer's cancel takes the open gesture back ahead of
/// itself, as a window withdraws a device's scroll when one of its pointers is cancelled.
///
/// Fails if an open phase is nobody's when its sequence ends, if two sources' gestures play
/// into the one scroll a window keeps for the device, or if a cancel leaves a gesture held here
/// that the window has withdrawn.
#[test]
fn the_agents_device_carries_one_scroll_or_trackpad_gesture_at_a_time() {
    use flui_protocol::input::{ScrollPhase, ScrollPrecision, ScrollUnit, WheelAction};

    let wheel = |actions: Vec<WheelAction>| InputSource::Wheel {
        id: "wheel".to_owned(),
        actions,
    };
    let scroll = |delta_y: f64, phase: Option<ScrollPhase>| WheelAction::Scroll {
        at: LogicalPoint::new(30.0, 40.0),
        delta_x: 0.0,
        delta_y,
        unit: ScrollUnit::Pixel,
        precision: ScrollPrecision::Precise,
        phase,
    };
    let still = || WheelAction::Pause { duration_ms: 0 };
    let one_at_a_time = || {
        Err(LoweringError::InvalidArgument {
            reason: "the agent's device carries one scroll or trackpad gesture at a time",
        })
    };
    let cases: Vec<Case> = vec![
        (
            "a scroll gesture left open",
            vec![wheel(vec![
                scroll(0.0, Some(ScrollPhase::Began)),
                scroll(24.0, Some(ScrollPhase::Changed)),
            ])],
            START,
            Err(LoweringError::LeftHeld {
                pointers: 0,
                gestures: 1,
                keys: 0,
            }),
        ),
        (
            "momentum left open after its gesture ended",
            vec![wheel(vec![
                scroll(0.0, Some(ScrollPhase::Began)),
                scroll(0.0, Some(ScrollPhase::Ended)),
                scroll(8.0, Some(ScrollPhase::MomentumBegan)),
            ])],
            START,
            Err(LoweringError::LeftHeld {
                pointers: 0,
                gestures: 1,
                keys: 0,
            }),
        ),
        (
            "a trackpad gesture begun while a wheel's scroll gesture is open",
            // The wheel's next step comes after the trackpad's end, so only the trackpad's
            // begin is out of turn.
            vec![
                wheel(vec![
                    scroll(0.0, Some(ScrollPhase::Began)),
                    still(),
                    still(),
                    scroll(0.0, Some(ScrollPhase::Ended)),
                ]),
                trackpad(vec![
                    TrackpadAction::Pause { duration_ms: 0 },
                    begin(5.0, 5.0),
                    TrackpadAction::End,
                    TrackpadAction::Pause { duration_ms: 0 },
                ]),
            ],
            START,
            one_at_a_time(),
        ),
        (
            "a wheel's scroll while a trackpad gesture is under way",
            vec![
                trackpad(vec![
                    begin(5.0, 5.0),
                    TrackpadAction::Pinch { scale: 2.0 },
                    TrackpadAction::End,
                ]),
                wheel(vec![still(), scroll(24.0, None), still()]),
            ],
            START,
            one_at_a_time(),
        ),
        (
            "a trackpad gesture after a wheel's scroll gesture closed",
            vec![
                wheel(vec![
                    scroll(0.0, Some(ScrollPhase::Began)),
                    scroll(0.0, Some(ScrollPhase::Ended)),
                    still(),
                    still(),
                ]),
                trackpad(vec![
                    TrackpadAction::Pause { duration_ms: 0 },
                    TrackpadAction::Pause { duration_ms: 0 },
                    begin(5.0, 5.0),
                    TrackpadAction::End,
                ]),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Ended",
                "0 frame",
                "0 frame",
                "0 frame",
            ]),
        ),
        (
            "a trackpad gesture after a wheel's scroll gesture was cancelled",
            vec![
                wheel(vec![
                    scroll(0.0, Some(ScrollPhase::Began)),
                    scroll(0.0, Some(ScrollPhase::Cancelled)),
                    still(),
                    still(),
                ]),
                trackpad(vec![
                    TrackpadAction::Pause { duration_ms: 0 },
                    TrackpadAction::Pause { duration_ms: 0 },
                    begin(5.0, 5.0),
                    TrackpadAction::End,
                ]),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Cancelled",
                "0 frame",
                "0 frame",
                "0 frame",
            ]),
        ),
        (
            "another source's pinch, with no gesture of its own, while a wheel's is open",
            // The device's reason, not the step's: the gesture under way is another source's.
            vec![
                wheel(vec![
                    scroll(0.0, Some(ScrollPhase::Began)),
                    still(),
                    scroll(0.0, Some(ScrollPhase::Ended)),
                ]),
                trackpad(vec![
                    TrackpadAction::Pause { duration_ms: 0 },
                    TrackpadAction::Pinch { scale: 2.0 },
                    TrackpadAction::Pause { duration_ms: 0 },
                ]),
            ],
            START,
            one_at_a_time(),
        ),
        (
            "a wheel's began inside its own scroll gesture",
            // A wheel's phases are its device's report, passed on as written.
            vec![wheel(vec![
                scroll(0.0, Some(ScrollPhase::Began)),
                scroll(0.0, Some(ScrollPhase::Began)),
                scroll(0.0, Some(ScrollPhase::Ended)),
            ])],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "0 frame",
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Ended",
                "0 frame",
            ]),
        ),
        (
            "a contact's cancel while a wheel's scroll gesture is open",
            vec![
                source(
                    "finger",
                    PointerDevice::Touch,
                    vec![to(10.0, 10.0, 0), down(), PointerAction::Cancel],
                ),
                wheel(vec![
                    scroll(0.0, Some(ScrollPhase::Began)),
                    scroll(24.0, Some(ScrollPhase::Changed)),
                    still(),
                ]),
            ],
            EventTime::from_nanos(0),
            Ok(vec![
                "0 scroll mouse (30, 40) by (0, 0) Pixels Precise Began",
                "16 frame",
                "16 down touch Primary (10, 10)",
                "16 scroll mouse (30, 40) by (0, 24) Pixels Precise Changed",
                "16 frame",
                "16 scroll mouse (30, 40) by (0, 0) Pixels Precise Cancelled",
                "16 cancel touch",
                "16 frame",
            ]),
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

/// A trackpad source's events name one pointer of the trackpad kind on the agent's device, as
/// every lowered pointer is named.
///
/// Fails if a gesture's events are left on the kind of the source a wheel uses, or on no device.
#[test]
fn a_trackpad_gesture_is_one_trackpad_pointer_of_the_agents_device() {
    let rows = host_input(
        &ActionSequence::new(vec![trackpad(vec![
            begin(10.0, 20.0),
            TrackpadAction::Pinch { scale: 1.5 },
            TrackpadAction::Pan { dx: 0.0, dy: 4.0 },
            TrackpadAction::End,
        ])]),
        START,
    )
    .expect("a gesture that ends");
    let named = rows
        .iter()
        .filter_map(|row| match &row.input {
            HostInput::Platform(PlatformInput::Pointer(PointerEvent::PanZoom(event))) => {
                Some(*event.pointer())
            }
            HostInput::Platform(PlatformInput::Pointer(PointerEvent::Scroll(event))) => {
                Some(event.pointer)
            }
            _ => None,
        })
        .map(|source| (source.id.get().get(), source.kind, source.device))
        .collect::<Vec<(u64, PointerKind, Option<DeviceId>)>>();
    let first = (1_u64 << 62) + 1;
    assert_eq!(
        named,
        [(first, PointerKind::Trackpad, Some(DeviceId::AGENT)); 6],
        "a start, an update and an end, and a begin, a change and an end"
    );
}

/// A refusal of input a window does not take answers `not_supported` and names `input.inject`
/// as the capability that does not take it.
///
/// Fails if the refusal maps to another code or names no capability.
#[test]
fn input_a_window_does_not_take_is_refused_as_not_supported() {
    let refused = LoweringError::NotSupported {
        reason: "this app's windows do not know that kind of input",
    };
    let error = refused.into_error(WindowId::nth(1).expect("a window id"));
    assert_eq!(error.code, ErrorCode::NotSupported);
    assert_eq!(error.capability.as_deref(), Some("input.inject"));
}
