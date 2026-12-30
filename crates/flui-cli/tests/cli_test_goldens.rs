//! `flui test` asks the tests that hold goldens what its flags say, and tells what became of the
//! pictures. The tests here answer as `flui_painting::pixels::GoldenRun` does, whose own tests are
//! beside it.

use std::path::Path;

use flui_foundation::testing::references::{Candidate, PENDING, ReferenceRun};
use serde_json::json;

use super::cli_test_processes::{flui, package, run, run_with};

/// A test that holds two frames: `new.png`, which has no picture, and one `kept.png` of its own.
const HOLDS: &str = r#"
use std::io::Write as _;

fn log(outcome: &str, name: &str) {
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(std::env::var_os("FLUI_GOLDENS_LOG").expect("a log"))
        .expect("the log is there");
    let picture: std::path::PathBuf =
        [env!("CARGO_MANIFEST_DIR"), "tests", "goldens", &format!("{name}.png")].iter().collect();
    writeln!(log, "{outcome}\t{}", picture.display()).expect("a line");
}

#[test]
fn holds() {
    assert_eq!(std::env::var("LP_NUM_THREADS").as_deref(), Ok("1"));
    let policy = std::env::var("FLUI_GOLDENS");
    let blesses = policy.as_deref() == Ok("blessed");
    // The run that blesses is started with a width of its own.
    let width = std::env::var("LP_NATIVE_VECTOR_WIDTH");
    assert_eq!(width.as_deref(), Ok(if blesses { "128" } else { "256" }));
    let requires = policy.as_deref() == Ok("required");
    log(if blesses { "unchanged" } else { "matches" }, "kept");
    log(if blesses { "blessed" } else { "unverified" }, "new");
    assert!(!requires, "a frame that is not verified");
}
"#;

fn picture(name: &str) -> String {
    let picture = Path::new("tests").join("goldens").join(name);
    picture.display().to_string()
}

#[test]
fn a_run_takes_verifies_or_goes_past_its_goldens() {
    let app = package(&[("tests/holds.rs", HOLDS)]);

    let plain = run(app.path(), &[]);
    assert_eq!(plain.code, Some(0), "{plain:#?}");
    let told = plain.only("test.goldens");
    assert_eq!(told["matching"], 1);
    assert_eq!(told["unverified"], json!([picture("new.png")]));

    let required = run(app.path(), &["--goldens"]);
    assert_eq!(required.only("test.goldens")["blessed"], json!([]));
    assert_eq!(required.cases(), [("holds", "failed")]);
    assert_ne!(required.code, Some(0));

    let blessed = run_with(
        app.path(),
        &["--bless"],
        &[("LP_NATIVE_VECTOR_WIDTH", "128")],
    );
    assert_eq!(blessed.code, Some(0), "{blessed:#?}");
    let told = blessed.only("test.goldens");
    assert_eq!(told["blessed"], json!([picture("new.png")]));
    assert_eq!(
        (&told["matching"], &told["differing"]),
        (&json!(1), &json!([]))
    );

    // Of this run alone, and gone with it.
    let left = std::fs::read_dir(app.path().join("target")).expect("cargo's directory");
    let mut left = left.map(|entry| entry.expect("an entry").file_name());
    assert!(!left.any(|name| name.to_string_lossy().starts_with("goldens-")));
}

#[test]
fn a_run_that_was_to_take_goldens_says_that_no_test_holds_one() {
    let app = package(&[("tests/holds.rs", "#[test]\nfn holds_none() {}\n")]);
    let blessed = run(app.path(), &["--bless"]);
    assert_eq!(blessed.code, Some(0));
    assert_eq!(
        blessed.events("test.goldens"),
        [] as [&serde_json::Value; 0]
    );
    let warned = format!("{blessed:?}");
    assert!(warned.contains("No test held a golden"), "{warned}");
    assert!(!format!("{:?}", run(app.path(), &[])).contains("No test held a golden"));
}

/// The store a run of `app` names to its tests.
fn store(app: &Path) -> std::path::PathBuf {
    app.join("target").join("flui-pending")
}

/// Has a test of another run hold a layout against the file `name` of `app`, which reads `old`.
fn leave(app: &Path, name: &str) {
    let reference = app.join(name);
    std::fs::write(&reference, "old").expect("a reference");
    let run = ReferenceRun::from_vars(|name| (name == PENDING).then(|| store(app).into()));
    let said = run.differs(&Candidate {
        kind: "layout",
        reference: &reference,
        before: Some(b"old"),
        bytes: b"new",
        difference: None,
        summary: "it moved 8 down",
        depends_on: &[],
    });
    assert!(said.is_some_and(|said| said.starts_with("It waits")));
}

