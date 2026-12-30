//! What a trace says a command was, in words.

use std::path::Path;

use flui_driver::trace::{Trace, TraceOptions};
use flui_driver::{Driver, Locator, Role, TapParams, method};
use serde_json::{Value, json};

use crate::trace::{counter, record, trace_dir};
use crate::waits::holds;
use flui_driver::protocol::wait::Condition;

/// The commands of a trace whose window is `w1`, each of a method, parameters and the locators beside
/// them, in words.
fn words(commands: &[(&str, Value, Value)]) -> Vec<String> {
    let root = tempfile::tempdir().expect("a temporary directory");
    let trace = written(root.path(), commands);
    let steps = trace.steps();
    steps
        .iter()
        .map(|step| trace.in_words(step.command))
        .collect()
}

fn written(dir: &Path, commands: &[(&str, Value, Value)]) -> Trace {
    let window = json!({ "id": "w1", "width": 80.0, "height": 60.0, "scale": 1.0 });
    let header = json!({
        "flui_trace": 2, "protocol": "0.1", "isolation": "in_process", "started_unix_ms": 0,
        "target": { "kind": "headless", "os": "any" }, "window": window,
        "fidelity": { "positions": "exact" }, "privacy": "keep_text",
    });
    let mut text = format!("{header}\n");
    for (seq, (method, params, locators)) in (1..).zip(commands) {
        let row = json!({ "command": {
            "seq": seq, "t_ms": 0, "method": method, "params": params, "locators": locators,
        } });
        text = format!("{text}{row}\n");
    }
    std::fs::write(dir.join("trace.jsonl"), text).expect("the rows");
    Trace::open(dir).expect("it reads")
}

fn exactly(text: &str) -> Value {
    json!({ "match": "exact", "text": text })
}

#[test]
fn a_command_reads_as_what_it_did_and_to_which_element() {
    let buy = json!({ "role": "button", "name": exactly("Buy") });
    let buy_in = |window: &str| {
        let mut buy = buy.clone();
        buy["window"] = json!(window);
        json!({ "locator": buy })
    };
    let none = || json!({});
    let table = [
        (("window.list", none(), none()), "window.list"),
        (
            (
                "element.tap",
                json!({ "target": buy_in("w1"), "count": 2 }),
                none(),
            ),
            r#"element.tap button "Buy", count: 2"#,
        ),
        // Another window than the trace's is told, and what is not given is not.
        (
            (
                "element.tap",
                json!({ "target": buy_in("w2"), "via": {}, "at": null }),
                none(),
            ),
            r#"element.tap button "Buy" in w2"#,
        ),
        (
            (
                "element.tap",
                json!({ "target": { "element": "w1/e4" } }),
                json!({ "/target": buy }),
            ),
            r#"element.tap button "Buy" (e4)"#,
        ),
        (
            (
                "element.tap",
                json!({ "target": { "element": "w2/e4" } }),
                none(),
            ),
            "element.tap w2/e4",
        ),
        (
            (
                "element.tap",
                json!({ "target": { "point": { "window": "w1", "at": { "x": 3.0, "y": 4.5 } } } }),
                none(),
            ),
            "element.tap 3, 4.5 in w1",
        ),
        (
            (
                "element.drag_to",
                json!({ "target": buy_in("w1"), "to": { "element": "w1/e9" } }),
                json!({ "/to": { "role": "list", "name": exactly("Cart") } }),
            ),
            r#"element.drag_to button "Buy", to: list "Cart" (e9)"#,
        ),
        (
            ("element.locator", json!({ "element": "w1/e4" }), none()),
            "element.locator e4",
        ),
        (
            (
                "element.locate",
                json!({ "locator": { "window": "w1", "within": { "window": "w1", "role": "list" } } }),
                none(),
            ),
            "element.locate element in list",
        ),
        (
            (
                "wait.until",
                json!({
                    "window": "w1", "timeout_ms": 50,
                    "condition": { "any": [
                        { "gone": { "window": "w1", "role": "dialog" } },
                        { "all": ["settled", { "matches": {
                            "locator": { "window": "w1", "role": "list" }, "expect": { "count": 2 },
                        } }] },
                    ] },
                }),
                none(),
            ),
            "wait.until dialog is gone or (the app is settled and list matches 2 elements), \
             timeout_ms: 50",
        ),
        // A form this version does not know, and what an application may write, stay as they came.
        (
            (
                "app.later",
                json!({ "target": { "gaze": 1 }, "note": "a\u{1b}\n" }),
                none(),
            ),
            r#"app.later {"gaze":1}, note: "a\u001b\n""#,
        ),
        (
            ("window.close", json!({ "window": "w2" }), none()),
            "window.close window: w2",
        ),
    ];
    let (commands, expected): (Vec<_>, Vec<_>) = table.into_iter().unzip();
    assert_eq!(words(&commands), expected);
}

/// The words are of what a run wrote, not only of rows written by hand.
#[test]
fn the_steps_of_a_run_read_as_what_the_test_did() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "words");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut counter(), &dir, options, |driver: &mut Driver| {
        let mut window = driver.main_window()?;
        let increment = Locator::role(Role::Button).name("Increment");
        window.act::<method::ElementTap>(TapParams::new(increment))?;
        holds(driver, Condition::Appears(Locator::named("Count: 1")))
    });
    let steps = trace.steps();
    let steps = steps
        .iter()
        .filter(|step| step.command.method != "window.list");
    let told: Vec<_> = steps.map(|step| trace.in_words(step.command)).collect();
    assert_eq!(
        told,
        [
            r#"element.tap button "Increment""#,
            r#"wait.until element "Count: 1" appears, timeout_ms: 5000"#,
        ]
    );
}
