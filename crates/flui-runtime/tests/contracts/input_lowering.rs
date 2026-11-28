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
