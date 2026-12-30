//! What a hold that differs leaves for a reader to take (`flui_foundation::testing::references`,
//! ADR-0610). How it is read and taken is `flui-cli`'s, whose tests read what this writer leaves.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use flui_foundation::testing::references::{Candidate, HoldOutcome, LOG, PENDING, ReferenceRun};
use flui_foundation::testing::running;

/// A directory of the running test alone, empty.
fn scratch(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pending-{name}"));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    std::fs::canonicalize(directory).expect("it is there")
}

/// A run whose changes wait in `store`, and whose log is `log`.
fn run_in(store: &Path, log: &str) -> ReferenceRun {
    ReferenceRun::from_vars(|name| match name {
        PENDING => Some(store.into()),
        LOG => Some(OsString::from(store.with_file_name(log))),
        _ => None,
    })
}

fn layout<'a>(reference: &'a Path, bytes: &'a [u8]) -> Candidate<'a> {
    Candidate {
        kind: "layout",
        reference,
        before: None,
        bytes,
        difference: None,
        summary: "it moved",
        depends_on: &[],
    }
}

/// The directories of the holds in `store`.
fn slots(store: &Path) -> Vec<PathBuf> {
    let entries = |directory: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(directory).into_iter().flatten();
        entries
            .map(|entry| entry.expect("an entry").path())
            .collect()
    };
    entries(store).iter().flat_map(|of| entries(of)).collect()
}

fn only_slot(store: &Path) -> PathBuf {
    let slots = slots(store);
    let [slot] = &slots[..] else {
        panic!("one slot: {slots:?}")
    };
    slot.clone()
}

fn text(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

/// Does `hold` as another test of this program.
fn as_test(name: &str, hold: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn_scoped(scope, hold)
            .expect("a thread")
            .join()
            .expect("it holds");
    });
}

#[test]
fn a_hold_that_differs_again_replaces_what_it_left() {
    let dir = scratch("replaces");
    let store = dir.join("store");
    let reference = dir.join("layouts/first.jsonl");
    let run = run_in(&store, "log");
    for bytes in [&b"one"[..], b"two"] {
        let said = run.differs(&layout(&reference, bytes));
        let said = said.expect("the run has a store");
        assert!(said.contains("`flui test --review`"), "{said}");
    }
    let slot = only_slot(&store);
    assert_eq!(text(&slot.join("candidate.jsonl")), "two");
    assert_eq!(text(&slot.join("summary.txt")), "it moved");
    assert!(!slot.join("difference.png").exists());
    let record = text(&slot.join("change"));
    let whole = format!("reference\t{}\n", reference.display());
    assert!(record.contains(&whole), "{record}");
    assert!(record.contains("\nbefore\tnone\n"), "{record}");
    assert!(record.contains(" in foundation_it\n"), "{record}");
    assert!(
        !reference.exists(),
        "a hold that differs writes no reference"
    );
    let log = text(&dir.join("log"));
    assert_eq!(log.matches("differs\t").count(), 2, "{log}");
}

/// Only a hold that verified the file takes away what waits, and only its own.
#[test]
fn a_hold_withdraws_its_own_change_once_it_no_longer_differs() {
    let dir = scratch("withdraws");
    let store = dir.join("store");
    let reference = dir.join("first.jsonl");
    let run = run_in(&store, "log");
    for (outcome, stays) in [
        (HoldOutcome::Matches, false),
        (HoldOutcome::Unchanged, false),
        (HoldOutcome::Blessed, false),
        (HoldOutcome::Alike, true),
        (HoldOutcome::Unverified, true),
        (HoldOutcome::Differs, true),
    ] {
        assert!(run.differs(&layout(&reference, b"mine")).is_some());
        as_test("another", || {
            assert!(run.differs(&layout(&reference, b"another's")).is_some());
        });
        run.settled(outcome, &reference);
        let left = slots(&store);
        assert_eq!(left.len(), 1 + usize::from(stays), "{outcome:?}: {left:?}");
        as_test("another", || run.settled(HoldOutcome::Matches, &reference));
        run.settled(HoldOutcome::Matches, &reference);
        assert_eq!(std::fs::read_dir(&store).expect("the store").count(), 0);
    }
}

