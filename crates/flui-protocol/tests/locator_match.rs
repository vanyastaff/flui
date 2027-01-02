//! Which criteria of a locator an element meets by itself, whoever asks: the app that resolves it, and a
//! tool that has the element from a tree.

use flui_protocol::locator::Locator;
use flui_protocol::tree::Node;
use serde_json::json;

fn node() -> Node {
    serde_json::from_value(json!({
        "id": "e4",
        "role": "check_box",
        "native_role": "CheckBox",
        "name": "Keep me signed in",
        "description": "On this computer",
        "value": "on",
        "identifier": "keep",
        "disabled": true,
        "checked": true,
        "expanded": false,
        "selected": true,
        "actions": [],
    }))
    .expect("a node")
}

fn locator(asked: serde_json::Value) -> Locator {
    serde_json::from_value(asked).expect("a locator")
}

/// Every criterion counts: with each alone met and not met, and one that is not met among others that are.
#[test]
fn an_element_is_described_by_every_criterion_it_meets() {
    let rows = [
        (json!({ "role": "check_box" }), true),
        (json!({ "role": "button" }), false),
        (json!({ "identifier": "keep" }), true),
        (json!({ "identifier": "kee" }), false),
        (
            json!({ "name": { "match": "contains", "text": "signed" } }),
            true,
        ),
        (
            json!({ "name": { "match": "exact", "text": "signed" } }),
            false,
        ),
        (
            json!({ "description": { "match": "exact", "text": "On this computer" } }),
            true,
        ),
        (
            json!({ "description": { "match": "exact", "text": "Keep me signed in" } }),
            false,
        ),
        (json!({ "value": { "match": "exact", "text": "on" } }), true),
        (
            json!({ "value": { "match": "exact", "text": "off" } }),
            false,
        ),
        (json!({ "state": { "disabled": true } }), true),
        (json!({ "state": { "disabled": false } }), false),
        (json!({ "state": { "focused": false } }), true),
        (json!({ "state": { "focused": true } }), false),
        (json!({ "state": { "checked": true } }), true),
        (json!({ "state": { "checked": false } }), false),
        (json!({ "state": { "expanded": false } }), true),
        (json!({ "state": { "expanded": true } }), false),
        (json!({ "state": { "selected": true } }), true),
        (json!({ "state": { "selected": false } }), false),
        (json!({ "role": "check_box", "identifier": "keep" }), true),
        (json!({ "role": "check_box", "identifier": "other" }), false),
    ];
    let node = node();
    for (asked, is_met) in rows {
        let said = asked.to_string();
        assert_eq!(locator(asked).describes(&node), is_met, "{said}");
    }
}

/// An element that has not said whether it is checked, expanded or selected is neither.
#[test]
fn a_state_an_element_does_not_say_is_met_by_neither() {
    let mut node = node();
    (node.checked, node.expanded, node.selected) = (None, None, None);
    for asked in [
        json!({ "state": { "checked": false } }),
        json!({ "state": { "expanded": false } }),
        json!({ "state": { "selected": false } }),
    ] {
        let said = asked.to_string();
        assert!(!locator(asked).describes(&node), "{said}");
    }
}

/// What asks where an element stands among others is not answered by the element alone.
#[test]
fn a_locator_that_asks_of_other_elements_says_so() {
    let rows = [
        (
            json!({ "role": "button", "name": { "match": "exact", "text": "Save" } }),
            true,
        ),
        (json!({ "state": { "focused": true } }), true),
        (json!({ "role": "button", "window": "w1" }), false),
        (json!({ "root": true }), false),
        (
            json!({ "role": "button", "within": { "role": "dialog" } }),
            false,
        ),
        (json!({ "role": "row", "has": { "role": "button" } }), false),
        (json!({ "role": "button", "pick": "first" }), false),
    ];
    for (asked, is_alone) in rows {
        let said = asked.to_string();
        assert_eq!(locator(asked).asks_of_one_element(), is_alone, "{said}");
    }
}

