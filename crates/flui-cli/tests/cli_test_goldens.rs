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

/// The value of each property `flui.unverified` in the JUnit file `tests.xml` of `app`, after the name of its test.
fn unverified_in_the_report(app: &Path) -> Vec<(String, String)> {
    let xml = std::fs::read_to_string(app.join("tests.xml")).expect("a report");
    let report = roxmltree::Document::parse(&xml).unwrap_or_else(|error| panic!("{error}: {xml}"));
    (report.descendants())
        .filter(|node| node.has_tag_name("property"))
        .map(|property| {
            assert_eq!(property.attribute("name"), Some("flui.unverified"), "{xml}");
            let test = property.ancestors().nth(2).expect("a case");
            let said = |of: roxmltree::Node<'_, '_>, name| {
                let said = of.attribute(name).expect("an attribute");
                said.to_owned()
            };
            (said(test, "name"), said(property, "value"))
        })
        .collect()
}

/// The program of [`HOLDS`] without its test: what it needs to say what a hold came to.
fn log_of_a_hold() -> &'static str {
    HOLDS.split("#[test]").next().expect("the function")
}

/// A CI service shows a test that this machine could not hold to its golden as passed, so the report names what
/// it did not verify, and of no other test. Of a test that ran again it is what the last run did not verify.
#[test]
fn a_passing_test_says_in_the_report_what_it_did_not_verify() {
    let holds = format!(
        "{}{}",
        log_of_a_hold(),
        r#"
#[test]
fn holds() { log("unverified", "a&\"b\""); }
#[test]
fn verifies() { log("unverified", "kept"); log("matches", "kept"); }
#[test]
fn holds_nothing() {}
#[test]
fn passes_on_its_second_run() {
    let is_first = std::fs::File::create_new("ran").is_ok();
    log("unverified", if is_first { "first" } else { "second" });
    assert!(!is_first);
}
"#
    );
    let app = package(&[("tests/holds.rs", &holds)]);
    let ran = run(app.path(), &["--junit", "tests.xml", "--retries", "1"]);
    assert_eq!(ran.code, Some(0), "{ran:#?}");
    let mut told: Vec<_> = (ran.events("test.case").into_iter())
        .filter(|case| !case["unverified"].is_null())
        .map(|case| (&case["name"], &case["unverified"]))
        .collect();
    told.sort_by_key(|(name, _)| name.as_str());
    let (quoted, second) = (picture("a&\"b\".png"), picture("second.png"));
    assert_eq!(
        told,
        [
            (&json!("holds"), &json!([quoted])),
            (&json!("passes_on_its_second_run"), &json!([second])),
        ]
    );
    // The run counts them all, whichever process said so.
    assert_eq!(ran.only("test.goldens")["matching"], 1);

    let mut properties = unverified_in_the_report(app.path());
    properties.sort();
    let said = |name: &str, value| (name.to_owned(), value);
    assert_eq!(
        properties,
        [
            said("holds", quoted),
            said("passes_on_its_second_run", second)
        ]
    );
}

/// A program without the standard harness is one test of the report, and says so of itself. Where it prints a
/// report of its own tests, none of them is said to be the one: the run alone names the reference.
#[test]
fn a_program_without_the_harness_says_what_it_did_not_verify() {
    let own = format!(
        "{}\nfn main() {{ log(\"unverified\", \"own\"); }}\n",
        log_of_a_hold()
    );
    let reports = format!(
        "{}\nfn main() {{\n    log(\"unverified\", \"reports\");\n    \
         println!(\"\\nrunning 1 test\\ntest one ... ok\\n\");\n    \
         println!(\"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\\n\");\n}}\n",
        log_of_a_hold()
    );
    let app = package(&[
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [[test]]\nname = \"own\"\nharness = false\n\n\
             [[test]]\nname = \"reports\"\nharness = false\n\n[workspace]\n",
        ),
        ("tests/own.rs", &own),
        ("tests/reports.rs", &reports),
    ]);
    let ran = run(app.path(), &["--junit", "tests.xml"]);
    assert_eq!(ran.code, Some(0), "{ran:#?}");
    let mut cases: Vec<_> = (ran.events("test.case").into_iter())
        .map(|case| (case["name"].as_str(), &case["unverified"]))
        .collect();
    cases.sort_by_key(|(name, _)| *name);
    let held = json!([picture("own.png")]);
    assert_eq!(cases, [(Some("one"), &json!(null)), (Some("own"), &held)]);
    assert_eq!(
        unverified_in_the_report(app.path()),
        [("own".to_owned(), picture("own.png"))]
    );
    let of_the_run = ran.only("test.goldens")["unverified"].to_string();
    assert!(of_the_run.contains("reports.png"), "{of_the_run}");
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
    assert!(
        warned.contains("No test holds a result to a reference"),
        "{warned}"
    );
    assert!(
        !format!("{:?}", run(app.path(), &[])).contains("No test holds a result to a reference")
    );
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

