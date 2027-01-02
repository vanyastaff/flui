//! The input a runtime records for its taps: the verdict `handle_input_addressed` returns on the
//! recording path, a held press's row, an assistive cursor move's row, and a dispatch whose
//! handler panicked.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_interaction::events::{Code, PointerKind, make_down_event};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_widgets::{Focus, SizedBox};

use super::*;
use crate::owner::InputOutcome;
use crate::{HostInput, InputRecord};

/// What a tap saw of one input row.
#[derive(Debug, PartialEq, Eq)]
enum TapEvent {
    Key(Code, InputOutcome),
    Pointer(InputOutcome),
    AssistiveFocus(Option<u64>, InputOutcome),
}

type Rows = Rc<RefCell<Vec<TapEvent>>>;

/// Installs a tap that notes each input row, and returns its log with the registration.
fn tapped(ui_runtime: &UiRuntime) -> (Rows, crate::InputTapHandle) {
    let rows = Rows::default();
    let log = Rc::clone(&rows);
    let handle = ui_runtime
        .input_taps()
        .install(move |record: &InputRecord| {
            let InputRecord::Input(row) = record else {
                return;
            };
            let tap_event = match &row.input {
                HostInput::Platform(PlatformInput::Keyboard(key)) => {
                    TapEvent::Key(key.code, row.outcome)
                }
                HostInput::Platform(PlatformInput::Pointer(_)) => TapEvent::Pointer(row.outcome),
                HostInput::AssistiveFocus(node) => {
                    TapEvent::AssistiveFocus(node.map(|node| node.0), row.outcome)
                }
                _ => return,
            };
            log.borrow_mut().push(tap_event);
        })
        .expect("a fresh runtime has registrations to give");
    (rows, handle)
}

/// A focused node that handles `A`, ignores `B` and panics on `P`.
fn keyed_runtime() -> (UiRuntime, PresentationId) {
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let node = FocusNode::with_debug_label("input-recording");
    ui_runtime
        .attach_root_widget(
            &Focus::new(SizedBox::new(40.0, 40.0))
                .focus_node(Rc::clone(&node))
                .on_key_event(|_, event| match event.code {
                    Code::KeyB => KeyEventResult::Ignored,
                    Code::KeyP => panic!("key handler probe"),
                    _ => KeyEventResult::Handled,
                }),
        )
        .expect("root attaches");
    ui_runtime.synchronize_window_snapshot(
        id,
        flui_platform::WindowExecutionState::Running,
        true,
        true,
    );
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
    let _ = node.request_focus();
    (ui_runtime, id)
}

fn press_key(ui_runtime: &UiRuntime, id: PresentationId, code: Code) -> bool {
    ui_runtime.enter(|ui_runtime| {
        ui_runtime.handle_input_addressed(
            id,
            PlatformInput::Keyboard(KeyEventBuilder::new(code).build()),
        )
    })
}

/// The verdict is the handler's whether or not a tap records the input, and a recorded key
/// that no handler consumed is recorded as unhandled.
#[test]
fn a_key_returns_its_handled_verdict_and_records_it() {
    // (recorded, key, returned, recorded outcome)
    let cases = [
        (false, Code::KeyA, true, None),
        (false, Code::KeyB, false, None),
        (true, Code::KeyA, true, Some(InputOutcome::Handled)),
        (true, Code::KeyB, false, Some(InputOutcome::Unhandled)),
    ];
    for (recorded, code, returned, outcome) in cases {
        let (ui_runtime, id) = keyed_runtime();
        let tap = recorded.then(|| tapped(&ui_runtime));
        assert_eq!(
            press_key(&ui_runtime, id, code),
            returned,
            "returned for {code:?}, recorded: {recorded}"
        );
        let expected: Vec<TapEvent> = outcome
            .map(|outcome| TapEvent::Key(code, outcome))
            .into_iter()
            .collect();
        let rows = tap.as_ref().map_or_default(|(rows, _)| rows.take());
        assert_eq!(rows, expected, "rows for {code:?}, recorded: {recorded}");
    }
}

/// A dispatch whose handler panics is recorded as handled, with no sequence, and the panic
/// then reaches the caller.
#[test]
fn a_recorded_dispatch_that_panicked_is_recorded_then_raised() {
    let (ui_runtime, id) = keyed_runtime();
    let (rows, _tap) = tapped(&ui_runtime);

    let failure = flui_foundation::panic::catch(|| {
        press_key(&ui_runtime, id, Code::KeyP);
    })
    .expect_err("the handler's panic reaches the caller");

    assert_eq!(
        failure.payload().downcast_ref::<&str>(),
        Some(&"key handler probe")
    );
    assert_eq!(
        *rows.borrow(),
        [TapEvent::Key(Code::KeyP, InputOutcome::Handled)],
        "the failed dispatch is recorded once"
    );
    assert!(
        press_key(&ui_runtime, id, Code::KeyA),
        "the next input runs"
    );
}

