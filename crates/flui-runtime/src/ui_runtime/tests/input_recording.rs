//! The input a runtime records for its taps: the verdict `handle_input_addressed` returns on the
//! recording path, a held press's row, an assistive cursor move's row, and a dispatch whose
//! handler panicked.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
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
enum Seen {
    Key(Code, InputOutcome),
    Pointer(InputOutcome),
    AssistiveFocus(Option<u64>, InputOutcome),
}

type Rows = Rc<RefCell<Vec<Seen>>>;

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
            let seen = match &row.input {
                HostInput::Platform(PlatformInput::Keyboard(key)) => {
                    Seen::Key(key.code, row.outcome)
                }
                HostInput::Platform(PlatformInput::Pointer(_)) => Seen::Pointer(row.outcome),
                HostInput::AssistiveFocus(node) => {
                    Seen::AssistiveFocus(node.map(|node| node.0), row.outcome)
                }
                _ => return,
            };
            log.borrow_mut().push(seen);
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
pub(crate) fn a_key_returns_its_handled_verdict_and_records_it() {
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
        let expected: Vec<Seen> = outcome
            .map(|outcome| Seen::Key(code, outcome))
            .into_iter()
            .collect();
        let rows = tap.as_ref().map_or_default(|(rows, _)| rows.take());
        assert_eq!(rows, expected, "rows for {code:?}, recorded: {recorded}");
    }
}

/// A dispatch whose handler panics is recorded as handled, with no sequence, and the panic
/// then reaches the caller.
pub(crate) fn a_recorded_dispatch_that_panicked_is_recorded_then_raised() {
    let (ui_runtime, id) = keyed_runtime();
    let (rows, _tap) = tapped(&ui_runtime);

    let failure = catch_unwind(AssertUnwindSafe(|| {
        press_key(&ui_runtime, id, Code::KeyP);
    }))
    .expect_err("the handler's panic reaches the caller");

    assert_eq!(failure.downcast_ref::<&str>(), Some(&"key handler probe"));
    assert_eq!(
        *rows.borrow(),
        [Seen::Key(Code::KeyP, InputOutcome::Handled)],
        "the failed dispatch is recorded once"
    );
    assert!(
        press_key(&ui_runtime, id, Code::KeyA),
        "the next input runs"
    );
}

/// Pointer input the first commit has not happened for waits, with its row, and is recorded
/// where the commit dispatches it.
pub(crate) fn a_held_press_is_recorded_when_the_commit_replays_it() {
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
        [Seen::Pointer(InputOutcome::Handled)],
        "the replayed press is recorded"
    );
}

/// The assistive cursor's move is recorded for a presentation this runtime hosts and returns
/// `true`; for one it no longer hosts it returns `false` and records nothing.
pub(crate) fn an_assistive_focus_move_is_recorded_for_a_hosted_presentation_only() {
    let mut ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    let gone = ui_runtime.install_second_presentation_for_test();
    assert!(ui_runtime.close_presentation_entered(gone));
    let (rows, _tap) = tapped(&ui_runtime);

    assert!(ui_runtime.enter(|ui_runtime| ui_runtime.dispatch_assistive_focus(id, None)));
    assert_eq!(
        rows.take(),
        [Seen::AssistiveFocus(None, InputOutcome::Handled)]
    );
    assert!(
        !ui_runtime.enter(|ui_runtime| ui_runtime.dispatch_assistive_focus(gone, None)),
        "a presentation that is gone reports no move"
    );
    assert!(rows.borrow().is_empty(), "and records nothing");
}