/// What `flui` said and its exit code, in `app` with `args`, under `CI` where `is_under_ci`.
fn said(app: &Path, args: &[&str], is_under_ci: bool) -> (Option<i32>, String, String) {
    let mut flui = flui(app);
    flui.args(args).envs(is_under_ci.then_some(("CI", "1")));
    let output = flui.output().expect("flui runs");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

/// The ids `flui drive references list` prints, with the files they are of.
fn waiting(app: &Path) -> Vec<(String, String)> {
    let (code, list, said) = said(app, &["drive", "references", "list"], true);
    assert_eq!(code, Some(0), "{said}");
    let list: serde_json::Value = serde_json::from_str(&list).expect("an answer");
    let changes = list["changes"].as_array().expect("a list").iter();
    let text = |value: &serde_json::Value| value.as_str().expect("text").to_owned();
    changes
        .map(|change| (text(&change["id"]), text(&change["reference"])))
        .collect()
}

/// No application runs and no session is: the commands answer from the project, a script's as a person's,
/// and take nothing under CI.
#[test]
fn the_commands_of_the_references_need_no_app() {
    let app = package(&[]);
    for name in ["a.jsonl", "b.jsonl", "c.jsonl"] {
        leave(app.path(), name);
    }
    let read = |name: &str| std::fs::read_to_string(app.path().join(name)).expect("the file");
    let changes = waiting(app.path());
    let files: Vec<&str> = changes.iter().map(|(_, file)| &**file).collect();
    assert_eq!(files, ["a.jsonl", "b.jsonl", "c.jsonl"]);
    let [a, b, c] = [0, 1, 2].map(|at: usize| &*changes[at].0);

    let show = |args: &[&str]| {
        let args: Vec<&str> = ["drive", "references", "show", "--id", a]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        said(app.path(), &args, false)
    };
    let (code, shown, error) = show(&[]);
    assert_eq!(code, Some(0), "{error}");
    for line in ["\"-old (no line break at its end)\"", "\"+new "] {
        assert!(shown.contains(line), "no {line} in {shown}");
    }
    let (code, _, error) = show(&["-o", "shown.png"]);
    assert_eq!(code, Some(1), "{error}");
    assert!(
        error.contains("nothing was written to shown.png"),
        "{error}"
    );
    assert!(!app.path().join("shown.png").exists());

    for member in ["accept", "refuse"] {
        let args = ["drive", "references", member, "--ids", a];
        let (code, _, error) = said(app.path(), &args, true);
        assert_eq!(code, Some(1), "{error}");
        assert!(
            error.contains("nothing is taken or refused under CI"),
            "{error}"
        );
    }
    assert_eq!(read("a.jsonl"), "old");
    assert_eq!(waiting(app.path()).len(), 3);

    let accept = ["drive", "references", "accept", "--ids", a, b];
    let (code, outcome, error) = said(app.path(), &accept, false);
    assert_eq!(code, Some(0), "{error}");
    assert!(outcome.contains("\"failed\": []"), "{outcome}");
    let refuse = ["drive", "references", "refuse", "--ids", c, a];
    let (code, outcome, error) = said(app.path(), &refuse, false);
    assert_eq!(code, Some(1), "one of them waits no more: {outcome}");
    assert!(outcome.contains("not_found") && outcome.contains("c.jsonl"));
    assert!(
        error.contains(&format!("the change {a} was not refused")),
        "{error}"
    );
    assert_eq!(
        ["a.jsonl", "b.jsonl", "c.jsonl"].map(read),
        ["new", "new", "old"]
    );
    assert_eq!(waiting(app.path()), []);

    // A file's name is a stranger's text: it turns no line of the terminal, whichever way it is told.
    leave(app.path(), "d\u{202e}.jsonl");
    std::fs::write(app.path().join("d\u{202e}.jsonl"), "own").expect("edited");
    let d = waiting(app.path()).remove(0).0;
    let accept = ["drive", "references", "accept", "--ids", &d];
    let (code, outcome, error) = said(app.path(), &accept, false);
    assert_eq!(code, Some(1), "{error}");
    assert!(outcome.contains(r"d\u202e.jsonl changed"), "{outcome}");
    assert!(error.contains(r"d\u{202e}.jsonl changed"), "{error}");
    assert!(!(outcome + &error).contains('\u{202e}'));

    let session = ["drive", "--session", "a.json", "references", "list"];
    let (code, _, error) = said(app.path(), &session, false);
    assert_eq!(code, Some(2), "{error}");
    assert!(error.contains("no session to name"), "{error}");
    let wrong = ["drive", "references", "show", "--id", "../../a.jsonl"];
    let (code, _, error) = said(app.path(), &wrong, false);
    assert_eq!(code, Some(2), "{error}");
    assert!(
        error.contains("`flui drive references list` names them"),
        "{error}"
    );
}

/// Ctrl-C ends the command between two files: it prints what was taken, the rest is as it was, and nothing it
/// wrote on the way is left.
#[cfg(unix)]
#[test]
fn an_interrupted_accept_says_what_it_took() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let app = package(&[]);
    let names: Vec<_> = (0..900).map(|at| format!("{at:03}.jsonl")).collect();
    for name in &names {
        leave(app.path(), name);
    }
    let read = |name: &str| std::fs::read_to_string(app.path().join(name)).expect("the file");
    let mut ids: Vec<String> = Vec::new();
    while ids.len() < names.len() {
        let mut args = vec!["drive", "references", "list"];
        if let Some(last) = ids.last() {
            args.extend(["--after", last]);
        }
        let (code, list, said) = said(app.path(), &args, false);
        assert_eq!(code, Some(0), "{said}");
        let list: serde_json::Value = serde_json::from_str(&list).expect("an answer");
        let changes = list["changes"].as_array().expect("a list").iter();
        let listed: Vec<_> = changes
            .map(|change| change["id"].as_str().expect("an id").to_owned())
            .collect();
        assert_eq!(listed.len(), 100);
        ids.extend(listed);
    }

    let mut accept = Command::new(assert_cmd::cargo::cargo_bin!("flui"));
    accept
        .current_dir(app.path())
        .env("CARGO_TARGET_DIR", app.path().join("target"))
        .env_remove("CI")
        .args(["--json", "drive", "references", "accept", "--ids"])
        .args(&ids)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let accept = accept.spawn().expect("flui runs");
    let deadline = Instant::now() + Duration::from_secs(60);
    while read(&names[0]) == "old" {
        assert!(Instant::now() < deadline, "nothing was taken");
        std::thread::sleep(Duration::from_millis(1));
    }
    let status = Command::new("kill")
        .args(["-INT", &accept.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success());
    let output = accept.wait_with_output().expect("flui ends");
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(130), "{error}");
    let events = String::from_utf8(output.stdout).expect("text");
    let told = events
        .lines()
        .next()
        .expect("the answer goes before the error");
    let told: serde_json::Value = serde_json::from_str(told).expect("an event");
    let done = told["result"]["done"].as_array().expect("what was taken");
    let failed = told["result"]["failed"].as_array().expect("what was not");
    assert_ne!(
        (done.len(), failed.len()),
        (names.len(), 0),
        "all were taken"
    );
    assert_eq!(done.len() + failed.len(), names.len());
    assert!(failed.iter().all(|one| one["error"]["code"] == "timeout"));
    for (at, name) in names.iter().enumerate() {
        let is_taken = at < done.len();
        assert_eq!(read(name), if is_taken { "new" } else { "old" }, "{name}");
    }
    let is_staged = |entry: std::io::Result<std::fs::DirEntry>| {
        let name = entry.expect("an entry").file_name();
        name.to_string_lossy().starts_with(".flui-review-")
    };
    let mut entries = std::fs::read_dir(app.path()).expect("the package");
    assert!(!entries.any(is_staged));
}