/// Two packages with a program and a test of the same names each keep their own change of one file.
#[test]
fn each_package_that_holds_a_file_has_its_own_change() {
    let dir = scratch("packages");
    let store = dir.join("store");
    let reference = dir.join("shared.jsonl");
    let [shop, admin] = ["shop", "admin"].map(|package| {
        ReferenceRun::from_vars(|name| match name {
            PENDING => Some(store.clone().into()),
            "CARGO_MANIFEST_DIR" => Some(dir.join(package).into()),
            _ => None,
        })
    });
    for run in [&shop, &admin] {
        assert!(run.differs(&layout(&reference, b"new")).is_some());
    }
    let left = slots(&store);
    assert_eq!(left.len(), 2, "{left:?}");
    shop.settled(HoldOutcome::Matches, &reference);
    let record = text(&only_slot(&store).join("change"));
    assert!(record.contains(" in foundation_it of admin\n"), "{record}");
}

#[test]
fn nothing_waits_where_the_run_names_no_store() {
    let dir = scratch("none");
    let reference = dir.join("first.jsonl");
    for store in [None, Some("")] {
        let run =
            ReferenceRun::from_vars(|name| store.filter(|_| name == PENDING).map(OsString::from));
        assert_eq!(run.differs(&layout(&reference, b"new")), None);
        run.settled(HoldOutcome::Matches, &reference);
    }
    assert_eq!(std::fs::read_dir(&dir).expect("the directory").count(), 0);
}

/// The record names a file by one path, whatever way the test came to it.
#[test]
fn a_reference_is_named_by_its_one_path() {
    let dir = scratch("paths");
    let store = dir.join("store");
    std::fs::create_dir_all(dir.join("kept/deep")).expect("a directory");
    let run = run_in(&store, "log");
    let named = |reference: &Path| {
        assert!(run.differs(&layout(reference, b"new")).is_some());
        let record = text(&only_slot(&store).join("change"));
        run.settled(HoldOutcome::Matches, reference);
        let line = record
            .lines()
            .find_map(|line| line.strip_prefix("reference\t"));
        PathBuf::from(line.expect("a reference"))
    };
    let whole = dir.join("kept/new/a.jsonl");
    assert_eq!(named(&whole), whole);
    assert_eq!(named(&dir.join("kept/deep/../new/a.jsonl")), whole);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("kept"), dir.join("link")).expect("a link");
        assert_eq!(named(&dir.join("link/new/a.jsonl")), whole);
    }
    // A step back out of a directory that is not there leads nowhere.
    for refused in ["missing/../a.jsonl", "a\n.jsonl"] {
        let said = run.differs(&layout(&dir.join(refused), b"new"));
        let said = said.expect("why it does not wait");
        assert!(said.starts_with("It does not wait"), "{said}");
    }
    assert_eq!(slots(&store), [] as [PathBuf; 0]);
}

#[test]
fn a_long_summary_is_cut_and_says_so() {
    let dir = scratch("summary");
    let store = dir.join("store");
    let reference = dir.join("first.jsonl");
    let run = run_in(&store, "log");
    let kept = |summary: &str| {
        let candidate = Candidate {
            summary,
            ..layout(&reference, b"new")
        };
        assert!(run.differs(&candidate).is_some());
        text(&only_slot(&store).join("summary.txt"))
    };
    let whole = "\u{e9}".repeat(32 << 10);
    assert_eq!(kept(&whole), whole);
    let cut = kept(&format!("{whole}!"));
    assert_eq!(cut, format!("{whole}\n(cut here: 65537 bytes in all)"));
    assert_eq!(
        kept("a\u{1b}[2Jb"),
        "a\u{1b}[2Jb",
        "the reader writes it out"
    );
}