/// Pointer input the first commit has not happened for waits, with its row, and is recorded
/// where the commit dispatches it.
#[test]
fn a_held_press_is_recorded_when_the_commit_replays_it() {
    let mut ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    ui_runtime.synchronize_window_snapshot(
        id,
        flui_platform::WindowExecutionState::Running,
        true,
        true,
    );
    ui_runtime.defer_first_frame();
    ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()));
    let (rows, _tap) = tapped(&ui_runtime);

    ui_runtime.enter(|ui_runtime| {
        ui_runtime.handle_input_addressed(
            id,
            PlatformInput::Pointer(
                make_down_event(Offset::new(4.0, 6.0), PointerKind::Touch).expect("finite"),
            ),
        )
    });
    assert!(rows.borrow().is_empty(), "the press waits for the commit");

    ui_runtime.allow_first_frame();
    let _ = ui_runtime.pump(
        &mut flui_foundation::ManualClock::new(),
        &mut ScriptedSink::always_presents(),
    );
    assert_eq!(
        *rows.borrow(),
        [TapEvent::Pointer(InputOutcome::Handled)],
        "the replayed press is recorded"
    );
}

/// The assistive cursor's move is recorded for a presentation this runtime hosts and returns
/// `true`; for one it no longer hosts it returns `false` and records nothing.
#[test]
fn an_assistive_focus_move_is_recorded_for_a_hosted_presentation_only() {
    let mut ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let gone = ui_runtime.install_second_presentation_for_test();
    assert!(ui_runtime.close_presentation_entered(gone));
    let (rows, _tap) = tapped(&ui_runtime);

    assert!(ui_runtime.enter(|ui_runtime| ui_runtime.dispatch_assistive_focus(id, None)));
    assert_eq!(
        rows.take(),
        [TapEvent::AssistiveFocus(None, InputOutcome::Handled)]
    );
    assert!(
        !ui_runtime.enter(|ui_runtime| ui_runtime.dispatch_assistive_focus(gone, None)),
        "a presentation that is gone reports no move"
    );
    assert!(rows.borrow().is_empty(), "and records nothing");
}

/// How long a test waits for a reader thread before it calls the read hung.
const READER_BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// A recording of `id`'s input, started at a drain through a driver lease, with the lines its
/// start queued taken: the lease, whose stream carries the recording's rows.
fn started_recording(
    ui_runtime: &UiRuntime,
    id: PresentationId,
) -> flui_view::dev_agent::WindowLease {
    let window = ui_runtime
        .leased_window(id)
        .expect("the ui_runtime hosts the presentation");
    let mut reply = window
        .call::<flui_protocol::method::RecordingStart>(flui_protocol::record::RecordParams::input(
            None,
        ))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    reply
        .try_take()
        .expect("the owner answered at the drain")
        .expect("the runtime admits a recording");
    let lease = window.into_lease();
    while lease.stream().try_next().is_some() {}
    lease
}

/// A read parked on a recording gets the row the owner records next, promptly: the push wakes
/// it, for a finite deadline and for one past the clock's range (the untimed wait).
#[test]
fn a_parked_recording_read_gets_the_row_the_owner_records_next() {
    use std::time::Duration;
    for timeout in [Duration::from_secs(30), Duration::MAX] {
        let (row, elapsed) =
            super::agent_events::on_owner_thread(&format!("the read of {timeout:?}"), move || {
                let (ui_runtime, id) = keyed_runtime();
                let recording = started_recording(&ui_runtime, id);
                let (sender, answer) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let row = recording.stream().recv_timeout(timeout);
                    let _ = sender.send((row, started.elapsed()));
                });
                super::agent_events::let_the_reader_park();

                assert!(press_key(&ui_runtime, id, Code::KeyA));

                answer.recv().expect("the reader answers")
            });
        assert!(row.is_some(), "the read of {timeout:?} got no row");
        assert!(
            elapsed < Duration::from_secs(10),
            "the read of {timeout:?} woke only after {elapsed:?}"
        );
    }
}

/// A read parked on a recording sees it end promptly when the runtime goes: the `end` row, then
/// the end of the stream.
#[test]
fn a_parked_recording_read_sees_the_recording_end() {
    use std::time::Duration;
    for timeout in [Duration::from_secs(30), Duration::MAX] {
        let (last, end, elapsed) =
            super::agent_events::on_owner_thread(&format!("the read of {timeout:?}"), move || {
                let (ui_runtime, id) = keyed_runtime();
                let recording = started_recording(&ui_runtime, id);
                let (sender, answer) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let last = recording.stream().recv_timeout(timeout);
                    let end = recording.stream().recv_timeout(timeout);
                    let _ = sender.send((last, end, started.elapsed()));
                });
                super::agent_events::let_the_reader_park();

                drop(ui_runtime);

                answer.recv().expect("the reader answers")
            });
        assert!(last.is_some(), "the read of {timeout:?} got no end row");
        assert!(end.is_none(), "the recording ended: {end:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "the read of {timeout:?} woke only after {elapsed:?}"
        );
    }
}

/// A read with a finite deadline and no row queued gives up at the deadline, not before and not
/// never.
#[test]
fn a_recording_read_with_no_row_queued_returns_none_at_its_deadline() {
    use std::time::Duration;
    let (ui_runtime, id) = keyed_runtime();
    let recording = started_recording(&ui_runtime, id);
    let (sender, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let row = recording.stream().recv_timeout(Duration::from_millis(50));
        let _ = sender.send((row, started.elapsed()));
    });

    let answered = answer.recv_timeout(READER_BOUND);
    assert!(answered.is_ok(), "the read never reached its deadline");
    let (row, elapsed) = answered.expect("the check above answered");
    assert!(row.is_none(), "nothing was queued: {row:?}");
    assert!(
        elapsed >= Duration::from_millis(50),
        "the read gave up early, after {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "the read gave up late, after {elapsed:?}"
    );
}
