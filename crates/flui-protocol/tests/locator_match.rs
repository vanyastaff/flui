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
