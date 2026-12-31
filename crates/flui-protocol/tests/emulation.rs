//! `emulation.set_preferences` on the wire: what a scale may be, and that a call refuses the field
//! nobody knows while an answer's reader passes over it (ADR-0605).

use std::time::Duration;

use flui_protocol::audit::TextScaleParams;
use flui_protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_protocol::input_recording::Brightness;
use flui_protocol::native_recording::Motion;
use flui_protocol::session::WindowHolds;
use flui_protocol::tree::WindowId;
use flui_protocol::window::Environment;
use serde_json::json;

#[test]
fn a_text_scale_is_a_whole_number_of_hundredths_in_its_range() {
    for hundredths in 2..=6400_u32 {
        // The number a person writes, read as JSON reads it.
        let written = format!("{}.{:02}", hundredths / 100, hundredths % 100);
        let scale: TextScale = serde_json::from_str(&written).expect(&written);
        assert_eq!(scale.get().to_string(), scale.to_string());
        let read_again = serde_json::to_string(&scale).expect("a scale serializes");
        assert_eq!(
            serde_json::from_str::<TextScale>(&read_again).ok(),
            Some(scale)
        );
        assert_eq!(TextScale::try_new(f64::from(hundredths) / 100.0), Ok(scale));
    }
    for refused in [
        0.0,
        0.01,
        -1.0,
        1.005,
        1.333,
        64.01,
        100.0,
        f64::NAN,
        f64::INFINITY,
    ] {
        assert!(TextScale::try_new(refused).is_err(), "{refused}");
    }
}

#[test]
fn a_call_refuses_a_field_nobody_knows_and_an_answer_is_read_without_it() {
    let window = WindowId::nth(1).expect("nonzero");
    let id = serde_json::to_value(window).expect("a window id serializes");
    let read = serde_json::from_value::<EmulationParams>;
    let whole = EmulatedPreferences::new()
        .text_scale(TextScale::DOUBLE)
        .brightness(Brightness::Dark)
        .motion(Motion::Reduce)
        .high_contrast(true);
    let written = json!({
        "text_scale": 2.0, "brightness": "dark", "motion": "reduce", "high_contrast": true
    });
    let asked = EmulationParams::new(window, whole);
    assert_eq!(
        serde_json::to_value(asked).expect("the call serializes"),
        json!({ "window": id, "preferences": written })
    );
    assert_eq!(
        read(json!({ "window": id, "preferences": written })).ok(),
        Some(asked)
    );
    for refused in [
        json!({ "window": id, "preferences": { "textScale": 2.0 } }),
        json!({ "window": id, "preferences": {}, "text_scale": 2.0 }),
        json!({ "window": id, "text_scale": 2.0 }),
        json!({ "window": id }),
        json!({ "window": id, "preferences": { "text_scale": 1.333 } }),
    ] {
        assert!(read(refused.clone()).is_err(), "{refused}");
    }

    // An answer of a later application holds a field this reader does not know.
    let later = json!({ "text_scale": 2.0, "contrast_ratio": 7 });
    let expected = Some(EmulatedPreferences::new().text_scale(TextScale::DOUBLE));
    let mut environment = serde_json::to_value(Environment::new(window, Brightness::Light))
        .expect("an environment serializes");
    assert_eq!(environment.get("emulated"), None);
    environment["emulated"] = later.clone();
    let environment: Environment = serde_json::from_value(environment).expect("it is read");
    assert_eq!(environment.emulated, expected);
    let mut holds = serde_json::to_value(WindowHolds::new(window)).expect("holds serialize");
    holds["emulated"] = later;
    let holds: WindowHolds = serde_json::from_value(holds).expect("they are read");
    assert_eq!(holds.emulated, expected);
}

/// A misspelled `scales` would audit the default ones and pass at them.
#[test]
fn an_audit_of_larger_text_refuses_a_field_nobody_knows() {
    let window = WindowId::nth(1).expect("nonzero");
    let id = serde_json::to_value(window).expect("a window id serializes");
    let read = serde_json::from_value::<TextScaleParams>;
    let asked = read(json!({ "window": id, "scales": [3.0], "settle_ms": 70_000 }));
    let asked = asked.expect("each field is one it has");
    assert_eq!(asked.scales, [TextScale::try_new(3.0).expect("a scale")]);
    // As a wait does, it takes its own most for a longer time.
    assert_eq!(asked.effective_settle(), Duration::from_secs(60));
    for refused in [
        json!({ "window": id, "scale": [3.0] }),
        json!({ "window": id, "settle": 70 }),
    ] {
        assert!(read(refused.clone()).is_err(), "{refused}");
    }
}
