//! `flui test --watch` runs the tests a save reaches, and `--junit` writes the run down as CI
//! services read it.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;

use crate::cli_test_processes::{package, run, text};

/// How long an event of a watch may take: a run builds a program of a few lines.
const EVENT_WAIT: Duration = Duration::from_secs(60);

/// How long a watch is given to start a run by itself that it should not.
const NO_RUN_WAIT: Duration = Duration::from_secs(2);

/// How long after a run a change of the tests' own files is not yet a person's.
const SETTLED: Duration = Duration::from_millis(1200);

/// A program of tests whose saves tell what came before them.
const PROBE: &str = "tests/probe.rs";

/// A `flui --json test --watch` that runs.
struct Watch {
    flui: Child,
    events: Receiver<Value>,
}

impl Watch {
    /// Starts one in `package`, with `args`.
    fn start(package: &Path, args: &[&str]) -> Self {
        Self::start_with(package, args, &[])
    }

    /// Starts one with the variables `envs`.
    fn start_with(package: &Path, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let mut flui = Command::new(assert_cmd::cargo::cargo_bin!("flui"))
            .current_dir(package)
            .args(["--json", "test", "--watch"])
            .args(args)
            .envs(envs.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("flui starts");
        let output = BufReader::new(flui.stdout.take().expect("a pipe"));
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let event = serde_json::from_str(&line).expect("an event");
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        Self { flui, events }
    }

    /// The events from now to the next `last`.
    fn until(&self, last: &str) -> Vec<Value> {
        let mut events = Vec::new();
        let deadline = Instant::now() + EVENT_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self
                .events
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {last} after {events:#?}"));
            let is_last = event["event"] == last;
            events.push(event);
            if is_last {
                return events;
            }
        }
    }

    /// The tests that ran until the watch waits again, by name, and whether each passed.
    fn cases(&self) -> Vec<(String, bool)> {
        cases(&self.until("test.watch"))
    }

    /// What was saved in `package` so far started no run: the save of [`PROBE`], which comes after it,
    /// starts one for itself alone.
    fn assert_waited(&self, package: &Path) {
        let last = std::fs::read_to_string(package.join(PROBE)).expect("the probe");
        save(package, PROBE, &format!("{last}// saved\n"));
        let events = self.until("test.watch");
        let changes: Vec<&Value> = events
            .iter()
            .filter(|event| event["event"] == "test.change")
            .collect();
        let [change] = changes[..] else {
            panic!("one change: {events:#?}");
        };
        let probe = Path::new(PROBE).display().to_string();
        assert_eq!(change["files"], Value::from(vec![probe]), "{events:#?}");
        assert_eq!(cases(&events), passed(&["probe"]));
    }

    /// Waits for a run that no save starts.
    fn assert_starts_none(&self) {
        if let Ok(event) = self.events.recv_timeout(NO_RUN_WAIT) {
            panic!("a run started: {event}");
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.flui.kill();
        let _ = self.flui.wait();
    }
}

/// The tests `events` tell of, by name, and whether each passed.
fn cases(events: &[Value]) -> Vec<(String, bool)> {
    let mut cases: Vec<(String, bool)> = events
        .iter()
        .filter(|event| event["event"] == "test.case")
        .map(|case| (text(&case["name"]).to_owned(), case["outcome"] == "passed"))
        .collect();
    cases.sort();
    cases
}

/// How the last run of `events` ended.
fn done(events: &[Value]) -> &Value {
    let is_done = |event: &&Value| event["event"] == "test.done";
    events.iter().rfind(is_done).expect("a run ends")
}

fn passed(names: &[&str]) -> Vec<(String, bool)> {
    names
        .iter()
        .map(|name| ((*name).to_owned(), true))
        .collect()
}

fn save(package: &Path, file: &str, content: &str) {
    std::fs::write(package.join(file), content).expect("a file saved");
}

/// Waits for `file` of `package` to hold `lines` lines.
fn wait_for(package: &Path, file: &str, lines: usize) {
    let deadline = Instant::now() + EVENT_WAIT;
    while std::fs::read_to_string(package.join(file)).map_or(0, |text| text.lines().count()) < lines
    {
        assert!(Instant::now() < deadline, "{file} holds no {lines} lines");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A line of a test that says in `target/ran` that it runs.
const SAYS_IT_RUNS: &str = "    use std::io::Write as _;\n    let mut ran = std::fs::File::options().create(true)\
     .append(true).open(\"target/ran\").unwrap();\n    writeln!(ran, \"ran\").unwrap();\n";

/// A package whose library is built of another, with programs of tests of which `uses` alone uses the
/// library.
fn some_programs() -> tempfile::TempDir {
    package(&[
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
             part = { path = \"part\" }\n\n[workspace]\n",
        ),
        (
            "part/Cargo.toml",
            "[package]\nname = \"part\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("part/src/lib.rs", "pub fn two() -> u32 { 2 }\n"),
        (
            "src/lib.rs",
            "/// ```\n/// assert!(app::two() > 0);\n/// ```\npub fn two() -> u32 { part::two() }\n",
        ),
        (
            "tests/uses.rs",
            "#[test]\nfn uses() { assert_eq!(app::two(), 2); }\n",
        ),
        ("tests/reads.rs", READS),
        ("tests/data.txt", "2"),
        (PROBE, "#[test]\nfn probe() {}\n"),
    ])
}

/// A test of a file that is not built.
const READS: &str = "#[test]\nfn reads() { assert_eq!(std::fs::read_to_string(\"tests/data.txt\").unwrap(), \"2\"); }\n";

/// A save runs the tests of the programs cargo writes anew for it, and no other: those of one file, or
/// of what a package that changed is built into. A test that fails out of its reach still fails.
#[test]
fn a_save_runs_the_tests_it_reaches() {
    let package = some_programs();
    let package = package.path();
    let watch = Watch::start(package, &[]);
    let example = "src/lib.rs - two (line 1)";
    assert_eq!(watch.cases(), passed(&["probe", "reads", example, "uses"]));

    save(
        package,
        "tests/reads.rs",
        &format!("{READS}#[test]\nfn more() {{}}\n"),
    );
    assert_eq!(watch.cases(), passed(&["more", "reads"]));

    save(package, "part/src/lib.rs", "pub fn two() -> u32 { 3 }\n");
    let ran = watch.cases();
    assert!(ran.contains(&(example.to_owned(), true)), "{ran:?}");
    assert!(ran.contains(&("uses".to_owned(), false)), "{ran:?}");

    save(package, "tests/reads.rs", READS);
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), passed(&["reads"]));
    let done = done(&events);
    let ended = (&done["ok"], &done["failed_before"], &done["exit_code"]);
    assert_eq!(ended, (&false.into(), &1.into(), &Value::Null), "{done}");
}

/// A test in `tests/` starts the package's own program, which cargo builds for it and does not count
/// among what the test is built of.
#[test]
fn a_save_of_a_program_runs_the_tests_that_start_it() {
    let package = package(&[
        ("src/main.rs", "fn main() { print!(\"one\"); }\n"),
        (
            "tests/starts.rs",
            "#[test]\nfn starts() {\n    let app = std::process::Command::new(env!(\"CARGO_BIN_EXE_app\"))\
             .output().unwrap();\n    assert_eq!(app.stdout, b\"one\");\n}\n",
        ),
        (PROBE, "#[test]\nfn probe() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &[]);
    assert_eq!(watch.cases(), passed(&["probe", "starts"]));

    save(package, "src/main.rs", "fn main() { print!(\"two\"); }\n");
    let ran = watch.cases();
    assert!(ran.contains(&("starts".to_owned(), false)), "{ran:?}");
}

/// In a workspace a save runs the tests of its package and of those built of it.
#[test]
fn a_save_in_a_workspace_runs_the_tests_of_its_package() {
    let manifest = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
    };
    let test = |name: &str| format!("#[test]\nfn {name}() {{}}\n");
    let package = package(&[
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"one\", \"other\"]\n",
        ),
        ("one/Cargo.toml", &manifest("one")),
        ("one/src/lib.rs", ""),
        ("one/tests/of_one.rs", &test("of_one")),
        ("other/Cargo.toml", &manifest("other")),
        ("other/src/lib.rs", ""),
        ("other/tests/of_other.rs", &test("of_other")),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &[]);
    assert_eq!(watch.cases(), passed(&["of_one", "of_other"]));

    save(package, "one/tests/of_one.rs", &test("again"));
    assert_eq!(watch.cases(), passed(&["again"]));
    save(package, "other/data.txt", "read by its tests");
    assert_eq!(watch.cases(), passed(&["of_other"]));
}

/// A file that is not built runs the tests of its package, which may read it, and so does a Rust
/// source that is part of no program, even one saved together with one that is. So does the end of a
/// file. One whose content did not change runs none.
#[test]
fn a_file_the_tests_read_runs_those_of_its_package() {
    let package = some_programs();
    let package = package.path();
    std::fs::create_dir(package.join("tests/cases")).expect("a directory");
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));

    save(package, "tests/data.txt", "3");
    let of_the_package = [("probe", true), ("reads", false), ("uses", true)]
        .map(|(name, has_passed)| (name.to_owned(), has_passed));
    assert_eq!(watch.cases(), of_the_package);
    save(package, "tests/data.txt", "3");
    watch.assert_waited(package);

    for file in ["tests/cases/fails.rs", "config.toml"] {
        save(package, file, "a case");
        assert_eq!(watch.cases(), of_the_package, "{file}");
    }
    save(package, "tests/cases/fails.rs", "another case");
    save(package, "tests/uses.rs", "#[test]\nfn uses() {}\n");
    assert_eq!(watch.cases(), of_the_package);

    std::fs::remove_file(package.join("tests/data.txt")).expect("a file deleted");
    assert_eq!(watch.cases(), of_the_package);
    std::thread::sleep(SETTLED);
    save(package, "tests/data.txt", "2");
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));
}

/// A directory of tests may hold a package the tests are built of, and may be renamed for a moment: its
/// files are watched all the same.
#[test]
fn tests_beside_a_package_and_renamed_ones_are_watched() {
    let package = package(&[
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dev-dependencies]\n\
             support = { path = \"tests/support\" }\n\n[workspace]\n",
        ),
        (
            "tests/support/Cargo.toml",
            "[package]\nname = \"support\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("tests/support/src/lib.rs", "pub fn one() -> u32 { 1 }\n"),
        (
            "tests/uses.rs",
            "#[test]\nfn uses() { assert_eq!(support::one(), 1); }\n",
        ),
        ("tests/deep/data.txt", "0"),
        (
            "tests/unused/Cargo.toml",
            "[package]\nname = \"unused\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("tests/unused/src/lib.rs", ""),
        ("src/lib.rs", ""),
        (PROBE, "#[test]\nfn probe() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), passed(&["probe", "uses"]));
    save(package, "tests/unused/src/lib.rs", "pub fn one() {}\n");
    watch.assert_waited(package);
    save(
        package,
        "tests/uses.rs",
        "#[test]\nfn beside() { support::one(); }\n",
    );
    assert_eq!(watch.cases(), passed(&["beside"]));
    save(package, "tests/deep/data.txt", "1");
    assert_eq!(watch.cases(), passed(&["beside", "probe"]));
    save(
        package,
        "tests/support/src/lib.rs",
        "pub fn one() -> u32 { 2 }\n",
    );
    assert_eq!(watch.cases(), passed(&["beside", "probe"]));

    let moved = |from: &str, to: &str| {
        std::fs::rename(package.join(from), package.join(to)).expect("a directory renamed");
    };
    moved("src", "source");
    moved("source", "src");
    std::thread::sleep(SETTLED);
    save(package, "src/data.txt", "read by the tests");
    assert_eq!(watch.cases(), passed(&["beside", "probe"]));
}

/// A name of a file need not be Unicode.
#[cfg(target_os = "linux")]
#[test]
fn a_file_of_any_name_runs_the_tests() {
    use std::os::unix::ffi::OsStrExt as _;

    let package = some_programs();
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));
    let name = std::ffi::OsStr::from_bytes(b"tests/caf\xe9.txt");
    std::fs::write(package.join(name), "a file").expect("a file saved");
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));
}

/// A file that changes while the tests run may be a save, and starts one run more. One that changes
/// in that run as well is the tests' own: only a save of it after them runs any. One they make that
/// nothing is built of is theirs from the start.
#[test]
fn a_file_the_tests_write_is_told_from_a_saved_one() {
    let writes = "use std::fs::write;\n\n#[test]\nfn writes() {\n    let id = std::process::id().to_string();\n    \
                  write(\"tests/written.txt\", &id).unwrap();\n    \
                  write(format!(\"tests/made-{id}.txt\"), &id).unwrap();\n    \
                  std::thread::sleep(std::time::Duration::from_millis(500));\n}\n";
    let package = package(&[
        ("tests/writes.rs", writes),
        ("tests/written.txt", ""),
        (PROBE, "#[test]\nfn probe() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    // The first run cannot tell them; each then says which files are its own.
    let once_more = passed(&["probe", "probe", "writes", "writes"]);
    let written = Path::new("tests").join("written.txt").display().to_string();
    let told = |events: &[Value]| -> Vec<String> {
        let told = events
            .iter()
            .filter(|event| event["event"] == "test.written");
        let files = told.flat_map(|event| event["files"].as_array().expect("files"));
        files.map(|file| text(file).to_owned()).collect()
    };
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), once_more);
    assert_eq!(told(&events).last(), Some(&written), "{events:#?}");
    watch.assert_waited(package);

    std::thread::sleep(SETTLED);
    save(package, "tests/written.txt", "by a person");
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), once_more);
    assert_eq!(told(&events).last(), Some(&written), "{events:#?}");
    watch.assert_waited(package);
}