/// Where nobody can be asked the changes are listed and none is taken, whatever is typed.
#[test]
fn a_review_without_a_reader_lists_what_waits_and_fails() {
    let app = package(&[]);
    let review = |ci: Option<&str>, args: &[&str]| {
        let mut flui = flui(app.path());
        flui.args(args)
            .args(["test", "--review"])
            .envs(ci.map(|ci| ("CI", ci)))
            .write_stdin("a\na\n");
        let output = flui.output().expect("flui runs");
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.code(), said, output.stdout)
    };
    let (code, said, _) = review(Some("true"), &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("No change waits"), "{said}");

    leave(app.path(), "cart.jsonl");
    for (ci, why) in [(Some("true"), "under CI"), (None, "without a terminal")] {
        let (code, said, _) = review(ci, &[]);
        assert_eq!(code, Some(1), "{said}");
        let error = format!("1 change waits, and nothing is taken {why}");
        for part in [
            "1/1 layout cart.jsonl",
            "it moved 8 down",
            "candidate.jsonl",
            &error,
        ] {
            assert!(said.contains(part), "no {part:?} in {said}");
        }
    }
    let (code, said, events) = review(Some("true"), &["--json"]);
    assert_eq!(code, Some(1), "{said}");
    let events = String::from_utf8(events).expect("text");
    let change = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("an event"))
        .find(|event| event["event"] == "test.candidate")
        .expect("the change");
    assert_eq!(change["summary"], "it moved 8 down");
    assert_eq!(change["trouble"], serde_json::Value::Null);
    let reference = std::fs::read_to_string(app.path().join("cart.jsonl"));
    assert_eq!(reference.expect("the reference"), "old");
}

/// What cannot be read as a change is told as that, to a person and to a program, and fails the review.
#[test]
fn a_review_tells_a_slot_it_cannot_read() {
    let app = package(&[]);
    let slot = store(app.path()).join("00000000000000aa/00000000000000bb");
    std::fs::create_dir_all(&slot).expect("a slot");
    std::fs::write(slot.join("change"), "format\t2\n").expect("a record");
    let output = flui(app.path())
        .args(["--json", "test", "--review"])
        .output()
        .expect("flui runs");
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    let events = String::from_utf8(output.stdout).expect("text");
    let told = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("an event"))
        .find(|event| event["event"] == "test.unreadable")
        .expect("the slot");
    let told_slot = told["slot"].as_str().expect("a path");
    assert!(Path::new(told_slot).ends_with("00000000000000aa/00000000000000bb"));
    let reason = told["reason"].as_str().expect("a reason");
    assert!(reason.contains("format"), "{reason}");
    let error = events.lines().last().expect("an event");
    assert!(
        error.contains("1 slot of the store cannot be read"),
        "{events}"
    );
}

/// A run ends by how many changes wait, whether a test of it held a reference or not, and drops none: that
/// no test of it held one says nothing of the test that left it.
#[test]
fn a_run_says_what_waits_and_drops_none() {
    let holds = r#"
#[test]
fn holds_nothing() {
    let store = std::env::var_os("FLUI_PENDING_REFERENCES").expect("a store");
    assert!(std::path::Path::new(&store).ends_with("target/flui-pending"));
    // Which tells the holds of two packages apart.
    let package = std::env::var_os("CARGO_MANIFEST_DIR").expect("a package");
    assert_eq!(package, env!("CARGO_MANIFEST_DIR"));
}

#[test]
fn another() {}
"#;
    let app = package(&[("tests/holds.rs", holds)]);
    leave(app.path(), "cart.jsonl");
    for args in [&["another"][..], &[], &["--", "--nocapture"]] {
        // A store of the shell's is not this project's.
        let elsewhere = [("FLUI_PENDING_REFERENCES", "/nowhere")];
        let run = run_with(app.path(), args, &elsewhere);
        assert_eq!(run.code, Some(0), "{run:#?}");
        assert_eq!(run.only("test.waiting")["changes"], 1, "{args:?}");
    }
}

/// The review clears what no one can take as a run does: a store filled without `flui test` has no other
/// time for it.
#[test]
fn a_review_clears_what_no_one_can_take() {
    let app = package(&[]);
    leave(app.path(), "cart.jsonl");
    let temporary = tempfile::tempdir().expect("a directory");
    leave(
        app.path(),
        temporary.path().join("a.jsonl").to_str().expect("a path"),
    );
    drop(temporary);
    let records = || {
        let of = |directory: std::path::PathBuf| {
            let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect::<Vec<_>>()
        };
        let slots = of(store(app.path())).into_iter().flat_map(of);
        slots.map(|slot| slot.join("change")).collect::<Vec<_>>()
    };
    let review = || {
        let output = flui(app.path()).args(["test", "--review"]).output();
        output.expect("flui runs").status.code()
    };
    let two_days_ago = std::time::SystemTime::now() - std::time::Duration::from_hours(48);
    for record in records() {
        let record = std::fs::File::options().write(true).open(record);
        let record = record.expect("a record");
        record.set_modified(two_days_ago).expect("it is older");
    }
    assert_eq!(review(), Some(1));
    let left = records();
    assert_eq!(left.len(), 1, "that of the app: {left:?}");
    // One that was taken away is none, though its files stayed.
    std::fs::write(&left[0], "").expect("emptied");
    assert_eq!(review(), Some(0));
    assert_eq!(records(), [] as [std::path::PathBuf; 0]);
}