/// The picture of a change is a file where one is named.
#[test]
fn a_shown_picture_goes_to_the_file_the_command_names() {
    use flui_driver::pixels::{Image, encode_png, read_png};

    let app = package(&[]);
    let reference = app.path().join("cart.png");
    let drawn = |shade: u8| {
        let image = Image::filled(40, 30, [shade, 0, 0, 255]).expect("small");
        encode_png(&image).expect("a PNG")
    };
    std::fs::write(&reference, drawn(9)).expect("a reference");
    let store = store(app.path());
    let run = ReferenceRun::from_vars(|name| (name == PENDING).then(|| store.clone().into()));
    let left = run.differs(&Candidate {
        kind: "golden",
        reference: &reference,
        before: Some(&drawn(9)),
        bytes: &drawn(200),
        difference: None,
        summary: "1200 pixels differ",
        depends_on: &[],
    });
    assert!(left.is_some());
    let id = waiting(app.path()).remove(0).0;
    let args = [
        "--json",
        "drive",
        "references",
        "show",
        "--id",
        &id,
        "-o",
        "shown.png",
    ];
    let (code, event, error) = said(app.path(), &args, false);
    assert_eq!(code, Some(0), "{error}");
    let event: serde_json::Value = serde_json::from_str(&event).expect("one event");
    assert_eq!(event["file"], "shown.png");
    let panes = event["result"]["picture"]["panes"]
        .as_array()
        .expect("panes");
    assert_eq!(panes.len(), 3);
    let image = read_png(&app.path().join("shown.png")).expect("a PNG");
    // Three beside or below one another, and the gaps between them.
    assert_eq!((image.width(), image.height()), (136, 30));
    assert_eq!(image.pixel(0, 0), Some([9, 0, 0, 255]));
    assert_eq!(image.pixel(48, 0), Some([200, 0, 0, 255]));
    let (code, _, error) = said(app.path(), &args[1..6], false);
    assert_eq!(code, Some(0));
    assert!(error.contains("`-o FILE` writes the picture"), "{error}");
}