/// Tests that make a package of their own, under another name in each run, end no run with it and
/// start one run more in all.
#[test]
fn sources_the_tests_make_start_no_run_for_ever() {
    let makes = "#[test]\nfn makes() {\n    let made = format!(\"tests/made-{}\", std::process::id());\n    \
                 std::fs::create_dir_all(format!(\"{made}/src\")).unwrap();\n    \
                 std::fs::write(format!(\"{made}/Cargo.toml\"), \"[package]\").unwrap();\n    \
                 std::fs::write(format!(\"{made}/src/main.rs\"), \"fn main() {}\").unwrap();\n    \
                 std::thread::sleep(std::time::Duration::from_millis(500));\n    \
                 std::fs::remove_dir_all(made).unwrap();\n    \
                 std::thread::sleep(std::time::Duration::from_millis(300));\n}\n";
    let package = package(&[("tests/makes.rs", makes)]);
    let watch = Watch::start(package.path(), &[]);
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), passed(&["makes", "makes"]), "{events:#?}");
    watch.assert_starts_none();
}

/// What a test leaves running may write a file once the run ended: it does so after each, and starts
/// one run more in all.
#[cfg(unix)]
#[test]
fn a_file_written_right_after_a_run_starts_no_run_for_ever() {
    let leaves = "#[test]\nfn leaves() {\n    std::process::Command::new(\"sh\").args([\"-c\", \
                  \"sleep 0.3; echo $$ > tests/late.txt\"]).spawn().unwrap();\n}\n";
    let package = package(&[("tests/leaves.rs", leaves), ("tests/late.txt", "")]);
    let watch = Watch::start(package.path(), &["--integration"]);
    let mut ran = watch.cases();
    // On a slow machine the file may come before the first run ended.
    if ran.len() == 1 {
        ran.extend(watch.cases());
    }
    assert_eq!(ran, passed(&["leaves", "leaves"]));
    watch.assert_starts_none();
}

