//! `flui check`: what it refuses before it builds anything, and, on a machine with a desktop, what it
//! says of a counter that fails, builds slowly and has a button too small to hit.

use std::path::Path;
use std::process::Output;

use serde_json::Value;
use tempfile::TempDir;

use super::cli_live_agent::{CounterTarget, counter_project, flui, on_the_desktop};

/// `flui check` of `project`, built into `target_dir`.
fn check(project: &Path, target_dir: &Path, args: &[&str]) -> Output {
    flui()
        .current_dir(project)
        .env("CARGO_TARGET_DIR", target_dir)
        .arg("check")
        .args(args)
        .output()
        .expect("run flui")
}

/// What cannot be asked for is said at once, and a directory with no project is named as one.
#[test]
fn what_cannot_be_checked_is_refused_before_the_build() {
    let dir = TempDir::new().expect("a directory");
    let rows: [(&[&str], &str); 4] = [
        (&["--min-score", "101"], "101 is not in 0..=100"),
        (&["--for", "soon"], "expected a time above zero"),
        (&["--example", "shop", "--package", "shop"], "--package"),
        (&["--steps", "many"], "invalid digit"),
    ];
    for (args, why) in rows {
        let refused = check(dir.path(), dir.path(), args);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(why), "{args:?}: {said}");
    }
    let file = dir.path().join("none.json");
    let file = file.to_str().expect("a path in words");
    for args in [["--against", file], ["--save", "no/such/check.json"]] {
        let refused = check(dir.path(), dir.path(), &args);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(1), "{args:?}: {said}");
        assert!(said.contains(args[1]), "{args:?}: {said}");
    }
    let nothing = check(dir.path(), dir.path(), &[]);
    let said = String::from_utf8_lossy(&nothing.stderr);
    assert_ne!(nothing.status.code(), Some(0), "{said}");
    assert!(said.contains("not a FLUI project"), "{said}");
}

/// A counter that panics once it counts to three, and whose every build takes 80 ms, is checked. The
/// report names the presses that break it, the step whose frame ran late with the view that took the
/// time, and the button under the smallest target, and scores each: half the failures part for one
/// failure, under half the speed part, the screen part less its defect.
#[test]
fn a_check_names_the_failure_the_slow_step_and_the_defect() {
    const TEST: &str = "a_check_names_the_failure_the_slow_step_and_the_defect";
    if !on_the_desktop(TEST) {
        return;
    }
    let target = CounterTarget::hold();
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_checked");
    let lib = project.join("src/lib.rs");
    let counter = std::fs::read_to_string(&lib).expect("read the counter's library");
    let failing = counter.replacen(
        "count.update(ctx, |n| *n += 1)",
        "count.update(ctx, |n| { *n += 1; assert!(*n < 3, \"three is too many\") })",
        1,
    );
    let slow = failing.replacen(
        "let count = self.count;",
        "let count = self.count;\n        \
         std::thread::sleep(std::time::Duration::from_millis(80));",
        1,
    );
    assert_ne!(failing, counter, "the counter counts");
    assert_ne!(slow, failing, "the counter's build reads its count");
    std::fs::write(&lib, slow).expect("save the counter");

    let kept = workdir.path().join("check.json");
    let kept = kept.to_str().expect("a path in words");
    let args = ["--json", "--for", "20s", "--save", kept];
    let checked = check(&project, target.dir(), &args);
    let said = String::from_utf8_lossy(&checked.stderr);
    assert_eq!(checked.status.code(), Some(1), "{said}");
    let report = String::from_utf8_lossy(&checked.stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("each line is an event"))
        .find(|event| event["event"] == "check.report")
        .unwrap_or_else(|| panic!("no check.report: {said}"));

    let score = &report["score"];
    assert_eq!(score["verdict"], "failing", "{score}");
    assert_eq!(score["failures"]["earned"], 20, "{score}");
    assert_eq!(score["speed"]["of"], 30, "{score}");
    let speed = score["speed"]["earned"].as_u64().expect("the speed part");
    assert!(speed < 15, "{score}");
    let total = score["total"].as_u64().expect("the score");
    assert!(total < 70, "{score}");

    let steps = &report["exploration"]["found"][0]["steps"];
    // A double tap presses twice.
    assert!(
        (2..=3).contains(&steps.as_array().map_or(0, Vec::len)),
        "{report}"
    );

    let slow = &report["slow_steps"][0];
    let action = slow["action"].as_str().expect("the step's action");
    assert!(action.contains("Increment"), "{slow}");
    assert_eq!(slow["costliest_view"]["view"], "CounterView", "{slow}");
    let late = slow["late_ms"].as_f64().expect("the late time");
    assert!(late > 50.0, "{slow}");

    assert_eq!(score["screen"]["of"], 30, "{score}");
    let audits = report["audits"]["answered"].as_u64().expect("the audits");
    assert!(audits > 0, "{report}");

    let mut rules = report["defects"]
        .as_array()
        .expect("the defects")
        .iter()
        .filter_map(|defect| defect["rule"].as_str());
    assert!(rules.any(|rule| rule == "target_size"), "{report}");
    let repeat = report["repeat"].as_str().expect("the command");
    assert_eq!(repeat, "flui check --seed 0 --steps 200 --for 20s");

    // Held against itself, the app has nothing new: the failure it had fails no check.
    let again = check(&project, target.dir(), &["--for", "20s", "--against", kept]);
    let said = String::from_utf8_lossy(&again.stderr);
    let told = String::from_utf8_lossy(&again.stdout);
    assert_eq!(again.status.code(), Some(0), "{told}\n{said}");
    assert!(told.contains("SINCE THE EARLIER CHECK"), "{told}");
    assert!(
        told.contains("no new failure and no new kind of defect"),
        "{told}"
    );

    // Held against a report without that failure, it is new.
    let mut clean: Value = std::fs::read_to_string(kept)
        .map(|report| serde_json::from_str(&report).expect("the report"))
        .expect("the kept report");
    clean["exploration"]["found"] = Value::Array(Vec::new());
    std::fs::write(kept, clean.to_string()).expect("the report of a clean app");
    let worse = check(&project, target.dir(), &["--for", "20s", "--against", kept]);
    let told = String::from_utf8_lossy(&worse.stdout);
    assert_eq!(worse.status.code(), Some(1), "{told}");
    assert!(told.contains("  new failure: "), "{told}");
}

