//! Protocol 0.5's wire spelling, one table: each line is the JSON a client writes or reads,
//! and it must read into the type and write back unchanged. A field respelled, a variant
//! renamed or a default no longer left out changes a line here.

#![cfg(feature = "serde")]

use std::fmt::Debug;

use flui_protocol::input::{TypeMode, TypeTextParams};
use flui_protocol::method::{MethodEffect, ServedBy, Tier};
use flui_protocol::{
    act::ActOutcome, act::ActParams, act::Actionability, act::ActionabilityCheck, act::EffectKind,
    act::EffectUnit, app::AppConfigReading, app::AppMemoryReading, audit::AuditReport,
    audit::AuditRule, error::ErrorCode, error::ErrorObject, error::HandleKind, events::Event,
    events::EventName, geometry::LogicalInsets, input::DeviceClass, input::Direction,
    input::InputKind, input::InputParams, input::InputPath, input::Journal, input::PointerButton,
    input::PointerDevice, input::PressKeysParams, input::ScrollUnit,
    input::ScrollUntilVisibleParams, input::SwipeParams, input::TapParams,
    input_recording::Brightness, locator::LocateParams, locator::Locator, locator::Matches,
    locator::Target, locator::TextMatch, perf::FramePhase, perf::PerfExpectParams,
    perf::PerfReport, session::AppDescription, session::ClientRole, session::Hello,
    session::Isolation, session::Placement, session::Platform, snapshot::ChangedField,
    snapshot::Snapshot, tree::ElementId, tree::ElementRef, tree::WindowId, verdict::Verdict,
    version::ProtocolVersion, wait::ClearedBy, wait::Condition, wait::SettleScope,
    wait::UnsettledReason, wait::WaitEnd, wait::WaitOutcome, wait::WaitParams,
    window::CaptureSource, window::Environment, window::MotionPolicy, window::Screenshot,
    wire::ActionName, wire::Role,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// `json` reads into `T` and writes back as the same JSON.
fn round_trips<T: Serialize + DeserializeOwned + Debug>(json: Value) -> T {
    let value: T = serde_json::from_value(json.clone()).unwrap_or_else(|e| {
        panic!(
            "{json} does not read as {}: {e}",
            std::any::type_name::<T>()
        )
    });
    assert_eq!(
        serde_json::to_value(&value).expect("a wire value serializes"),
        json,
        "{} does not write back as it was read",
        std::any::type_name::<T>()
    );
    value
}

/// Every variant of a vocabulary enum is spelled as its `name()`.
fn spelled_as_named<T>(all: &[T], name: impl Fn(T) -> &'static str)
where
    T: Serialize + DeserializeOwned + Copy + PartialEq + Debug,
{
    for &variant in all {
        let json = Value::String(name(variant).to_owned());
        assert_eq!(serde_json::to_value(variant).ok(), Some(json.clone()));
        assert_eq!(serde_json::from_value::<T>(json).ok(), Some(variant));
    }
}

#[test]
fn every_vocabulary_enum_is_spelled_as_it_is_named() {
    spelled_as_named(ActionabilityCheck::ALL, ActionabilityCheck::name);
    spelled_as_named(AuditRule::ALL, AuditRule::name);
    spelled_as_named(CaptureSource::ALL, CaptureSource::name);
    spelled_as_named(ChangedField::ALL, ChangedField::name);
    spelled_as_named(ClientRole::ALL, ClientRole::name);
    spelled_as_named(DeviceClass::ALL, DeviceClass::name);
    spelled_as_named(Direction::ALL, Direction::name);
    spelled_as_named(EffectKind::ALL, EffectKind::name);
    spelled_as_named(EffectUnit::ALL, EffectUnit::name);
    spelled_as_named(ErrorCode::ALL, ErrorCode::name);
    spelled_as_named(EventName::ALL, EventName::name);
    spelled_as_named(FramePhase::ALL, FramePhase::name);
    spelled_as_named(HandleKind::ALL, HandleKind::name);
    spelled_as_named(InputKind::ALL, InputKind::name);
    spelled_as_named(InputPath::ALL, InputPath::name);
    spelled_as_named(Isolation::ALL, Isolation::name);
    spelled_as_named(MethodEffect::ALL, MethodEffect::name);
    spelled_as_named(PointerButton::ALL, PointerButton::name);
    spelled_as_named(PointerDevice::ALL, PointerDevice::name);
    spelled_as_named(ScrollUnit::ALL, ScrollUnit::name);
    spelled_as_named(ServedBy::ALL, ServedBy::name);
    spelled_as_named(Snapshot::ALL, Snapshot::name);
    spelled_as_named(Tier::ALL, Tier::name);
    spelled_as_named(TypeMode::ALL, TypeMode::name);
    spelled_as_named(UnsettledReason::ALL, UnsettledReason::name);
    spelled_as_named(Verdict::ALL, Verdict::name);
    spelled_as_named(ClearedBy::ALL, ClearedBy::name);
    spelled_as_named(SettleScope::ALL, SettleScope::name);
    spelled_as_named(WaitEnd::ALL, WaitEnd::name);
    spelled_as_named(Platform::ALL, Platform::name);
    {
        use flui_protocol::native_recording::{
            Absence, Appearance, Autofill, Availability, Backend, CancelReason, Capitalization,
            CloseAnswer, CloseCause, Correction, CutReason, DynamicRange, EnterAction, Execution,
            FailureKind, Gamut, GestureComponent, GesturePhase, InputPurpose, MemoryPressureLevel,
            Modifier, PointerKind, ScrollBarVisibility, ScrollPhase, ScrollTrackClick, ScrollUnit,
            SessionEndPhase, StoreError, StoreLockKind, Stream, ViewportStatus, WheelAxis,
            WindowMode,
        };
        spelled_as_named(Absence::ALL, Absence::name);
        spelled_as_named(ScrollBarVisibility::ALL, ScrollBarVisibility::name);
        spelled_as_named(ScrollTrackClick::ALL, ScrollTrackClick::name);
        spelled_as_named(CloseAnswer::ALL, CloseAnswer::name);
        spelled_as_named(CloseCause::ALL, CloseCause::name);
        spelled_as_named(CutReason::ALL, CutReason::name);
        spelled_as_named(InputPurpose::ALL, InputPurpose::name);
        spelled_as_named(EnterAction::ALL, EnterAction::name);
        spelled_as_named(Capitalization::ALL, Capitalization::name);
        spelled_as_named(Correction::ALL, Correction::name);
        spelled_as_named(Autofill::ALL, Autofill::name);
        spelled_as_named(StoreError::ALL, StoreError::name);
        spelled_as_named(StoreLockKind::ALL, StoreLockKind::name);
        spelled_as_named(Appearance::ALL, Appearance::name);
        spelled_as_named(Availability::ALL, Availability::name);
        spelled_as_named(Execution::ALL, Execution::name);
        spelled_as_named(WindowMode::ALL, WindowMode::name);
        spelled_as_named(Backend::ALL, Backend::name);
        spelled_as_named(DynamicRange::ALL, DynamicRange::name);
        spelled_as_named(Gamut::ALL, Gamut::name);
        spelled_as_named(CancelReason::ALL, CancelReason::name);
        spelled_as_named(FailureKind::ALL, FailureKind::name);
        spelled_as_named(GestureComponent::ALL, GestureComponent::name);
        spelled_as_named(GesturePhase::ALL, GesturePhase::name);
        spelled_as_named(MemoryPressureLevel::ALL, MemoryPressureLevel::name);
        spelled_as_named(Modifier::ALL, Modifier::name);
        spelled_as_named(SessionEndPhase::ALL, SessionEndPhase::name);
        spelled_as_named(Stream::ALL, Stream::name);
        spelled_as_named(PointerKind::ALL, PointerKind::name);
        spelled_as_named(ScrollPhase::ALL, ScrollPhase::name);
        spelled_as_named(ScrollUnit::ALL, ScrollUnit::name);
        spelled_as_named(ViewportStatus::ALL, ViewportStatus::name);
        spelled_as_named(WheelAxis::ALL, WheelAxis::name);
    }
}

#[test]
fn a_locator_writes_only_what_it_requires() {
    let locator: Locator = round_trips(json!({
        "window": "w3",
        "role": "button",
        "name": {"match": "exact", "text": "Increment"},
        "value": {"match": "prefix", "text": "1", "ignore_case": true},
        "identifier": "counter",
        "state": {"disabled": false, "checked": true},
        "within": {"role": "group"},
        "has": {"name": {"match": "contains", "text": "+"}},
        "pick": {"nth": 2},
    }));
    assert_eq!(locator.role, Some(Role::Button));
    let built = Locator::role(Role::Button).name("Increment");
    assert_eq!(
        serde_json::to_value(&built).ok(),
        Some(json!({"role": "button", "name": {"match": "exact", "text": "Increment"}})),
        "a strict pick and an empty state are left out"
    );
    for pick in [json!("first"), json!("last")] {
        round_trips::<Locator>(json!({"role": "button", "pick": pick}));
    }
    assert_eq!(
        serde_json::from_value::<Locator>(json!({"role": "button", "pick": "strict"})).ok(),
        Some(Locator::role(Role::Button)),
        "`strict` is the default pick, spelled out or not"
    );
    assert_eq!(
        TextMatch::contains("Save").ignoring_case(),
        serde_json::from_value(json!({"match": "contains", "text": "Save", "ignore_case": true}))
            .expect("a text match reads")
    );
}

/// Generational ids that differ in their place, in which of the things there they name and in
/// whose places they are of, each with its one spelling.
#[test]
fn a_handle_is_its_place_and_which_of_the_things_there() {
    let region = 1 << 63;
    for (packed, spelled) in [
        (1 << 32, "e1"),
        ((1 << 32) + 11, "e12"),
        ((3 << 32) + 11, "e12.3"),
        (region + (1 << 32) + 11, "e12r"),
        (region + (3 << 32) + 11, "e12r.3"),
        (u64::MAX, "e4294967296r.2147483647"),
    ] {
        let element = ElementId::from_u64(packed).expect("a generation");
        assert_eq!(json!(element), json!(spelled));
        assert_eq!(round_trips::<ElementId>(json!(spelled)).as_u64(), packed);
    }
    assert_eq!(
        round_trips::<WindowId>(json!("w3.2")).as_u64(),
        (2 << 32) + 2
    );
    assert_eq!(ElementId::nth(12), "e12".parse().ok());
    assert_eq!(WindowId::nth(3), "w3".parse().ok());
}

#[test]
fn a_handle_has_one_spelling() {
    for refused in [
        "",
        "e",
        "12",
        "E1",
        " e1",
        "e1 ",
        "e-1",
        "e0",
        "e012",
        "e+1",
        "e12.",
        "e12.0",
        "e12.1",
        "e12.03",
        "e12.3.1",
        "e12.3r",
        "er",
        "e12rr",
        "e4294967297",
        "e1.2147483648",
        "e1.4294967296",
        "w1",
    ] {
        assert!(refused.parse::<ElementId>().is_err(), "{refused}");
    }
    for refused in ["w3r", "w0", "w3.1", "e3"] {
        assert!(refused.parse::<WindowId>().is_err(), "{refused}");
    }
    // A number with no generation names no thing, and a window is no region of a text.
    assert_eq!(ElementId::from_u64(12), None);
    assert_eq!(ElementId::from_u64((1 << 63) + 11), None);
    assert_eq!(WindowId::from_u64((1 << 63) + (1 << 32)), None);
    assert_eq!((ElementId::nth(0), WindowId::nth(0)), (None, None));
}

#[test]
fn an_element_ref_is_window_slash_element() {
    let element: ElementRef = round_trips(json!("w3/e12"));
    assert_eq!(element.to_string(), "w3/e12");
    for refused in [
        "w3",
        "e12",
        "w3/",
        "/e12",
        "w3/w12",
        "e3/e12",
        "w03/e12",
        "w3/e12/e1",
    ] {
        assert!(
            refused.parse::<ElementRef>().is_err(),
            "`{refused}` is not an element ref"
        );
    }
}

#[test]
fn targets_and_acts_name_what_they_aim_at() {
    round_trips::<Target>(json!({"element": "w3/e12"}));
    round_trips::<Target>(json!({"locator": {"identifier": "save"}}));
    round_trips::<Target>(json!({"point": {"window": "w3", "at": {"x": 10.0, "y": 20.5}}}));
    let act: ActParams = round_trips(json!({
        "target": {"element": "w3/e12"},
        "action": "set_value",
        "value": "42",
        "snapshot": "delta",
    }));
    assert_eq!(act.action, ActionName::SetValue);
    round_trips::<ActParams>(json!({"target": {"element": "w3/e12"}, "action": "invoke"}));
    round_trips::<LocateParams>(json!({"locator": {"role": "button"}, "max_matches": 5}));
    round_trips::<Matches>(json!({
        "matches": [{
            "element": "w3/e12",
            "revision": 7,
            "node": {"id": "e12", "role": "button", "native_role": "Button", "identifier": "save"},
        }],
        "omitted": 3,
    }));
}

#[test]
fn input_is_a_per_device_action_sequence_and_gestures_flatten_their_options() {
    round_trips::<InputParams>(json!({
        "window": "w3",
        "actions": {"sources": [
            {"type": "pointer", "id": "finger", "device": "touch", "actions": [
                {"type": "move", "to": {"x": 10.0, "y": 10.0}},
                {"type": "down", "pressure": 0.5},
                {"type": "move", "to": {"x": 80.0, "y": 10.0}, "duration_ms": 120},
                {"type": "up"},
                {"type": "cancel"},
            ]},
            {"type": "pointer", "id": "mouse", "actions": [
                {"type": "down", "button": "secondary"},
                {"type": "pause", "duration_ms": 16},
            ]},
            {"type": "wheel", "id": "wheel", "actions": [
                {"type": "scroll", "at": {"x": 5.0, "y": 5.0}, "delta_y": 3.0, "unit": "line"},
                {"type": "pause"},
            ]},
            {"type": "keys", "id": "kbd", "actions": [
                {"type": "down", "key": "Control"},
                {"type": "down", "key": "a"},
                {"type": "up", "key": "a"},
                {"type": "up", "key": "Control"},
            ]},
            {"type": "text", "text": "héllo"},
            {"type": "ime", "actions": [
                {"type": "set_composition", "text": "ni", "cursor": 2},
                {"type": "set_composition", "text": "ni", "caret_hidden": true},
                {"type": "commit", "text": "你"},
                {"type": "cancel"},
            ]},
            {"type": "trackpad", "id": "pad", "actions": [
                {"type": "begin", "at": {"x": 50.0, "y": 50.0}},
                {"type": "pinch", "scale": 1.5},
                {"type": "rotate", "degrees": 15.0},
                {"type": "pan", "dx": 4.0, "dy": -2.0},
                {"type": "end"},
            ]},
        ]},
        "via": {"prefer": "os", "require": true},
        "snapshot": "full",
    }));
    let tap: TapParams = round_trips(json!({
        "target": {"locator": {"role": "button"}},
        "via": {"prefer": "semantic"},
        "force": true,
        "timeout_ms": 1000,
        "snapshot": "delta",
    }));
    assert!(tap.options.force, "gesture options sit beside the target");
    let session_default: InputParams =
        round_trips(json!({"window": "w3", "actions": {"sources": []}}));
    assert_eq!(
        session_default.via, None,
        "an omitted path is the session's"
    );
    let synthetic: InputParams = round_trips(json!({
        "window": "w3",
        "actions": {"sources": []},
        "via": {},
    }));
    assert_eq!(
        synthetic.via.map(|policy| policy.prefer),
        Some(InputPath::Synthetic),
        "an explicit synthetic path stays explicit"
    );
    round_trips::<TapParams>(json!({"target": {"element": "w3/e12"}, "button": "secondary"}));
    round_trips::<SwipeParams>(json!({
        "target": {"element": "w3/e12"},
        "direction": "up",
        "distance": 200.0,
        "velocity": 3000.0,
    }));
    round_trips::<PressKeysParams>(json!({"window": "w3", "keys": ["Control+a", "Delete"]}));
    round_trips::<Journal>(json!({
        "entries": [{
            "seq": 41,
            "device": "touch",
            "kind": "pointer_down",
            "at": {"x": 10.0, "y": 10.0},
            "time_us": 16_667,
            "injected": true,
        }, {"seq": 42, "device": "keyboard", "kind": "key_down", "time_us": 33_334}],
        "span": {"from": 41, "to": 42},
        "last": 49,
        "counts": [{"kind": "pointer_down", "count": 48}, {"kind": "key_down", "count": 1}],
        "dropped": 7,
    }));
}

#[test]
fn an_action_answers_its_path_its_effect_and_a_delta() {
    let outcome: ActOutcome = round_trips(json!({
        "via": "synthetic",
        "effect": {"kind": "ran"},
        "element": "w3/e12",
        "observed": {"from": 41, "to": 44},
        "snapshot": {"delta": {
            "from": 7,
            "to": 8,
            "appeared": [{"id": "e20", "role": "dialog", "native_role": "Dialog"}],
            "gone": ["w3/e15"],
            "changed": [{
                "node": {"id": "e12", "role": "button", "native_role": "Button", "name": "1"},
                "changed": ["name", "state"],
            }],
        }},
    }));
    assert_eq!(outcome.via, InputPath::Synthetic);
    round_trips::<ActOutcome>(json!({
        "via": "os",
        "effect": {"kind": "partial", "detail": "the third chord may have run", "sent": 2,
                   "total": 4, "unit": "chord"},
        "readback_failed": true,
    }));
    round_trips::<ActOutcome>(json!({
        "via": "semantic",
        "effect": {"kind": "ran"},
        "snapshot": {"full": {"protocol": "0.5", "revision": 8, "nodes": [],
                              "truncated": false}},
    }));
    let typed: ActOutcome = round_trips(json!({
        "via": "synthetic",
        "effect": {"kind": "ran"},
        "element": "w3/e12",
        "value": "Notes",
    }));
    assert_eq!(typed.value.as_deref(), Some("Notes"));
    let replaces: TypeTextParams =
        round_trips(json!({"target": {"element": "w3/e12"}, "text": "Notes"}));
    assert_eq!(replaces.mode, TypeMode::Replace);
    round_trips::<TypeTextParams>(
        json!({"target": {"element": "w3/e12"}, "text": "Notes", "mode": "insert"}),
    );
    let facts: Actionability = round_trips(json!({
        "attached": true,
        "rect": {"x": 8.0, "y": 8.0, "width": 100.0, "height": 32.0},
        "visible": true,
        "stable": true,
        "enabled": true,
        "receives": false,
        "point": {"x": 58.0, "y": 24.0},
        "covered_by": "- dialog \"Saving\" [ref=e20]",
        "focus": "around",
        "editable": true,
        "revision": 8,
    }));
    assert_eq!(facts.first_failed(), Some(ActionabilityCheck::Receives));
}

#[test]
fn waits_take_conditions_and_answer_the_last_observation() {
    let wait: WaitParams = round_trips(json!({
        "window": "w3",
        "condition": {"all": [
            {"appears": {"role": "dialog"}},
            {"gone": {"identifier": "spinner"}},
            {"matches": {"locator": {"identifier": "counter"},
                         "expect": {"value": {"match": "exact", "text": "1"}}}},
            {"matches": {"locator": {"role": "check_box"}, "expect": "focused"}},
            {"matches": {"locator": {"role": "check_box"}, "expect": {"count": 3}}},
            {"matches": {"locator": {"role": "check_box"},
                         "expect": {"state": {"checked": "mixed"}}}},
            {"matches": {"locator": {"identifier": "banner"}, "expect": "visible"}},
            {"matches": {"locator": {"root": true},
                         "expect": {"description": {"match": "contains", "text": "Inbox"}}}},
            {"any": ["settled", {"frames": 3}]},
            {"event": {"event": "window.snapshot_changed", "window": "w3"}},
        ]},
        "timeout_ms": 2000,
        "max_frames": 120,
    }));
    assert!(matches!(wait.condition, Condition::All(ref all) if all.len() == 10));
    let outcome: WaitOutcome = round_trips(json!({
        "end": "unsatisfied",
        "frames": 300,
        "observation": {"revision": 9, "count": 0},
        "unsettled": [
            {"reason": "pending_work", "cleared_by": "next_frame"},
            {"reason": "timer", "cleared_by": "deadline", "due_in_ms": 250},
            {"reason": "ticker", "window": "w3", "owner": "w3/e12",
             "site": {"file": "src/spinner.rs", "line": 40, "column": 9},
             "cleared_by": "next_frame"},
            {"reason": "platform_reply", "window": "w3", "cleared_by": "outside"},
        ],
        "scope": "complete",
    }));
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    assert_eq!(outcome.scope, SettleScope::Complete);
    // Only the test can release what is left: the wait ends idle, naming it.
    let idle: WaitOutcome = round_trips(json!({
        "end": "idle",
        "frames": 2,
        "observation": {"revision": 9, "count": 0},
        "unsettled": [{"reason": "background", "cleared_by": "test"}],
        "scope": "complete",
    }));
    assert_eq!(idle.end, WaitEnd::Idle);
    // An answer that names no scope counted its runtime's half alone.
    let runtime_only: WaitOutcome = serde_json::from_value(json!({
        "end": "satisfied",
        "frames": 1,
        "observation": {"revision": 2, "count": 1},
    }))
    .expect("an answer without a scope reads");
    assert_eq!(runtime_only.end, WaitEnd::Satisfied);
    assert_eq!(runtime_only.scope, SettleScope::RuntimeOnly);
}

#[test]
fn a_placement_names_its_safe_area() {
    let placement: Placement = round_trips(json!({
        "window": "w3",
        "size": {"width": 390.0, "height": 844.0},
        "scale": 3.0,
        "visible": true,
        "focused": true,
        "safe_area": {"top": 47.0, "right": 0.0, "bottom": 34.0, "left": 0.0},
    }));
    assert_eq!(
        placement.safe_area,
        Some(LogicalInsets::new(47.0, 0.0, 34.0, 0.0))
    );
    round_trips::<Placement>(json!({
        "window": "w3",
        "size": {"width": 800.0, "height": 600.0},
        "scale": 1.0,
        "visible": false,
        "focused": false,
    }));
}

/// An environment leaves out what the host did not observe, and says an observed "no" and an
/// observed empty list as what they are.
#[test]
fn an_environment_says_what_was_observed_and_what_is_in_effect() {
    let insets = json!({"top": 0.0, "right": 0.0, "bottom": 0.0, "left": 0.0});
    let unobserved: Environment = round_trips(json!({
        "window": "w3",
        "brightness": "light",
        "motion": "full",
        "text_sizing": {"kind": "fixed"},
        "view_insets": insets,
        "system_gesture_insets": insets,
    }));
    assert_eq!(unobserved.high_contrast, None);
    assert_eq!(unobserved.locales, None);
    let observed: Environment = round_trips(json!({
        "window": "w3",
        "platform": "android",
        "brightness": "dark",
        "high_contrast": false,
        "motion_preference": {"scaled": 0.5},
        "text_scale": 1.5,
        "text_weight": {"adjustment": 300},
        "locales": [],
        "regional": {"hour_cycle": "h23"},
        "accent_color": [0.0, 0.5, 1.0, 1.0],
        "scroll_bar_visibility": "always",
        "scroll_track_click": "jump_to_spot",
        "motion": "reduce",
        "text_sizing": {"kind": "linear", "factor": 1.5},
        "view_insets": {"top": 0.0, "right": 0.0, "bottom": 300.0, "left": 0.0},
        "system_gesture_insets": {"top": 0.0, "right": 24.0, "bottom": 0.0, "left": 24.0},
    }));
    assert_eq!(observed.high_contrast, Some(false));
    assert_eq!(observed.locales.as_deref(), Some(&[][..]));
    assert_eq!(observed.motion, MotionPolicy::Reduce);
}

/// The languages past the bound are counted, not sent.
#[test]
fn an_environment_names_its_first_languages_and_counts_the_rest() {
    let window = WindowId::nth(1).expect("one is a handle");
    let tags = |count: usize| (0..count).map(|number| format!("en-x-l{number}"));
    let bound = Environment::MAX_LOCALES;
    for (count, omitted) in [(0, 0), (bound, 0), (bound + 3, 3)] {
        let environment = Environment::new(window, Brightness::Light).locales(tags(count));
        assert_eq!(
            environment.locales,
            Some(tags(count.min(bound)).collect::<Vec<_>>())
        );
        assert_eq!(environment.omitted_locales, omitted, "of {count}");
    }
}

/// The files of an answer are held to their bound as they are read: a text that would decode to more is
/// refused undecoded, here one that is no base64 at all, and so is the file that takes the sum past it.
#[test]
fn the_files_of_an_answer_hold_no_more_than_its_bound_together() {
    use flui_protocol::dialog::{DialogAnswer, MAX_ANSWER_BYTES};

    let whole = MAX_ANSWER_BYTES.div_ceil(3) * 4;
    let zeros = |bytes: usize| "A".repeat(bytes / 3 * 4);
    let read = |contents: &[String]| {
        let files: Vec<_> = (contents.iter())
            .map(|contents| json!({ "name": "a", "contents": contents }))
            .collect();
        let refusals = [
            json!({ "files": files }),
            json!({ "folder": { "name": "f", "files": files } }),
        ]
        .map(|answer| {
            let read = serde_json::from_value::<DialogAnswer>(answer);
            read.err().map(|error| error.to_string())
        });
        let [files, folder] = refusals;
        assert_eq!(files, folder);
        files
    };
    let half = MAX_ANSWER_BYTES / 2;
    assert_eq!(read(&[zeros(half), zeros(half)]), None);
    for past in [
        vec!["!".repeat(whole + 1)],
        vec!["A".repeat(whole)],
        vec![zeros(half), zeros(half), zeros(half), "!".to_owned()],
    ] {
        let refused = read(&past).expect("more than an answer holds");
        assert!(refused.contains("at most 512 KiB together"), "{refused}");
    }
    let refused = read(&["!".repeat(whole)]).expect("no base64");
    assert!(refused.contains("base64"), "{refused}");
}

/// A tag is a language or nothing: one past the bound is counted, not cut, and the next one stands.
#[test]
fn an_environment_leaves_out_a_tag_past_its_bound_whole() {
    let tag = |bytes: usize| format!("en-x-{}", "a".repeat(bytes - 5));
    let (longest, longer) = (
        tag(Environment::MAX_LOCALE_LEN),
        tag(Environment::MAX_LOCALE_LEN + 1),
    );
    let window = WindowId::nth(1).expect("one is a handle");
    let tags = [longest.clone(), longer, "fr".to_owned()];
    let environment = Environment::new(window, Brightness::Light).locales(tags);
    assert_eq!(environment.locales, Some(vec![longest, "fr".to_owned()]));
    assert_eq!(environment.omitted_locales, 1);
}

#[test]
fn a_configuration_names_a_directory_and_a_hook_and_carries_neither() {
    round_trips::<AppConfigReading>(json!({
        "diagnostics_profile": "development",
        "exit_policy": "on_last_window_closed",
        "motion_override": "follow_system",
        "performance_overlay": false,
        "window": {
            "title": "Notes",
            "size": {"width": 800.0, "height": 600.0},
            "min_size": {"width": 320.0, "height": 240.0},
            "mode": "normal",
            "resizable": true,
            "frame": "system",
        },
        "storage": {"dir": "custom", "placement": true},
        "installed": ["dev_agent", "input_tap"],
    }));
}

#[test]
fn a_heap_is_counted_or_says_why_it_is_not() {
    let counted: AppMemoryReading =
        round_trips(json!({"heap": {"kind": "in_use", "bytes": 13_291_820}}));
    assert_eq!(counted.heap.bytes(), Some(13_291_820));
    let not: AppMemoryReading =
        round_trips(json!({"heap": {"kind": "not_measured", "reason": "nobody counts it"}}));
    assert_eq!(not.heap.bytes(), None);
}

#[test]
fn an_app_describes_its_build() {
    let first: AppDescription = round_trips(json!({"name": "Notes", "target": "linux"}));
    assert_eq!(first.flui, None);
    round_trips::<AppDescription>(json!({
        "name": "Notes",
        "pid": 42,
        "target": "linux",
        "id": "com.example.notes",
        "arch": "x86_64",
        "debug_assertions": true,
        "flui": "0.1.0-dev",
    }));
}

#[test]
fn scroll_until_names_the_scrollable_and_what_it_scrolls_to() {
    let params: ScrollUntilVisibleParams = round_trips(json!({
        "target": {"locator": {"identifier": "inbox"}},
        "until": {"name": {"match": "exact", "text": "Message 40"}},
        "direction": "down",
        "timeout_ms": 8000,
    }));
    assert_eq!(params.options.effective_timeout_ms(), 8_000);
    round_trips::<ScrollUntilVisibleParams>(json!({
        "target": {"element": "w3/e4"},
        "until": {"root": true, "role": "button"},
    }));
}

#[test]
fn events_are_named_with_their_params() {
    let frame: Event = round_trips(json!({
        "event": "window.frame",
        "params": {
            "window": "w3", "frame": 120, "presented": true, "time_us": 2_000_000,
            "work": {
                "began_us": 1_980_000, "took_us": 18_000, "build_us": 9_000, "layout_us": 6_000,
                "paint_us": 2_500, "period_us": 16_667,
            },
            "inputs": {"from": 41, "to": 43},
            "trail": {"since": "t47", "until": "t52"},
        },
    }));
    assert_eq!(frame.name(), EventName::WindowFrame);
    round_trips::<Event>(json!({"event": "events.gap", "params": {"missed": 12}}));
    round_trips::<Event>(
        json!({"event": "window.snapshot_changed", "params": {"window": "w3", "revision": 9}}),
    );
    round_trips::<Event>(json!({"event": "window.opened", "params": {"window": "w4"}}));
}

#[test]
fn captures_perf_and_audits_report_what_they_measured() {
    let capture: Screenshot = round_trips(json!({
        "source": "rendered",
        "width": 720,
        "height": 96,
        "scale": 2.0,
        "frame": 120,
        "region": {"x": 0.0, "y": 0.0, "width": 360.0, "height": 48.0},
        "blob": {"id": 1, "bytes": 4096, "media": "image/x-rgba8"},
    }));
    assert_eq!(capture.source, CaptureSource::Rendered);
    let report: PerfReport = round_trips(json!({
        "frames": 120,
        "frame_time": {"p50": 4.0, "p90": 6.0, "p95": 7.5, "p99": 12.0, "max": 20.0},
        "refresh_period_ms": 16.667,
        "dropped": 1,
        "janky": 0,
        "worst": [{"frame": 88, "ms": 20.0,
                   "phases": [{"phase": "layout", "ms": 9.0}], "tags": ["scrolling"]}],
    }));
    assert_eq!(report.dropped, Some(1));
    round_trips::<PerfReport>(json!({
        "frames": 60,
        "frame_time": {"p50": 1.0, "p90": 1.0, "p95": 1.0, "p99": 1.0, "max": 1.0},
    }));
    round_trips::<PerfExpectParams>(json!({
        "target": "android:SM-G991B",
        "budgets": [{"target": "android:SM-G991B",
                     "budget": {"max_dropped": 2, "p95_frame_time": {"periods": 1.0},
                                "p95_input_to_present": {"ms": 50.0}}}],
        "reports": [],
    }));
    let audit: AuditReport = round_trips(json!({
        "verdict": "cannot_verify",
        "checked": ["unnamed", "target_size"],
        "not_checked": [{"rule": "no_alternative", "reason": "this agent does not run it"}],
    }));
    assert_eq!(audit.verdict, Verdict::CannotVerify);
}

#[test]
fn an_error_carries_its_codes_fields_and_reads_a_newer_code_as_platform() {
    let ambiguous: ErrorObject = round_trips(json!({
        "code": "ambiguous",
        "message": "2 buttons match",
        "retry": "never",
        "candidates": ["- button \"OK\" [ref=e3]", "- button \"OK\" [ref=e9]"],
    }));
    assert_eq!(
        ambiguous,
        ErrorObject::ambiguous(
            "2 buttons match",
            vec![
                "- button \"OK\" [ref=e3]".into(),
                "- button \"OK\" [ref=e9]".into()
            ],
        )
    );
    round_trips::<ErrorObject>(json!({
        "code": "not_actionable",
        "message": "covered",
        "retry": "when_appears",
        "failed": "receives",
        "covered_by": "- dialog [ref=e20]",
    }));
    round_trips::<ErrorObject>(json!({
        "code": "gone",
        "message": "the app exited",
        "retry": "never",
        "kind": "process",
        "exit": 101,
    }));
    round_trips::<ErrorObject>(json!({
        "code": "timeout",
        "message": "the window did not answer in time",
        "retry": "soon",
        "effect": {"kind": "may_have_run", "detail": "the action is still queued"},
    }));
    round_trips::<ErrorObject>(json!({
        "code": "not_supported",
        "message": "no pen on this target",
        "retry": "never",
        "capability": "pen",
    }));
    let version = ErrorObject::version(ProtocolVersion::new(0, 5), ProtocolVersion::new(0, 6));
    assert_eq!(
        serde_json::to_value(&version).ok(),
        Some(json!({
            "code": "version",
            "message": "the app speaks protocol 0.5, the client 0.6",
            "retry": "never",
            "app": "0.5",
            "client": "0.6",
        }))
    );
    let newer: ErrorObject = serde_json::from_value(json!({
        "code": "rate_limited", "message": "slow down", "retry": "soon"
    }))
    .expect("an error with a newer code reads");
    assert_eq!(newer.code, ErrorCode::Platform);
}

#[test]
fn a_hello_names_the_token_version_and_client() {
    let hello: Hello = round_trips(json!({
        "token": "secret",
        "protocol": "0.5",
        "client": "flui-driver/0.1.0",
    }));
    assert_eq!(hello.protocol, ProtocolVersion::new(0, 5));
}

#[test]
fn a_hello_names_its_role_only_when_it_observes() {
    let observer: Hello = round_trips(json!({
        "token": "secret",
        "protocol": "0.9",
        "role": "observer",
    }));
    assert_eq!(observer.role, ClientRole::Observer);
    let driver: Hello = round_trips(json!({"token": "secret", "protocol": "0.9"}));
    assert_eq!(
        driver.role,
        ClientRole::Driver,
        "a hello naming no role drives"
    );
    assert_eq!(
        serde_json::from_value::<Hello>(json!({
            "token": "secret", "protocol": "0.9", "role": "driver",
        }))
        .map(|hello| hello.role)
        .ok(),
        Some(ClientRole::Driver),
        "a hello may name the driver's role too"
    );
    assert!(
        serde_json::from_value::<Hello>(json!({
            "token": "secret", "protocol": "0.9", "role": "admin",
        }))
        .is_err(),
        "a role the app does not know is refused, never read as another"
    );
}

/// A reload's report spells its reason by `kind`, leaves out a reason it has none of and reads a
/// report without one, and reads a reason a newer schema added as `Unknown`, keeping the rest of
/// the report.
#[test]
fn a_reload_report_spells_its_reason_and_reads_a_newer_one() {
    use flui_protocol::reload::{ReloadReason, ReloadReply, ReloadReport, ReloadTier};

    let report = round_trips::<ReloadReport>(json!({
        "outcome": { "applied": { "tier": "restart" } },
        "elapsed_ms": 900,
        "reason": { "kind": "shape", "file": "logic/src/lib.rs", "item": "struct Counter" }
    }));
    assert_eq!(
        report,
        ReloadReport::new(ReloadReply::applied(ReloadTier::Restart), 900).reason(
            ReloadReason::Shape {
                file: "logic/src/lib.rs".to_owned(),
                item: "struct Counter".to_owned(),
            }
        )
    );
    let older = round_trips::<ReloadReport>(json!({ "outcome": "unchanged", "elapsed_ms": 3 }));
    assert_eq!(older.reason, None, "a tool older than 0.35 gives none");
    let newer: ReloadReport = serde_json::from_value(json!({
        "outcome": "unchanged",
        "elapsed_ms": 3,
        "reason": { "kind": "a_later_reason", "file": "x" }
    }))
    .expect("a newer reason reads");
    assert_eq!(newer.reason, Some(ReloadReason::Unknown));
    assert_eq!(newer.outcome, ReloadReply::Unchanged);
    for (reason, kind) in [
        (ReloadReason::NotRunning, "not_running"),
        (ReloadReason::Requested, "requested"),
    ] {
        assert_eq!(
            serde_json::to_value(&reason).expect("a reason serializes"),
            json!({ "kind": kind })
        );
    }
}

/// A report of a build the application did not apply in its process names why the tool replaced
/// the process by `kind`, leaves the cause out when there is none, and reads a cause a newer
/// schema added as `Unknown`, keeping the rest of the report.
#[test]
fn a_reload_report_names_why_it_replaced_the_process() {
    use flui_protocol::reload::{
        ProcessFallback, ReloadReply, ReloadReport, ReloadTier, RestartFailureKind,
        UnappliedSetting,
    };

    let report = round_trips::<ReloadReport>(json!({
        "outcome": { "applied": { "tier": "process_restart" } },
        "elapsed_ms": 10_400,
        "fallback": { "kind": "no_outcome", "waited_ms": 10_000 }
    }));
    assert_eq!(
        report,
        ReloadReport::new(ReloadReply::applied(ReloadTier::ProcessRestart), 10_400)
            .fallback(ProcessFallback::NoOutcome { waited_ms: 10_000 })
    );
    for (fallback, spelled) in [
        (
            ProcessFallback::Unapplied {
                settings: vec![UnappliedSetting::Executors],
            },
            json!({ "kind": "unapplied", "settings": ["executors"] }),
        ),
        (
            ProcessFallback::RestartFailed {
                reason: RestartFailureKind::Launch {
                    message: "no window".to_owned(),
                },
            },
            json!({ "kind": "restart_failed", "reason": { "kind": "launch", "message": "no window" } }),
        ),
        (
            ProcessFallback::UnrecognizedOutcome,
            json!({ "kind": "unrecognized_outcome" }),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(&fallback).expect("a fallback serializes"),
            spelled
        );
        assert_eq!(
            serde_json::from_value::<ProcessFallback>(spelled).expect("a fallback reads"),
            fallback
        );
    }
    let applied = round_trips::<ReloadReport>(json!({
        "outcome": { "applied": { "tier": "reassemble" } },
        "elapsed_ms": 800
    }));
    assert_eq!(
        applied.fallback, None,
        "a build applied in its process names none"
    );
    let newer: ReloadReport = serde_json::from_value(json!({
        "outcome": { "applied": { "tier": "process_restart" } },
        "elapsed_ms": 3,
        "fallback": { "kind": "a_later_cause", "detail": 1 }
    }))
    .expect("a newer cause reads");
    assert_eq!(newer.fallback, Some(ProcessFallback::Unknown));
    assert_eq!(
        newer.outcome,
        ReloadReply::applied(ReloadTier::ProcessRestart)
    );
}

/// What the process did with a build is the `app.reloaded` event: it names the version and the outcome
/// by `kind`, no window, leaves out an empty list of settings a restart left unapplied, and reads
/// an outcome a newer schema added as `Unknown`, keeping the version.
#[test]
fn a_reload_event_names_its_version_and_outcome_and_reads_a_newer_outcome() {
    use flui_protocol::events::ReloadEvent;
    use flui_protocol::reload::{
        CodeVersion, ProcessOutcome, RestartFailureKind, UnappliedSetting, ViewsBehind,
    };

    let reassembled = round_trips::<Event>(json!({
        "event": "app.reloaded",
        "params": {
            "version": { "layout": 1, "revision": 2 },
            "outcome": { "kind": "reassembled" }
        }
    }));
    assert_eq!(
        reassembled,
        Event::AppReloaded(ReloadEvent::new(
            CodeVersion::try_new(1, 2).expect("1 and 2 are not zero"),
            ProcessOutcome::reassembled(ViewsBehind::new())
        ))
    );
    assert_eq!(reassembled.name(), EventName::AppReloaded);
    assert_eq!(
        serde_json::to_value(EventName::AppReloaded).expect("a kind serializes"),
        json!("app.reloaded")
    );
    for outcome in [
        json!({ "kind": "restarted" }),
        json!({ "kind": "restarted", "unapplied": ["executors"] }),
        json!({ "kind": "restart_failed", "reason": { "kind": "entry_panicked" } }),
        json!({ "kind": "restart_failed", "reason": { "kind": "no_application" } }),
        json!({ "kind": "restart_failed", "reason": { "kind": "compose_panicked" } }),
        json!({
            "kind": "restart_failed",
            "reason": { "kind": "launch", "message": "the window could not open" }
        }),
    ] {
        let _: ProcessOutcome = round_trips(outcome);
    }
    assert_eq!(
        round_trips::<ProcessOutcome>(json!({
            "kind": "restart_failed",
            "reason": { "kind": "launch", "message": "the window could not open" }
        })),
        ProcessOutcome::RestartFailed {
            reason: RestartFailureKind::Launch {
                message: "the window could not open".to_owned(),
            },
        }
    );
    let newer: Event = serde_json::from_value(json!({
        "event": "app.reloaded",
        "params": {
            "version": { "layout": 3, "revision": 9 },
            "outcome": { "kind": "a_later_outcome", "detail": 1 }
        }
    }))
    .expect("a newer outcome reads");
    assert_eq!(
        newer,
        Event::AppReloaded(ReloadEvent::new(
            CodeVersion::try_new(3, 9).expect("3 and 9 are not zero"),
            ProcessOutcome::Unknown
        ))
    );
    let newer: ProcessOutcome =
        serde_json::from_value(json!({ "kind": "restarted", "unapplied": ["a_later_setting"] }))
            .expect("a newer setting reads");
    assert_eq!(
        newer,
        ProcessOutcome::Restarted {
            unapplied: vec![UnappliedSetting::Unknown]
        }
    );
    let newer: ProcessOutcome = serde_json::from_value(
        json!({ "kind": "restart_failed", "reason": { "kind": "a_later_reason", "detail": 1 } }),
    )
    .expect("a newer reason reads");
    assert_eq!(
        newer,
        ProcessOutcome::RestartFailed {
            reason: RestartFailureKind::Unknown
        }
    );
    assert!(
        serde_json::from_value::<CodeVersion>(json!({ "layout": 0, "revision": 1 })).is_err(),
        "a version counts from 1"
    );
}

/// The view types a reassemble left behind ride on the app's outcome and on the run's report:
/// named in the order the app gave them, left out when there are none, counted past the bound,
/// and refused at decode past it before the name past it is read.
#[test]
fn the_views_a_reassemble_left_behind_are_named_up_to_their_bound() {
    use flui_protocol::reload::{
        MAX_VIEWS_BEHIND, ProcessOutcome, ReloadReply, ReloadReport, ViewsBehind,
    };

    let behind = ["Column<(Text,)>", "Row<(Text,)>"]
        .map(str::to_owned)
        .into_iter()
        .collect::<ViewsBehind>();
    assert_eq!(
        round_trips::<ProcessOutcome>(json!({
            "kind": "reassembled",
            "behind": { "named": ["Column<(Text,)>", "Row<(Text,)>"], "omitted": 0 }
        })),
        ProcessOutcome::reassembled(behind.clone())
    );
    assert_eq!(
        round_trips::<ReloadReport>(json!({
            "outcome": {
                "applied": {
                    "tier": "reassemble",
                    "behind": { "named": ["Column<(Text,)>", "Row<(Text,)>"], "omitted": 0 }
                }
            },
            "elapsed_ms": 2560
        })),
        ReloadReport::new(ReloadReply::reassembled(behind), 2560)
    );
    assert_eq!(
        serde_json::to_value(ReloadReply::reassembled(ViewsBehind::new())).expect("serializes"),
        json!({ "applied": { "tier": "reassemble" } }),
        "none behind is left out"
    );

    let past = (0..=MAX_VIEWS_BEHIND + 2)
        .map(|n| format!("View{n}"))
        .collect::<ViewsBehind>();
    assert_eq!(past.named().len(), MAX_VIEWS_BEHIND);
    assert_eq!(past.named()[0], "View0");
    assert_eq!(past.omitted(), 3);
    let at_bound = (0..MAX_VIEWS_BEHIND)
        .map(|n| format!("View{n}"))
        .collect::<Vec<String>>();
    let _: ProcessOutcome = round_trips(json!({
        "kind": "reassembled",
        "behind": { "named": at_bound, "omitted": 4 }
    }));
    // The value past the bound is not a name: it is refused for the count before it is decoded.
    let mut over = serde_json::to_value(at_bound).expect("names serialize");
    over.as_array_mut()
        .expect("an array")
        .push(json!({ "not": "a name" }));
    let refused = serde_json::from_value::<ProcessOutcome>(json!({
        "kind": "reassembled",
        "behind": { "named": over, "omitted": 0 }
    }))
    .expect_err("more than the bound is refused");
    assert!(
        refused.to_string().contains("more than 16 view types"),
        "{refused}"
    );
}

/// A reassemble's report names the bodies state the app keeps runs as they were, up to their
/// bound, leaves them out when there are none, and a reload at a higher tier names none.
#[test]
fn a_reassembles_kept_bodies_are_named_up_to_their_bound() {
    use flui_protocol::reload::{KeptBody, MAX_KEPT_BODIES, ReloadReply, ReloadReport, ReloadTier};

    let body = |n: usize| KeptBody::new("src/lib.rs".to_owned(), format!("helper{n}"));
    assert_eq!(
        round_trips::<ReloadReport>(json!({
            "outcome": {
                "applied": {
                    "tier": "reassemble",
                    "kept": [{ "file": "src/lib.rs", "body": "helper0" }]
                }
            },
            "elapsed_ms": 900
        })),
        ReloadReport::new(
            ReloadReply::applied(ReloadTier::Reassemble).kept([body(0)]),
            900
        )
    );
    let named =
        ReloadReply::applied(ReloadTier::Reassemble).kept((0..MAX_KEPT_BODIES + 3).map(body));
    let ReloadReply::Applied { kept, .. } = &named else {
        panic!("a reassemble stays applied: {named:?}");
    };
    assert_eq!(kept.len(), MAX_KEPT_BODIES);
    assert_eq!(
        ReloadReply::applied(ReloadTier::Reassemble)
            .kept([body(0)])
            .kept([body(1)]),
        ReloadReply::applied(ReloadTier::Reassemble).kept([body(1)]),
        "the bodies named last replace the earlier ones"
    );
    assert_eq!(
        ReloadReply::applied(ReloadTier::Restart).kept([body(0)]),
        ReloadReply::applied(ReloadTier::Restart),
        "a restart applies every body"
    );
    assert_eq!(
        serde_json::to_value(ReloadReply::applied(ReloadTier::Reassemble).kept([]))
            .expect("serializes"),
        json!({ "applied": { "tier": "reassemble" } })
    );
    let mut over = serde_json::to_value((0..MAX_KEPT_BODIES).map(body).collect::<Vec<KeptBody>>())
        .expect("bodies serialize");
    over.as_array_mut()
        .expect("an array")
        .push(json!("not a body"));
    let refused = serde_json::from_value::<ReloadReply>(json!({
        "applied": { "tier": "reassemble", "kept": over }
    }))
    .expect_err("more than the bound is refused");
    assert!(
        refused.to_string().contains("more than 16 kept bodies"),
        "{refused}"
    );
}

/// An event serializes with the tag its `EventName` names, for each variant a JSON line builds
/// without a payload of its own (`every_event_name_has_a_variant_tagged_with_it` holds the
/// names of the rest).
#[test]
fn an_event_is_tagged_with_the_name_it_reports() {
    for line in [
        json!({"event": "window.frame", "params": {"window": "w3", "frame": 1, "presented": true}}),
        json!({"event": "window.opened", "params": {"window": "w4"}}),
        json!({"event": "window.closed", "params": {"window": "w4"}}),
        json!({"event": "window.snapshot_changed", "params": {"window": "w3", "revision": 9}}),
        json!({"event": "events.gap", "params": {"missed": 2}}),
        json!({
            "event": "app.reloaded",
            "params": {
                "version": {"layout": 1, "revision": 2},
                "outcome": {"kind": "reassembled"},
            },
        }),
    ] {
        let event: Event = round_trips(line.clone());
        assert_eq!(
            serde_json::to_value(event.name()).ok().as_ref(),
            line.get("event"),
            "{line}"
        );
    }
}

/// An event filter names its event `event`: the `kind` of an older client is refused, never
/// read as the event.
#[test]
fn an_event_filter_that_spells_its_event_kind_is_refused() {
    use flui_protocol::events::{EventFilter, SubscribeParams};

    round_trips::<EventFilter>(json!({"event": "window.frame", "window": "w3"}));
    assert!(serde_json::from_value::<EventFilter>(json!({"kind": "window.frame"})).is_err());
    assert!(
        serde_json::from_value::<SubscribeParams>(json!({"events": [{"kind": "frame"}]})).is_err()
    );
}

/// The count of matches a locator left out is `omitted`. A `truncated` flag from an app of an
/// older protocol is an unknown field: it is ignored, and no `omitted` is made of it, since a
/// wire of another version is refused when the session begins (ADR-0403 §1).
#[test]
fn matches_read_no_truncated_flag_as_omitted() {
    let old: Matches = serde_json::from_value(json!({"matches": [], "truncated": true}))
        .expect("an unknown field is skipped");
    assert_eq!(old.omitted, 0);
    assert_eq!(
        serde_json::to_value(&old).ok(),
        Some(json!({"matches": []})),
        "the flag is not written back"
    );
    let now: Matches = round_trips(json!({"matches": [], "omitted": 3}));
    assert_eq!(now.omitted, 3);
}

/// A kind of work a newer app writes reads as unknown, and the rest of the entry as it is.
#[test]
fn an_entry_of_work_reads_a_newer_kind_as_unknown() {
    use flui_protocol::timeline::{WorkEntry, WorkKind};

    let entry: WorkEntry = serde_json::from_value(json!({
        "seq": 1,
        "segment": 1,
        "last": true,
        "began_us": [10, 20],
        "spent_us": [5.0, 0.5],
        "kind": ["a_later_kind", "scene"],
        "depth": [0, 0],
        "subject": [1, 2],
    }))
    .expect("an entry of a newer app reads");
    assert_eq!(entry.kind, [WorkKind::Unknown, WorkKind::Scene]);
    assert_eq!(entry.began_us, [10, 20]);
}