/// A misspelled field in a client filter or request parameter fails deserialization instead of
/// dropping the criterion and acting on an unnarrowed match; server replies (`Node`) keep
/// ignoring unknown fields from newer schemas.
///
/// Red-check: drop `deny_unknown_fields` on `Locator`, and `"label": "Cancel"` silently parses
/// as an unnarrowed button locator.
/// ```diff
/// src/locator.rs
///  #[derive(Debug, Clone, PartialEq, Eq, Default)]
///  #[cfg_attr(
///      feature = "serde",
///      derive(serde::Serialize, serde::Deserialize),
/// -    serde(deny_unknown_fields)
///  )]
///  #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
///  #[non_exhaustive]
///  pub struct Locator {
/// ```
#[test]
fn a_misspelled_criterion_in_a_locator_or_request_is_refused_while_replies_stay_open() {
    use flui_protocol::act::ActParams;
    use flui_protocol::events::EventFilter;
    use flui_protocol::locator::{LocateParams, StateFilter, TextMatch};
    use flui_protocol::tree::ReadQuery;
    use flui_protocol::wait::WaitParams;

    for bad_locator in [
        json!({ "role": "button", "label": "Cancel", "pick": "first" }),
        json!({ "role": "button", "id": "save" }),
        json!({ "state": { "focus": true } }),
        json!({ "name": { "match": "exact", "text": "Save", "case_insensitive": true } }),
    ] {
        assert!(
            serde_json::from_value::<Locator>(bad_locator.clone()).is_err(),
            "unexpectedly accepted {bad_locator}"
        );
    }

    assert!(serde_json::from_value::<StateFilter>(json!({ "focus": true })).is_err());
    assert!(
        serde_json::from_value::<TextMatch>(
            json!({ "match": "contains", "text": "ok", "ignoreCase": true })
        )
        .is_err()
    );
    assert!(serde_json::from_value::<LocateParams>(json!({ "locator": {}, "limit": 5 })).is_err());
    assert!(serde_json::from_value::<ReadQuery>(json!({ "depth": 2 })).is_err());
    assert!(
        serde_json::from_value::<WaitParams>(
            json!({ "window": "w1", "condition": "settled", "timeout": 1000 })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<EventFilter>(
            json!({ "event": "window.frame", "window_id": "w1" })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ActParams>(
            json!({ "target": { "element": "w1/e1" }, "action": "click", "args": {} })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::act::ActionabilityParams>(
            json!({ "element": "w1/e1", "at": { "x": 1.0, "y": 2.0 } })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::events::AnnouncementsParams>(
            json!({ "window": "w1", "after": 5 })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::log::LogParams>(
            json!({ "window": "w1", "after": 5 })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::trail::TrailParams>(json!({ "window_id": "w1" }))
            .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::wait::FramesParams>(
            json!({ "window": "w1", "frames": 3, "timeout": 100 })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::wait::Condition>(json!({
            "matches": {
                "locator": { "role": "button" },
                "expect": "visible",
                "extra": true
            }
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::input::TapParams>(json!({
            "target": { "element": "w1/e1" },
            "duration": 2000
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<flui_protocol::input::PressKeysParams>(json!({
            "keys": ["Enter"],
            "window_id": "w1"
        }))
        .is_err()
    );

    // Server replies stay forward-compatible with newer schemas, including `DerivedLocator`
    // (`element.locator`), whose embedded `Locator`, `StateFilter`, and `TextMatch` ignore
    // unknown fields added by a newer application.
    let future_node = json!({
        "id": "e4",
        "role": "button",
        "native_role": "Button",
        "name": "Save",
        "actions": [],
        "future_schema_field": true
    });
    assert!(serde_json::from_value::<Node>(future_node).is_ok());

    let future_derived = json!({
        "locator": {
            "role": "button",
            "name": { "match": "exact", "text": "Save", "future_match_flag": true },
            "state": { "focused": true, "future_state": true },
            "within": { "role": "dialog", "future_within_criterion": "modal" },
            "future_locator_criterion": 7
        },
        "revision": 12,
        "future_reply_field": "ignored"
    });
    let parsed: flui_protocol::locator::DerivedLocator =
        serde_json::from_value(future_derived).expect("DerivedLocator ignores newer server fields");
    assert_eq!(parsed.locator.name.as_ref().unwrap().needle(), "Save");
    assert_eq!(parsed.locator.state.focused, Some(true));
}

/// Case-insensitive `TextMatch` covers ASCII fast paths and full Unicode case folding (`ß` / `SS`,
/// final Greek `ς` / `σ`, empty needles, and overlong needles) across `Exact`, `Prefix`, and
/// `Contains`.
#[test]
fn case_insensitive_text_match_handles_ascii_and_unicode_folding() {
    use flui_protocol::locator::TextMatch;

    // ASCII exact, prefix, contains, empty needle, and needle longer than text.
    assert!(
        TextMatch::exact("save changes")
            .ignoring_case()
            .matches("Save Changes")
    );
    assert!(
        !TextMatch::exact("save changes")
            .ignoring_case()
            .matches("Save Change")
    );
    assert!(
        TextMatch::prefix("save")
            .ignoring_case()
            .matches("Save Changes")
    );
    assert!(
        !TextMatch::prefix("save changes")
            .ignoring_case()
            .matches("Save")
    );
    assert!(
        TextMatch::contains("CHAN")
            .ignoring_case()
            .matches("Save Changes")
    );
    assert!(
        !TextMatch::contains("save changes")
            .ignoring_case()
            .matches("Save")
    );
    assert!(TextMatch::contains("").ignoring_case().matches("Save"));
    assert!(TextMatch::prefix("").ignoring_case().matches("Save"));
    assert!(TextMatch::exact("").ignoring_case().matches(""));

    // Unicode full case folding: German sharp s (`ß` <-> `SS`) and final Greek sigma (`ς` <-> `σ`).
    assert!(
        TextMatch::exact("STRASSE")
            .ignoring_case()
            .matches("Straße")
    );
    assert!(
        TextMatch::exact("straße")
            .ignoring_case()
            .matches("STRASSE")
    );
    assert!(
        TextMatch::prefix("straß")
            .ignoring_case()
            .matches("STRASSENBAHN")
    );
    assert!(TextMatch::prefix("s").ignoring_case().matches("ß"));
    assert!(
        TextMatch::contains("ASSE")
            .ignoring_case()
            .matches("Hauptstraße 7")
    );
    assert!(
        TextMatch::exact("ὈΔΥΣΣΕΎΣ")
            .ignoring_case()
            .matches("ὀδυσσεύς")
    );
    assert!(
        TextMatch::prefix("ὀδυσσεύσ")
            .ignoring_case()
            .matches("Ὀδυσσεύς")
    );
}