/// A log of the watch inside the project would be a change after each run: it is seen to be written
/// by them, and starts none.
#[test]
fn a_file_each_run_writes_starts_no_run() {
    let package = some_programs();
    let package = package.path();
    let log = std::fs::File::create(package.join("watch.log")).expect("a log");
    let mut flui = Command::new(assert_cmd::cargo::cargo_bin!("flui"))
        .current_dir(package)
        .args(["--json", "test", "--watch"])
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(Stdio::null())
        .spawn()
        .expect("flui starts");
    let said = || {
        let log = std::fs::read_to_string(package.join("watch.log")).expect("the log");
        let of = |kind: &str| log.matches(&format!("\"event\":\"{kind}\"")).count();
        (of("test.start"), of("test.watch"))
    };
    let deadline = Instant::now() + EVENT_WAIT;
    // The log starts one run more, in which it is told from a file somebody edits.
    let mut settled = said();
    while settled.1 == 0 || settled.0 < 2 {
        assert!(Instant::now() < deadline, "{settled:?} runs, and waits");
        std::thread::sleep(Duration::from_millis(50));
        settled = said();
    }
    std::thread::sleep(NO_RUN_WAIT * 2);
    let after = said();
    let _ = flui.kill();
    let _ = flui.wait();
    assert_eq!(after.0, 2, "runs started, and waits: {after:?}");
}

