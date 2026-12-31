//! What one window emulates among a runtime's several (ADR-0605 §1): the others read their host,
//! and it ends with its window or its runtime.

use flui_protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_protocol::method;
use flui_protocol::record::RecordParams;
use flui_protocol::session::WindowParams;
use flui_view::dev_agent::WindowLease;

use super::agent_semantics::answer;
use super::*;

fn emulate(ui_runtime: &UiRuntime, lease: &WindowLease) {
    let set = EmulatedPreferences::new().text_scale(TextScale::DOUBLE);
    let asked = lease
        .call::<method::EmulationSetPreferences>(EmulationParams::new(lease.window(), set))
        .expect("the inbox has room");
    let told = answer(ui_runtime, asked).expect("the set is taken");
    assert_eq!((told.emulated, told.text_scale), (Some(set), Some(2.0)));
}

/// A set reaches the window it names and no sibling. Its window's close ends it with the lease, so
/// the runtime's input may be recorded again; and a runtime dropped under one, as a restart drops
/// it, ends the lease.
#[test]
fn an_emulation_reaches_one_window_and_ends_with_it() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let kept = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the runtime hosts its primary presentation");
    let closing = ui_runtime.leased_window(second).expect("the second window");
    emulate(&ui_runtime, &closing);
    let read = kept
        .call::<method::WindowEnvironment>(WindowParams::new(kept.id()))
        .expect("the inbox has room");
    let sibling = answer(&ui_runtime, read).expect("the sibling is read");
    assert_eq!((sibling.emulated, sibling.text_scale), (None, None));

    let record = |ui_runtime: &UiRuntime| {
        let asked = kept
            .call::<method::RecordingStart>(RecordParams::input(Some(kept.id())))
            .expect("the inbox has room");
        answer(ui_runtime, asked)
    };
    assert!(record(&ui_runtime).is_err(), "a window is emulated");
    assert!(ui_runtime.close_presentation_entered(second));
    assert!(closing.is_ended());
    let recording = record(&ui_runtime);
    assert!(recording.is_ok(), "{recording:?}");
    drop(ui_runtime);

    let restarted = UiRuntime::for_test();
    let lease = restarted
        .leased_window(restarted.presentation_id())
        .expect("the runtime hosts its primary presentation");
    emulate(&restarted, &lease);
    drop(restarted);
    assert!(lease.is_ended());
}

/// A recording beside the calls of another window's lease hears of no set made here, though its
/// rows are of the whole runtime's input; the numbers the two windows give their leases are alike.
#[test]
fn a_recording_beside_the_calls_of_another_window_refuses_a_set() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let [recording, emulating] = [ui_runtime.presentation_id(), second]
        .map(|window| (ui_runtime.leased_window(window)).expect("the runtime hosts both windows"));
    let asked = recording
        .call::<method::RecordingStart>(RecordParams::input(Some(recording.id())).beside_calls())
        .expect("the inbox has room");
    assert!(answer(&ui_runtime, asked).is_ok(), "nothing is emulated");

    let set = EmulatedPreferences::new().text_scale(TextScale::DOUBLE);
    let asked = emulating
        .call::<method::EmulationSetPreferences>(EmulationParams::new(emulating.window(), set))
        .expect("the inbox has room");
    let refused = answer(&ui_runtime, asked).expect_err("the recording's reader hears of no set");
    assert_eq!(refused.code, flui_protocol::error::ErrorCode::Busy);
    emulate(&ui_runtime, &recording);
}