/// What the button of an application keeps each time it is pressed is told with the way there and back and its
/// size, by the count the check builds in. An application with an allocator of its own is built without it, and
/// the report says that nobody counts.
#[test]
fn a_check_tells_what_stays_in_memory() {
    const TEST: &str = "a_check_tells_what_stays_in_memory";
    if !on_the_desktop(TEST) {
        return;
    }
    let target = CounterTarget::hold();
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_leaking");
    let lib = project.join("src/lib.rs");
    let counter = std::fs::read_to_string(&lib).expect("read the counter's library");
    let leaking = counter.replacen(
        "count.update(ctx, |n| *n += 1)",
        "count.update(ctx, |n| { *n ^= 1; std::mem::forget(vec![1_u8; 20_000]) })",
        1,
    );
    assert_ne!(leaking, counter, "the counter counts");
    let memory = |app: String| {
        std::fs::write(&lib, app).expect("save the counter");
        let checked = check(&project, target.dir(), &["--json", "--for", "15s"]);
        let said = String::from_utf8_lossy(&checked.stderr);
        let report = String::from_utf8_lossy(&checked.stdout)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("each line is an event"))
            .find(|event| event["event"] == "check.report")
            .unwrap_or_else(|| panic!("no check.report: {said}"));
        (
            report["score"]["memory"].clone(),
            report["exploration"]["repeated"].clone(),
        )
    };

    let (part, repeated) = memory(leaking.clone());
    assert_eq!(
        (&part["earned"], &part["of"]),
        (&10.into(), &20.into()),
        "{part}"
    );
    let grown = repeated
        .as_array()
        .expect("the ways gone again")
        .iter()
        .find_map(|way| way["growth"]["bytes_per_round"].as_u64())
        .unwrap_or_else(|| panic!("one keeps something: {repeated}"));
    // A round presses it twice.
    assert!((40_000..50_000).contains(&grown), "{repeated}");

    let own = "\n#[global_allocator]\nstatic HEAP: std::alloc::System = std::alloc::System;\n";
    let (part, repeated) = memory(leaking + own);
    assert_eq!(part["of"], 0, "{part}");
    let says = part["says"].as_str().expect("why");
    assert!(says.contains("`heap-count` feature"), "{part}");
    assert!(repeated.is_null(), "{repeated}");
}
