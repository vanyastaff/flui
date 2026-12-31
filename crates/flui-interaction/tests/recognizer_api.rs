//! Public gesture recognizer extension and attachment contracts.

#[path = "recognizer_api/contracts.rs"]
mod contracts;
#[path = "recognizer_api/drag.rs"]
mod drag;
#[path = "recognizer_api/gestures_taken.rs"]
mod gestures_taken;
#[path = "recognizer_api/locks_swipe.rs"]
mod locks_swipe;
#[path = "recognizer_api/long_press_multi_tap.rs"]
mod long_press_multi_tap;
#[path = "recognizer_api/multidrag.rs"]
mod multidrag;
#[path = "recognizer_api/observability.rs"]
mod observability;
#[path = "recognizer_api/presets.rs"]
mod presets;
#[path = "recognizer_api/scale_force_press.rs"]
mod scale_force_press;
#[path = "recognizer_api/settings_admission.rs"]
mod settings_admission;
#[path = "recognizer_api/smoothing.rs"]
mod smoothing;
#[path = "recognizer_api/tap_contracts.rs"]
mod tap_contracts;
#[path = "recognizer_api/tapdrag.rs"]
mod tapdrag;

/// `clock`'s reading on the event timeline an arena built over it uses.
fn at(clock: &flui_foundation::ManualClock) -> flui_platform::EventTime {
    flui_platform::EventTime::from_nanos(
        u64::try_from(clock.elapsed().as_nanos()).expect("test time fits"),
    )
}