/// A change that cannot be kept takes away the one before it, which is not what the test draws now.
#[test]
fn what_cannot_be_kept_says_why() {
    let dir = scratch("limits");
    let store = dir.join("store");
    let reference = dir.join("first.jsonl");
    let run = run_in(&store, "log");
    let refused = |candidate: &Candidate<'_>, why: &str| {
        assert!(run.differs(&layout(&reference, b"old")).is_some());
        let said = run.differs(candidate).expect("why it does not wait");
        assert!(
            said.starts_with("It does not wait") && said.contains(why),
            "{said}"
        );
        assert_eq!(slots(&store), [] as [PathBuf; 0]);
    };
    let large = vec![0; (128 << 20) + 1];
    refused(&layout(&reference, &large), "larger than 128 MiB");
    let before = Candidate {
        before: Some(&large),
        ..layout(&reference, b"new")
    };
    refused(&before, "larger than 128 MiB");
    drop(large);

    std::fs::write(dir.join("file"), "").expect("a file");
    let said = run_in(&dir.join("file"), "log").differs(&layout(&reference, b"new"));
    let said = said.expect("why it does not wait");
    assert!(said.contains("cannot be written"), "{said}");
}

#[test]
fn a_store_takes_so_many_changes_and_no_more() {
    let dir = scratch("full");
    let store = dir.join("store");
    let run = run_in(&store, "log");
    let reference = |name: &str| dir.join(name);
    assert!(run.differs(&layout(&reference("mine"), b"one")).is_some());
    for at in 1..1024 {
        let slot = store.join(format!("{at:016x}/{at:016x}"));
        std::fs::create_dir_all(slot).expect("a slot");
    }
    let said = run.differs(&layout(&reference("one-more"), b"new"));
    let said = said.expect("why it does not wait");
    assert!(said.contains("1024 changes wait already"), "{said}");
    assert_eq!(slots(&store).len(), 1024);
    let again = run.differs(&layout(&reference("mine"), b"two"));
    let again = again.expect("the run has a store");
    assert!(again.starts_with("It waits"), "{again}");
}

/// A full store makes room by what no one can take, the changes of files whose directory is gone, and
/// by nothing else.
#[test]
fn a_full_store_drops_what_was_left_for_directories_that_are_gone() {
    let dir = scratch("room");
    let store = dir.join("store");
    let run = run_in(&store, "log");
    for name in ["gone", "there"] {
        std::fs::create_dir(dir.join(name)).expect("a directory");
        let first = dir.join(name).join("layouts/first.jsonl");
        assert!(run.differs(&layout(&first, b"new")).is_some());
    }
    std::fs::remove_dir(dir.join("gone")).expect("removed");
    for at in 2..1024 {
        let slot = store.join(format!("{at:016x}/{at:016x}"));
        std::fs::create_dir_all(slot).expect("a slot");
    }
    let said = run.differs(&layout(&dir.join("one-more"), b"new"));
    let said = said.expect("the run has a store");
    assert!(said.starts_with("It waits"), "{said}");
    let left = slots(&store);
    assert_eq!(left.len(), 1024);
    let records = left
        .iter()
        .filter_map(|slot| std::fs::read_to_string(slot.join("change")).ok());
    let records: Vec<String> = records.collect();
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(
        !records.concat().contains("pending-room/gone"),
        "{records:?}"
    );
}

#[test]
fn a_running_test_is_known_by_names_a_rebuild_keeps() {
    for (thread, test) in [("a::b", Some("a::b")), ("main", None), ("", None)] {
        assert_eq!(running::test_on(thread), test, "{thread:?}");
    }
    for (stem, program) in [
        ("cart_it-77975667f3753123", "cart_it"),
        ("cart-it", "cart-it"),
        ("a-zzzzzzzzzzzzzzzz", "a-zzzzzzzzzzzzzzzz"),
    ] {
        assert_eq!(running::program_of(stem), program, "{stem}");
    }
}
