//! The trail of the application's code (`app.trail`, `ActOutcome::trail`; ADR-0496): its lines on
//! the wire, and when it says that nobody took an input.

#![cfg(feature = "serde")]

use flui_protocol::act::ActOutcome;
use flui_protocol::trail::{MarksUnseen, Trail, TrailEntry, TrailEntryId, TrailKind, TrailParams};
use serde_json::{Value, json};

fn read<T: serde::de::DeserializeOwned>(line: Value) -> T {
    serde_json::from_value(line).expect("reads")
}

#[test]
fn an_acts_answer_carries_the_entries_and_says_what_it_left_out() {
    let wire = json!({
        "via": "synthetic",
        "effect": { "kind": "ran" },
        "trail": {
            "entries": [
                { "id": "t4", "kind": "handler", "window": "w1",
                  "at": { "file": "src/lib.rs", "line": 46, "column": 26 },
                  "name": "app::Counter::build::{{closure}}" },
                { "id": "t5", "kind": "write", "times": 2, "readers": 1 },
                { "id": "t6", "kind": "key", "taken": false },
                { "id": "t7", "kind": "mark", "text": "count = 4" }
            ],
            "since": "t3", "dropped": 1, "omitted": 2, "framework": 3,
            "input_waits": true, "marks_unseen": "no_layer"
        }
    });
    let outcome: ActOutcome = read(wire.clone());
    assert_eq!(serde_json::to_value(&outcome).expect("json"), wire);
    let trail = outcome.trail.expect("a trail");
    let times: Vec<u64> = trail.entries.iter().map(|entry| entry.times).collect();
    assert_eq!(times, [1, 2, 1, 1], "one that says no count ran once");
    assert_eq!(trail.marks_unseen, Some(MarksUnseen::NoLayer));

    // An empty trail is said: it is the answer that nothing of the application ran.
    assert_eq!(
        serde_json::to_value(Trail::default()).expect("json"),
        json!({ "entries": [] })
    );
    let newer: Trail = read(json!({ "entries": [{ "id": "t1", "kind": "later" }] }));
    assert_eq!(newer.entries[0].kind, TrailKind::Unknown);
    assert_eq!(read::<TrailParams>(json!({})), TrailParams::new());
}

#[test]
fn an_input_is_unhandled_only_when_the_trail_shows_all_of_it_and_nobody_took_it() {
    let with = |kind, taken| {
        let mut entry = TrailEntry::new(TrailEntryId::from_u64(1).expect("not zero"), kind);
        entry.taken = taken;
        Trail::new(vec![entry])
    };
    assert!(Trail::default().is_unhandled());
    assert!(with(TrailKind::Key, Some(false)).is_unhandled());
    assert!(with(TrailKind::Build, None).is_unhandled());
    assert!(!with(TrailKind::Key, Some(true)).is_unhandled());
    assert!(!with(TrailKind::Handler, None).is_unhandled());
    for unsure in [
        json!({ "entries": [], "dropped": 1 }),
        json!({ "entries": [], "omitted": 1 }),
        json!({ "entries": [], "input_waits": true }),
    ] {
        assert!(!read::<Trail>(unsure.clone()).is_unhandled(), "{unsure}");
    }
}