/// Files saved one after the other while tests run are each a save, whatever run they come in.
#[test]
fn files_saved_in_one_run_after_the_other_are_all_read() {
    let reads = format!(
        "#[test]\nfn reads() {{\n{SAYS_IT_RUNS}    std::thread::sleep(std::time::Duration::from_secs(1));\n    \
         let read = |file: &str| std::fs::read_to_string(file).unwrap();\n    \
         assert_eq!((read(\"tests/a.txt\"), read(\"tests/b.txt\")), (\"1\".into(), \"1\".into()));\n}}\n"
    );
    let package = package(&[
        ("tests/reads.rs", &reads),
        ("tests/a.txt", "0"),
        ("tests/b.txt", "0"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &[]);
    wait_for(package, "target/ran", 1);
    save(package, "tests/a.txt", "1");
    wait_for(package, "target/ran", 2);
    save(package, "tests/b.txt", "1");
    let events = watch.until("test.watch");
    assert_eq!(done(&events)["ok"], true, "{events:#?}");
}

/// A save while the tests run ends them with what they started, and the tests of the new sources run in
/// their place, with those that did not come to their turn.
#[test]
fn a_save_takes_the_place_of_the_run_it_overtakes() {
    let hangs = crate::cli_test_processes::HANGS;
    let package = package(&[
        ("tests/hangs.rs", hangs),
        ("tests/other.rs", "#[test]\nfn other() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &["-j", "1"]);
    if cfg!(unix) {
        wait_for(package, "left.pid", 1);
    } else {
        watch.until("test.plan");
    }

    save(package, "tests/hangs.rs", "#[test]\nfn mended() {}\n");
    let events = watch.until("test.done");
    let overtaken = done(&events);
    let ended = (
        &overtaken["ok"],
        &overtaken["overtaken"],
        &overtaken["exit_code"],
    );
    assert_eq!(ended, (&false.into(), &true.into(), &Value::Null));
    let took_its_place = watch.until("test.watch");
    assert_eq!(cases(&took_its_place), passed(&["mended", "other"]));
    #[cfg(unix)]
    crate::cli_test_processes::assert_ends(&package.join("left.pid"));
}

/// A test that a save stops in its second try did not fail: it runs again.
#[test]
fn a_test_a_save_stops_before_its_last_try_runs_again() {
    let flaky = format!(
        "#[test]\nfn flaky() {{\n{SAYS_IT_RUNS}    \
         match std::fs::read_to_string(\"target/ran\").unwrap().lines().count() {{\n        \
         1 => panic!(\"the first try\"),\n        \
         2 => std::thread::sleep(std::time::Duration::from_secs(120)),\n        _ => {{}}\n    }}\n}}\n"
    );
    let package = package(&[
        ("tests/flaky.rs", &flaky),
        (PROBE, "#[test]\nfn probe() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &["--retries", "2"]);
    wait_for(package, "target/ran", 2);
    save(package, PROBE, "#[test]\nfn probe() { let _ = 1; }\n");
    let events = watch.until("test.done");
    assert_eq!(done(&events)["overtaken"], true, "{events:#?}");
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), passed(&["flaky", "probe"]), "{events:#?}");
    assert_eq!(done(&events)["ok"], true, "{events:#?}");
}

/// A save while cargo builds ends the build, and the sources as they are then are built.
#[test]
fn a_save_takes_the_place_of_the_build_it_overtakes() {
    let builds = "fn main() {\n    println!(\"cargo::rerun-if-changed=build.rs\");\n    \
                  std::fs::write(\"target/ran\", \"ran\\n\").unwrap();\n    \
                  std::thread::sleep(std::time::Duration::from_secs(120));\n}\n";
    let package = package(&[
        ("build.rs", builds),
        ("tests/ends.rs", "#[test]\nfn ends() {}\n"),
    ]);
    let package = package.path();
    let watch = Watch::start(package, &[]);
    wait_for(package, "target/ran", 1);
    save(package, "build.rs", "fn main() {}\n");
    let events = watch.until("test.watch");
    assert_eq!(cases(&events), passed(&["ends"]), "{events:#?}");
}

/// What a build that failed further on wrote anew still runs once the sources build, and a manifest
/// that does not read ends no watch.
#[test]
fn a_program_a_failed_build_wrote_runs_once_all_build() {
    let package = some_programs();
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));

    save(
        package,
        "tests/uses.rs",
        "#[test]\nfn uses() { missing() }\n",
    );
    assert_eq!(watch.cases(), []);
    // It builds, and the other does not.
    save(
        package,
        "tests/reads.rs",
        &format!("{READS}#[test]\nfn more() {{}}\n"),
    );
    assert_eq!(watch.cases(), []);

    let manifest = std::fs::read_to_string(package.join("Cargo.toml")).expect("the manifest");
    save(package, "Cargo.toml", "[package");
    let events = watch.until("test.watch");
    assert!(
        events.iter().any(|event| event["event"] == "error"),
        "{events:#?}"
    );
    save(package, "Cargo.toml", &manifest);
    assert_eq!(watch.cases(), []);

    save(package, "tests/uses.rs", "#[test]\nfn uses() {}\n");
    assert_eq!(watch.cases(), passed(&["more", "reads", "uses"]));
}

/// A file saved while the project is read again, for its manifest changed, is a save like any other.
#[test]
fn a_save_while_the_project_is_read_again_is_kept() {
    let package = some_programs();
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), passed(&["probe", "reads", "uses"]));

    let manifest = std::fs::read_to_string(package.join("Cargo.toml")).expect("the manifest");
    save(package, "Cargo.toml", &format!("{manifest}# saved\n"));
    watch.until("test.change");
    save(package, "tests/data.txt", "3");
    let ran = watch.cases();
    assert!(ran.contains(&("reads".to_owned(), false)), "{ran:?}");
}

/// Cargo finds tests by their files: one that is new or gone is, with its directory or without.
#[test]
fn a_program_of_tests_may_be_new_or_gone() {
    let package = package(&[]);
    let package = package.path();
    let watch = Watch::start(package, &["--integration"]);
    assert_eq!(watch.cases(), []);

    for name in ["first", "second"] {
        std::fs::create_dir(package.join("tests")).expect("a directory");
        let test = |name: &str| format!("#[test]\nfn {name}() {{}}\n");
        save(package, "tests/new.rs", &test(name));
        assert_eq!(watch.cases(), passed(&[name]));
        save(package, "tests/new.rs", &test("again"));
        assert_eq!(watch.cases(), passed(&["again"]));

        std::fs::remove_dir_all(package.join("tests")).expect("a directory deleted");
        let events = watch.until("test.watch");
        assert_eq!(cases(&events), []);
        assert_eq!(done(&events)["ok"], true, "{events:#?}");
    }
}

/// A failure lasts as long as what failed: examples that no longer are fail no more, and examples of
/// which nothing was heard did not pass.
#[test]
fn a_failure_of_the_examples_lasts_as_long_as_they_do() {
    let library = "/// ```\n/// assert!(false);\n/// ```\npub fn one() {}\n";
    let package = package(&[("src/lib.rs", library), (PROBE, "#[test]\nfn probe() {}\n")]);
    let package = package.path();
    let watch = Watch::start(package, &[]);
    assert_eq!(done(&watch.until("test.watch"))["ok"], false);
    let manifest = std::fs::read_to_string(package.join("Cargo.toml")).expect("the manifest");
    save(
        package,
        "Cargo.toml",
        &format!("[lib]\ndoctest = false\n\n{manifest}"),
    );
    let events = watch.until("test.watch");
    assert_eq!(done(&events)["ok"], true, "{events:#?}");
    drop(watch);

    save(package, "Cargo.toml", &manifest);
    let watch = Watch::start_with(package, &[], &[("RUSTDOCFLAGS", "--no-such-flag")]);
    assert_eq!(done(&watch.until("test.watch"))["ok"], false);
    save(package, PROBE, "#[test]\nfn probe() { let _ = 1; }\n");
    let events = watch.until("test.watch");
    assert_eq!(done(&events)["ok"], false, "{events:#?}");
}

/// Ctrl-C ends the watch and the run that goes on.
#[cfg(unix)]
#[test]
fn an_interrupt_ends_the_watch() {
    let package = package(&[("tests/hangs.rs", crate::cli_test_processes::HANGS)]);
    let mut watch = Watch::start(package.path(), &[]);
    wait_for(package.path(), "left.pid", 1);
    let status = Command::new("kill")
        .args(["-INT", &watch.flui.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success());
    let ended = watch.flui.wait().expect("flui ends");
    assert_eq!(ended.code(), Some(130));
    crate::cli_test_processes::assert_ends(&package.path().join("left.pid"));
}

/// In a terminal `a` runs every test again, and `q` ends the watch as a success.
#[cfg(target_os = "linux")]
#[test]
fn a_key_runs_every_test_and_another_ends_the_watch() {
    use std::io::{Read as _, Write as _};

    let test = format!("#[test]\nfn runs() {{\n{SAYS_IT_RUNS}}}\n");
    let package = package(&[("tests/runs.rs", &test)]);
    let package = package.path();
    let flui = assert_cmd::cargo::cargo_bin!("flui").display().to_string();
    // `script` gives it a terminal, whose keys are what is written to `script`.
    let mut terminal = Command::new("script")
        .current_dir(package)
        .args(["-qefc", &format!("'{flui}' test --watch"), "/dev/null"])
        // A CI service sets one, and `flui` reads no key where it is set.
        .env_remove("CI")
        .env_remove("FLUI_NON_INTERACTIVE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("util-linux has `script`");
    let mut keys = terminal.stdin.take().expect("a pipe");
    let mut output = terminal.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = output.read_to_end(&mut said);
        String::from_utf8_lossy(&said).into_owned()
    });
    wait_for(package, "target/ran", 1);
    keys.write_all(b"a").expect("a key");
    wait_for(package, "target/ran", 2);
    keys.write_all(b"q").expect("a key");
    let ended = terminal.wait().expect("it ends");
    let said = reader.join().expect("what it said");
    assert!(ended.success(), "{ended}: {said}");
    assert!(said.contains("The watch ended"), "{said}");
}

/// The report holds a case per test, in a suite per program, with what a failed one printed and why
/// one was left out, and is XML whatever the tests print. It is written where a test failed too.
#[test]
fn a_run_is_reported_as_junit_xml() {
    let package = package(&[(
        "tests/ends.rs",
        "#[test]\nfn passes() {}\n\
         #[test]\nfn fails() { println!(\"a < b & \\u{1b}[31mc\\u{1b}[0m\\u{0}\"); panic!(\"no \\\"way\\\"\"); }\n\
         #[test]\n#[ignore = \"not <here>\"]\nfn ignored() {}\n\
         #[test]\nfn flaky() {\n    let marker = std::path::Path::new(\"target/ran\");\n    \
         let ran = marker.exists();\n    std::fs::write(marker, \"\").unwrap();\n    assert!(ran);\n}\n",
    )]);
    let ran = run(
        package.path(),
        &[
            "--integration",
            "--retries",
            "1",
            "--junit",
            "reports/tests.xml",
        ],
    );
    assert_eq!(ran.code, Some(4), "{ran:#?}");
    let xml = std::fs::read_to_string(package.path().join("reports/tests.xml")).expect("a report");
    let report = roxmltree::Document::parse(&xml).unwrap_or_else(|error| panic!("{error}: {xml}"));
    let suite = report
        .descendants()
        .find(|node| node.has_tag_name("testsuite"))
        .expect("a suite");
    let of = |name| suite.attribute(name);
    assert_eq!(of("name"), Some("app tests/ends.rs"));
    assert_eq!(
        ["tests", "failures", "errors", "skipped"].map(of),
        ["4", "1", "0", "1"].map(Some)
    );
    let case = |name: &str| {
        suite
            .children()
            .find(|case| case.attribute("name") == Some(name))
            .unwrap_or_else(|| panic!("{name} is reported: {xml}"))
    };
    let within = |name: &str| case(name).first_element_child();
    assert!(within("passes").is_none());
    assert!(
        case("passes")
            .attribute("time")
            .is_some_and(|time| time.parse::<f64>().is_ok())
    );
    let failure = within("fails").expect("why it failed");
    assert_eq!(failure.attribute("message"), Some("no \"way\""));
    let printed = failure.text().expect("what it printed");
    assert!(printed.contains("a < b & c\u{fffd}"), "{printed}");
    let left_out = within("ignored").expect("why it was left out");
    assert_eq!(left_out.tag_name().name(), "skipped");
    assert_eq!(left_out.attribute("message"), Some("not <here>"));
    let again = within("flaky").expect("that it failed first");
    assert_eq!(again.tag_name().name(), "flakyFailure");
}

/// A run whose tests do not build is an error in the report, and one that comes to no tests leaves no
/// report of the run before: a CI service would show either as a pass.
#[test]
fn tests_that_do_not_build_are_an_error_in_the_report() {
    let package = package(&[("tests/passes.rs", "#[test]\nfn passes() {}\n")]);
    let args = ["--integration", "--junit", "tests.xml"];
    let counts = |code| {
        let ran = run(package.path(), &args);
        assert_eq!(ran.code, Some(code), "{ran:#?}");
        let xml = std::fs::read_to_string(package.path().join("tests.xml")).expect("a report");
        let report = roxmltree::Document::parse(&xml).expect("XML");
        let of = |name| report.root_element().attribute(name).map(str::to_owned);
        let error = report
            .descendants()
            .find(|node| node.has_tag_name("error"))
            .and_then(|error| error.attribute("message").map(str::to_owned));
        (of("tests"), of("errors"), error)
    };
    let one = || Some("1".to_owned());
    assert_eq!(counts(0), (one(), Some("0".to_owned()), None));

    save(
        package.path(),
        "tests/passes.rs",
        "#[test]\nfn passes( {}\n",
    );
    let error = Some("the tests do not build".to_owned());
    assert_eq!(counts(4), (one(), one(), error));

    save(package.path(), "Cargo.toml", "[package");
    let ran = run(package.path(), &args);
    assert_ne!(ran.code, Some(0), "{ran:#?}");
    assert!(!package.path().join("tests.xml").exists());
}

/// A watch runs what a save reaches: it takes no other choice among the tests, and no report.
#[test]
fn a_watch_takes_no_other_choice() {
    let package = package(&[]);
    for args in [
        ["--failed", ""],
        ["--shard", "1/2"],
        ["--junit", "report.xml"],
    ] {
        let args = args.iter().filter(|arg| !arg.is_empty());
        cargo_bin_cmd!("flui")
            .current_dir(package.path())
            .args(["test", "--watch"])
            .args(args)
            .assert()
            .code(2);
    }
}
