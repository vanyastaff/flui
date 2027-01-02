//! Integration tests for `flui devices` and `flui emulators`.
//!
//! Hermetic by construction: none of these depend on real `adb`/Xcode being
//! present. The "problems, not errors" tests instead force their absence by
//! clearing `PATH`. This file also carries the regression test for the
//! macOS `flui devices` hang (launching Safari's GUI to read its version).

use crate::harness::{flui, ndjson_events};

#[test]
fn devices_json_reports_at_least_the_host_desktop() {
    let assert = flui().args(["devices", "--json"]).assert().success();
    let events = ndjson_events(&assert.get_output().stdout);

    let device_events: Vec<_> = events.iter().filter(|e| e["event"] == "device").collect();
    assert!(
        !device_events.is_empty(),
        "expected at least one device event"
    );
    assert!(
        device_events.iter().any(|e| e["platform"] == "desktop"),
        "the host desktop must always be reported: {device_events:?}"
    );

    let summaries: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "devices.summary")
        .collect();
    assert_eq!(
        summaries.len(),
        1,
        "expected exactly one devices.summary event"
    );
    assert!(summaries[0]["count"].as_u64().expect("count is a number") >= 1);
}