/// The server answers for the project it was started in, with no app, and lists what takes a change only
/// where the person who started it said so.
#[test]
fn a_model_is_shown_what_waits_and_takes_it_where_it_may() {
    let app = package(&[]);
    leave(app.path(), "cart.jsonl");
    let id = waiting(app.path()).remove(0).0;
    let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {} });
    let asked = |allow: &[&str]| {
        let calls = [
            ("initialize", hello.clone()),
            ("tools/list", json!({})),
            (
                "tools/call",
                json!({ "name": "references_accept", "arguments": { "ids": [id] } }),
            ),
        ];
        let lines = calls.iter().zip(1..).map(|((method, params), id)| {
            let call = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            format!("{call}\n")
        });
        let output = flui(app.path())
            .args(["mcp", "--caps", "pixels"])
            .args(allow)
            .write_stdin(lines.collect::<String>())
            .output()
            .expect("flui runs");
        let answers = String::from_utf8(output.stdout).expect("text");
        let answers = answers
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"));
        let answers: Vec<serde_json::Value> = answers.collect();
        assert_eq!(answers.len(), 3, "{answers:?}");
        let tools = answers[1]["result"]["tools"]
            .as_array()
            .expect("tools")
            .clone();
        let is_listed = |name: &str| tools.iter().any(|tool| tool["name"] == name);
        assert!(is_listed("references_list") && is_listed("references_show"));
        (is_listed("references_accept"), answers[2].clone())
    };
    let reference = || std::fs::read_to_string(app.path().join("cart.jsonl")).expect("the file");
    let (is_listed, refused) = asked(&[]);
    assert!(!is_listed && refused["error"].is_object(), "{refused}");
    assert_eq!(reference(), "old");
    let (is_listed, taken) = asked(&["--allow", "references"]);
    assert!(is_listed);
    let done = &taken["result"]["structuredContent"]["done"];
    assert_eq!(done[0]["reference"], "cart.jsonl", "{taken}");
    assert_eq!(reference(), "new");
}

/// What holds a capture or a frame to a file of the project is for the tests of an app: the program that ships
/// reads the store of what differs, and has neither the writer nor anything else of a `testing` feature.
#[test]
fn the_program_that_ships_has_no_feature_of_the_tests() {
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "--locked", "--edges", "normal,features"])
        .args(["--prefix", "none", "--package", "flui-cli"])
        .output()
        .expect("cargo runs");
    let tree = String::from_utf8_lossy(&output.stdout);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        tree.contains("flui-driver feature \"mcp\""),
        "{tree}{error}"
    );
    let of_the_tests = |line: &&str| line.contains("feature \"testing\"");
    assert_eq!(tree.lines().find(of_the_tests), None);
}

/// `--page` writes one file and asks nothing, and what waits still fails a review nobody answers.
#[test]
fn a_review_writes_what_waits_as_one_page() {
    let app = package(&[]);
    let review = ["--json", "test", "--review", "--page", "out/review.html"];
    let page = || std::fs::read_to_string(app.path().join("out/review.html")).expect("the page");
    let (code, events, error) = said(app.path(), &review, true);
    assert_eq!(code, Some(0), "{error}");
    assert!(events.contains("\"test.page\""), "{events}");
    assert!(page().contains("<h1>No change waits</h1>"));
    leave(app.path(), "cart.jsonl");
    let (code, _, error) = said(app.path(), &review, true);
    assert_eq!(code, Some(1), "{error}");
    let page = page();
    for part in ["<h2>cart.jsonl</h2>", "it moved 8 down", "<ins>+new"] {
        assert!(page.contains(part), "no {part} in {page}");
    }
    let (code, _, error) = said(app.path(), &["test", "--page", "x.html"], true);
    assert_eq!(code, Some(2), "a run of the tests has none: {error}");
    assert!(error.contains("--review"), "{error}");
    let reference = std::fs::read_to_string(app.path().join("cart.jsonl"));
    assert_eq!(reference.expect("the reference"), "old");
}
