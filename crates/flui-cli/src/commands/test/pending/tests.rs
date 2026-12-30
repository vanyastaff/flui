//! The store as the holds of a test leave it, by the writer itself
//! (`flui_foundation::testing::references`), and what taking and refusing make of it.

use flui_foundation::testing::references::{Candidate, HoldOutcome, PENDING, ReferenceRun};

use super::*;

/// A workspace `app` and cargo's directory `target`, side by side.
pub(in crate::commands::test) struct Scene {
    directory: tempfile::TempDir,
}

/// What a test holds: the bytes it read, and those it draws.
#[derive(Clone, Copy)]
pub(in crate::commands::test) struct Drawn<'a> {
    pub(in crate::commands::test) before: Option<&'a str>,
    pub(in crate::commands::test) now: &'a str,
    pub(in crate::commands::test) summary: &'a str,
}

impl Drawn<'_> {
    pub(in crate::commands::test) const MOVED: Self = Self {
        before: Some("old"),
        now: "new",
        summary: "it moved 8 down",
    };
}

impl Scene {
    pub(in crate::commands::test) fn new() -> Self {
        let directory = tempfile::tempdir().expect("a scratch directory");
        std::fs::create_dir_all(directory.path().join("app")).expect("a workspace");
        Self { directory }
    }

    fn path(&self, name: &str) -> PathBuf {
        let directory = std::fs::canonicalize(self.directory.path()).expect("it is there");
        name.split('/')
            .fold(directory, |path, part| path.join(part))
    }

    /// The file `name` of the workspace.
    pub(in crate::commands::test) fn file(&self, name: &str) -> PathBuf {
        self.path(&format!("app/{name}"))
    }

    pub(in crate::commands::test) fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.file(name);
        std::fs::create_dir_all(file.parent().expect("a directory")).expect("its directory");
        std::fs::write(&file, text).expect("a file");
        file
    }

    pub(in crate::commands::test) fn pending(&self) -> Pending {
        Pending::try_of(&self.path("target"), &self.path("app")).expect("the workspace")
    }

    /// A run whose changes wait in `target`.
    fn run(&self) -> ReferenceRun {
        ReferenceRun::from_vars(|name| match name {
            PENDING => Some(store(&self.path("target")).into()),
            _ => None,
        })
    }

    /// Has the test `test` hold `drawn` against `reference`, which differs.
    pub(in crate::commands::test) fn differs(
        &self,
        test: &str,
        reference: &Path,
        drawn: Drawn<'_>,
    ) {
        self.differs_beside(test, reference, drawn, &[]);
    }

    fn differs_beside(
        &self,
        test: &str,
        reference: &Path,
        drawn: Drawn<'_>,
        depends_on: &[(&Path, &[u8])],
    ) {
        as_test(test, || {
            let said = self.run().differs(&Candidate {
                kind: "layout",
                reference,
                before: drawn.before.map(str::as_bytes),
                bytes: drawn.now.as_bytes(),
                difference: Some(b"a picture"),
                summary: drawn.summary,
                depends_on,
            });
            let said = said.expect("the run has a store");
            assert!(said.starts_with("It waits"), "{said}");
        });
    }

    pub(in crate::commands::test) fn waiting(&self) -> Vec<Change> {
        let changes = self.pending().changes().expect("the store reads");
        assert!(changes.unreadable.is_empty(), "{changes:?}");
        changes.waiting
    }

    /// The one change that waits.
    pub(in crate::commands::test) fn only(&self) -> Change {
        let mut waiting = self.waiting();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        waiting.remove(0)
    }
}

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

fn text(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))
}

/// Both sides of the format: every line the writer has, read by the reader that ships.
#[test]
fn what_a_hold_leaves_is_read_whole() {
    let scene = Scene::new();
    let reference = scene.write("tests/layouts/cart.jsonl", "old");
    let beside = scene.write("tests/layouts/goldens.toml", "[adapter]");
    scene.differs_beside(
        "cart::empty",
        &reference,
        Drawn::MOVED,
        &[(&beside, b"[adapter]")],
    );
    let change = scene.only();
    assert_eq!(change.kind(), "layout");
    assert_eq!(change.reference(), reference);
    assert!(change.had_a_reference());
    let held_by: Vec<&str> = change.held_by().map(|(by, _)| by).collect();
    assert!(
        held_by.len() == 1 && held_by[0].starts_with("cart::empty in "),
        "{held_by:?}"
    );
    assert_eq!(change.summary(), "it moved 8 down");
    assert_eq!(text(&change.candidate()), "new");
    let picture = change.difference().expect("a picture");
    assert_eq!(text(&picture), "a picture");
    assert_eq!(change.record.before.map(|before| before.length), Some(3));
    assert_eq!(change.record.depends_on.len(), 1);
    assert_eq!(change.record.depends_on[0].1, beside);
    // The digests are the same function on both sides, or nothing could be taken.
    assert!(scene.pending().trouble(&change).is_none());
}

#[test]
fn taking_a_change_writes_its_bytes_over_that_file_alone() {
    let scene = Scene::new();
    let cart = scene.write("tests/cart.jsonl", "old");
    let menu = scene.write("tests/menu.jsonl", "old");
    scene.differs("cart", &cart, Drawn::MOVED);
    scene.differs("menu", &menu, Drawn::MOVED);
    let waiting = scene.waiting();
    assert_eq!(waiting.len(), 2);
    scene.pending().take(&waiting[0]).expect("taken");
    assert_eq!((text(&cart), text(&menu)), ("new".into(), "old".into()));
    assert_eq!(scene.only().reference(), menu);
    scene.pending().refuse(&waiting[1]).expect("refused");
    assert_eq!(text(&menu), "old");
    assert!(scene.waiting().is_empty());
    // Neither a file it was staged as nor a directory of the store is left.
    let files = std::fs::read_dir(scene.file("tests")).expect("the directory");
    assert_eq!(files.count(), 2);
    let store = std::fs::read_dir(store(&scene.path("target"))).expect("the store");
    assert_eq!(store.count(), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |file: &Path| {
            std::fs::metadata(file)
                .expect("a file")
                .permissions()
                .mode()
        };
        assert_eq!(mode(&cart), mode(&menu), "others read it as they did");
    }
}

#[test]
fn the_first_layout_of_a_project_is_taken_into_a_directory_it_makes() {
    let scene = Scene::new();
    let reference = scene.file("tests/layouts/first.jsonl");
    let first = Drawn {
        before: None,
        ..Drawn::MOVED
    };
    scene.differs("first", &reference, first);
    let change = scene.only();
    assert!(!change.had_a_reference());
    scene.pending().take(&change).expect("taken");
    assert_eq!(text(&reference), "new");
}

/// Whatever the hold read has to be as it read it; what is refused waits on, and nothing is written.
#[test]
fn a_change_of_what_the_hold_read_is_out_of_date() {
    type Meddle = fn(&Scene);
    let cases: [(&str, Option<&str>, Meddle, &str); 6] = [
        (
            "the reference is edited",
            Some("old"),
            |scene| {
                scene.write("a/ref.png", "own");
            },
            "ref.png",
        ),
        (
            "the reference is longer",
            Some("old"),
            |scene| {
                scene.write("a/ref.png", "old and more");
            },
            "ref.png",
        ),
        (
            "the reference is gone",
            Some("old"),
            |scene| {
                std::fs::remove_file(scene.file("a/ref.png")).expect("removed");
            },
            "ref.png",
        ),
        (
            "a reference appeared",
            None,
            |scene| {
                scene.write("a/ref.png", "own");
            },
            "ref.png",
        ),
        (
            "another adapter is named",
            Some("old"),
            |scene| {
                scene.write("a/goldens.toml", "other");
            },
            "goldens.toml",
        ),
        (
            "no adapter is named",
            Some("old"),
            |scene| {
                std::fs::remove_file(scene.file("a/goldens.toml")).expect("removed");
            },
            "goldens.toml",
        ),
    ];
    for (case, before, meddle, blamed) in cases {
        let scene = Scene::new();
        let beside = scene.write("a/goldens.toml", "named");
        let reference = scene.file("a/ref.png");
        if let Some(before) = before {
            scene.write("a/ref.png", before);
        }
        let drawn = Drawn {
            before,
            ..Drawn::MOVED
        };
        scene.differs_beside("golden", &reference, drawn, &[(&beside, b"named")]);
        let change = scene.only();
        meddle(&scene);
        let left = std::fs::read_to_string(&reference).ok();
        let why = scene.pending().take(&change).expect_err(case);
        assert!(matches!(why, Untaken::Stale(_)), "{case}: {why:?}");
        let why = why.to_string();
        assert!(
            why.contains(blamed) && why.ends_with("run the test again"),
            "{case}: {why}"
        );
        assert_eq!(std::fs::read_to_string(&reference).ok(), left, "{case}");
        assert_eq!(scene.waiting().len(), 1, "{case}");
    }
}

#[test]
fn a_change_a_later_run_replaced_is_neither_taken_nor_refused() {
    let scene = Scene::new();
    let reference = scene.write("ref.jsonl", "old");
    scene.differs("a", &reference, Drawn::MOVED);
    let seen = scene.only();
    let later = Drawn {
        now: "newer",
        ..Drawn::MOVED
    };
    scene.differs("a", &reference, later);
    for done in [scene.pending().take(&seen), scene.pending().refuse(&seen)] {
        assert!(matches!(done, Err(Untaken::NotWaiting)), "{done:?}");
    }
    assert_eq!(text(&reference), "old");
    assert_eq!(text(&scene.only().candidate()), "newer");
}

/// Two tests of one file are two holds: one that matches leaves the other's change, two that draw the
/// same are one change, and two that do not are two, of which one can be taken.
#[test]
fn each_test_that_holds_a_file_has_its_own_change() {
    let scene = Scene::new();
    let reference = scene.write("ref.jsonl", "old");
    let hold = |test: &str, before, now| {
        let drawn = Drawn {
            before: Some(before),
            now,
            ..Drawn::MOVED
        };
        scene.differs(test, &reference, drawn);
    };
    hold("wide", "old", "new");
    as_test("narrow", || {
        scene.run().settled(HoldOutcome::Matches, &reference);
    });
    assert_eq!(scene.only().held_by().count(), 1);

    hold("narrow", "old", "new");
    let same = scene.only();
    assert_eq!(same.held_by().count(), 2);

    hold("narrow", "old", "narrower");
    let both = scene.waiting();
    assert_eq!(both.len(), 2);
    let is_wide = |change: &&Change| text(&change.candidate()) == "new";
    // A third drew the same as the first when the file was another.
    hold("tall", "older", "new");
    scene
        .pending()
        .take(both.iter().find(is_wide).expect("the first"))
        .expect("taken");
    assert_eq!(text(&reference), "new");
    let other = scene.only();
    assert_eq!(text(&other.candidate()), "narrower");
    let why = scene.pending().take(&other);
    assert!(matches!(why, Err(Untaken::Stale(_))), "{why:?}");
}

#[test]
fn what_waits_for_a_file_outside_the_workspace_is_counted_and_not_shown() {
    let scene = Scene::new();
    let outside = scene.path("other/ref.jsonl");
    std::fs::create_dir_all(scene.path("other")).expect("another workspace");
    std::fs::write(&outside, "old").expect("a file");
    scene.differs("a", &outside, Drawn::MOVED);
    let step_back = scene.path("app").join("../other/more.jsonl");
    scene.differs("b", &step_back, Drawn::MOVED);
    let mut away = 2;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(scene.path("other"), scene.file("link")).expect("a link");
        scene.differs("c", &scene.file("link/linked.jsonl"), Drawn::MOVED);
        away += 1;
    }
    let changes = scene.pending().changes().expect("the store reads");
    assert!(changes.waiting.is_empty(), "{changes:?}");
    assert_eq!(std::mem::take(&mut away), changes.elsewhere);
}

/// Where a file is said to be is compared with where it is right before it is written, links followed.
#[cfg(unix)]
#[test]
fn a_directory_that_became_a_link_out_is_not_written_through() {
    let scene = Scene::new();
    let reference = scene.write("layouts/ref.jsonl", "old");
    scene.differs("a", &reference, Drawn::MOVED);
    let first = scene.file("layouts/more/first.jsonl");
    let unseen = Drawn {
        before: None,
        ..Drawn::MOVED
    };
    scene.differs("b", &first, unseen);
    let waiting = scene.waiting();
    assert_eq!(waiting.len(), 2);
    std::fs::rename(scene.file("layouts"), scene.path("away")).expect("moved");
    std::os::unix::fs::symlink(scene.path("away"), scene.file("layouts")).expect("a link");
    for change in &waiting {
        let why = scene.pending().take(change);
        assert!(matches!(why, Err(Untaken::Outside)), "{why:?}");
    }
    assert_eq!(text(&scene.path("away/ref.jsonl")), "old");
    assert!(!scene.path("away/more").exists());
}

#[test]
fn a_candidate_that_is_not_what_the_test_left_is_not_taken() {
    type Meddle = fn(&Path);
    let cases: [(&str, Meddle); 5] = [
        ("cut short", |file| {
            std::fs::write(file, "ne").expect("written");
        }),
        ("edited", |file| {
            std::fs::write(file, "own").expect("written");
        }),
        ("grown", |file| {
            std::fs::write(file, "newer").expect("written");
        }),
        ("gone", |file| std::fs::remove_file(file).expect("removed")),
        ("a directory", |file| {
            std::fs::remove_file(file).expect("removed");
            std::fs::create_dir(file).expect("made");
        }),
    ];
    for (case, meddle) in cases {
        let scene = Scene::new();
        let reference = scene.write("ref.jsonl", "old");
        scene.differs("a", &reference, Drawn::MOVED);
        let change = scene.only();
        meddle(&change.candidate());
        let why = scene.pending().take(&change);
        assert!(matches!(why, Err(Untaken::Damaged)), "{case}: {why:?}");
        assert_eq!(text(&reference), "old", "{case}");
        scene.pending().refuse(&scene.only()).expect(case);
        assert!(scene.waiting().is_empty(), "{case}");
    }
}

#[test]
fn a_file_that_cannot_be_written_leaves_the_change_as_it_was() {
    let scene = Scene::new();
    let reference = scene.file("layouts/first.jsonl");
    let first = Drawn {
        before: None,
        ..Drawn::MOVED
    };
    scene.differs("a", &reference, first);
    let change = scene.only();
    // No directory can be made where a file is.
    scene.write("layouts", "a file");
    let why = scene.pending().take(&change);
    assert!(matches!(why, Err(Untaken::Failed(..))), "{why:?}");
    std::fs::remove_file(scene.file("layouts")).expect("removed");
    scene
        .pending()
        .take(&scene.only())
        .expect("taken after all");
    assert_eq!(text(&reference), "new");
}

/// A record that is not whole, or not the writer's, is told and left out: no line of it becomes a path.
#[test]
fn a_record_no_hold_writes_is_not_read() {
    let scene = Scene::new();
    let reference = scene.write("ref.jsonl", "old");
    scene.differs("a", &reference, Drawn::MOVED);
    let slot = scene.only().held[0].slot.clone();
    let record = text(&slot.join("change"));
    let shown = reference.display().to_string();
    let id = scene.only().id();
    let relative = record.replace(&shown, "ref.jsonl");
    let back = record.replace(
        &shown,
        &format!("{}/../../etc", scene.path("app").display()),
    );
    let many = "depends_on\t1 0000000000000000\t/a\n".repeat(17);
    let cases = [
        ("another format", record.replace("format\t1", "format\t2")),
        ("a line cut", record.replace("kind\tlayout", "kind")),
        (
            "no candidate",
            record.replace("candidate\t", "candidates\t"),
        ),
        ("twice", format!("{record}kind\tgolden\n")),
        ("a relative path", relative),
        ("a step back", back),
        (
            "a control character",
            record.replace("ref.jsonl", "ref\u{1b}.jsonl"),
        ),
        (
            "another file",
            record.replace("candidate.jsonl", "../../../x"),
        ),
        (
            "too large a file",
            record.replace("before\t3 ", "before\t134217729 "),
        ),
        (
            "a digest of a sign",
            record.replace(&id, &format!("+{}", &id[1..])),
        ),
        ("too many files", format!("{record}{many}")),
        (
            "too large",
            record.replace("kind\tlayout", &format!("kind\t{}", "a".repeat(64 << 10))),
        ),
        (
            "of another directory",
            record.replace("within\t", "within\t/elsewhere"),
        ),
    ];
    // Each is refused for what the case is of: the record it is made of reads.
    assert!(Record::parse(&record).is_ok());
    for (case, record) in cases {
        std::fs::write(slot.join("change"), record).expect("written");
        let changes = scene.pending().changes().expect("the store reads");
        assert!(changes.waiting.is_empty(), "{case}: {changes:?}");
        assert_eq!(changes.unreadable.len(), 1, "{case}");
    }
}

/// What another program does while a change is taken is found out before the reference is replaced, and
/// nothing is written.
#[test]
fn what_changes_while_a_change_is_taken_stops_it() {
    let scene = Scene::new();
    let reference = scene.write("a/ref.png", "old");
    let beside = scene.write("a/goldens.toml", "named");
    let first = scene.file("a/first.jsonl");
    let unseen = Drawn {
        before: None,
        ..Drawn::MOVED
    };
    scene.differs_beside("a", &reference, Drawn::MOVED, &[(&beside, b"named")]);
    scene.differs("b", &first, unseen);
    let waiting = scene.waiting();
    let [new, moved] = &waiting[..] else {
        panic!("two: {waiting:?}")
    };
    let left_in = || {
        let files = std::fs::read_dir(scene.file("a")).expect("the directory");
        files.count()
    };
    for (change, name) in [
        (moved, "a/ref.png"),
        (moved, "a/goldens.toml"),
        (new, "a/first.jsonl"),
    ] {
        let kept = std::fs::read(scene.file(name)).ok();
        let files = left_in();
        let why = scene.pending().take_by(change, |step| {
            if step == Step::Rename {
                assert_eq!(left_in(), files + 1, "it is staged");
                scene.write(name, "own");
            }
        });
        assert!(matches!(why, Err(Untaken::Stale(_))), "{name}: {why:?}");
        assert_eq!(text(&scene.file(name)), "own");
        match kept {
            Some(kept) => std::fs::write(scene.file(name), kept).expect("as it was"),
            None => std::fs::remove_file(scene.file(name)).expect("as it was"),
        }
        assert_eq!(left_in(), files, "{name}: nothing staged is left");
    }
    assert_eq!(text(&reference), "old");
    for change in &waiting {
        scene.pending().take(change).expect("taken after all");
    }
}

/// Even between the last comparison and the rename: a file that was not there is not written over.
#[test]
fn a_first_reference_is_put_over_no_other() {
    let scene = Scene::new();
    let own = scene.write("a/ref.png", "own");
    let staged = |text: &str| stage(&scene.file("a"), text.as_bytes()).expect("staged");
    let why = put(staged("new"), &own, false);
    assert!(matches!(why, Err(Untaken::Stale(_))), "{why:?}");
    assert_eq!(text(&own), "own");
    put(staged("new"), &own, true).expect("put over it");
    assert_eq!(text(&own), "new");
}

/// A directory that becomes a link out once everything was compared: none is made through it, and nothing
/// is staged there.
#[cfg(unix)]
#[test]
fn no_directory_is_made_and_nothing_staged_through_a_link_out() {
    for (at, name) in [
        (Step::MakeDirectory, "layouts/more/first.jsonl"),
        (Step::Stage, "layouts/first.jsonl"),
    ] {
        let scene = Scene::new();
        scene.write("layouts/other.jsonl", "old");
        let unseen = Drawn {
            before: None,
            ..Drawn::MOVED
        };
        scene.differs("a", &scene.file(name), unseen);
        let why = scene.pending().take_by(&scene.only(), |step| {
            assert_ne!(step, Step::Rename, "{at:?}: nothing is staged");
            if step == at {
                std::fs::rename(scene.file("layouts"), scene.path("away")).expect("moved");
                std::os::unix::fs::symlink(scene.path("away"), scene.file("layouts"))
                    .expect("a link");
            }
        });
        assert!(matches!(why, Err(Untaken::Outside)), "{at:?}: {why:?}");
        let away = std::fs::read_dir(scene.path("away")).expect("the directory");
        assert_eq!(away.count(), 1, "{at:?}");
    }
}

/// Has what is at `path` been written `hours` ago.
fn age(path: &Path, hours: u64) {
    let then = std::time::SystemTime::now() - Duration::from_hours(hours);
    let is_file = path.is_file();
    std::fs::File::options()
        .read(true)
        .write(is_file)
        .open(path)
        .and_then(|file| file.set_modified(then))
        .expect("it is older");
}

/// Only what no one can take or want goes by itself, and a day after it was left: what is of this
/// workspace stays, and so does another's while its directory is there, or was a day ago.
#[test]
fn what_no_one_can_want_is_cleared_and_no_other_change() {
    let scene = Scene::new();
    let in_store = |name: &str| store(&scene.path("target")).join(name);
    let unseen = Drawn {
        before: None,
        ..Drawn::MOVED
    };
    // Of a test that is gone: its directory too.
    scene.write("gone/renamed.jsonl", "old");
    scene.differs("renamed", &scene.file("gone/renamed.jsonl"), Drawn::MOVED);
    std::fs::remove_dir_all(scene.file("gone")).expect("removed");
    for directory in ["temporary", "unmounted", "other"] {
        std::fs::create_dir_all(scene.path(directory)).expect("a directory");
        let first = scene.path(&format!("{directory}/layouts/first.jsonl"));
        scene.differs(directory, &first, unseen);
    }
    for gone in ["temporary", "unmounted"] {
        std::fs::remove_dir_all(scene.path(gone)).expect("removed");
    }
    let slot_of = |directory: &str| {
        let slots = scene.pending().slots().expect("the store reads").0;
        let of_it = |slot: &PathBuf| {
            let reference = Record::read(slot).map(|record| record.reference);
            reference.is_ok_and(|reference| reference.starts_with(scene.path(directory)))
        };
        slots.into_iter().find(of_it)
    };
    for old in ["temporary", "other", "app"] {
        age(&slot_of(old).expect("it waits").join("change"), 25);
    }

    let [begun, left, unread, foreign] = [
        "00000000000000aa/00000000000000aa.7-0",
        "00000000000000aa/00000000000000bb.7-1",
        "00000000000000aa/00000000000000cc",
        "notes/own.7-0",
    ]
    .map(in_store);
    for directory in [&begun, &left, &unread, &foreign] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(unread.join("change"), "format\t2\n").expect("a record");
    age(&unread.join("change"), 25);
    #[cfg(unix)]
    for directory in [&left, &foreign] {
        age(directory, 25);
    }

    let pending = scene.pending();
    pending.clear().expect("the store reads");
    let changes = pending.changes().expect("the store reads");
    let kept: Vec<&Path> = changes.waiting.iter().map(Change::reference).collect();
    assert_eq!(kept, [scene.file("gone/renamed.jsonl")]);
    assert!(slot_of("temporary").is_none());
    assert!(slot_of("unmounted").is_some() && slot_of("other").is_some());
    assert_eq!((changes.elsewhere, changes.unreadable.len()), (2, 1));
    assert!(begun.exists() && foreign.exists());
    #[cfg(unix)]
    assert!(!left.exists());
    #[cfg(unix)]
    {
        let away = scene.path("away/00000000000000cc.1-1");
        std::fs::create_dir_all(&away).expect("a directory");
        age(&away, 25);
        let link = in_store("00000000000000dd");
        std::os::unix::fs::symlink(scene.path("away"), link).expect("a link");
        pending.clear().expect("the store reads");
        assert!(away.exists());
    }
}

/// What is left of a slot whose change was taken away, as where another program holds a file of it open
/// on Windows, is no change and no trouble, and goes with the next run.
#[test]
fn a_slot_whose_change_was_taken_away_is_neither_shown_nor_kept() {
    let void: [fn(&Path); 2] = [
        |record| std::fs::remove_file(record).expect("removed"),
        |record| std::fs::write(record, "").expect("emptied"),
    ];
    for void in void {
        let scene = Scene::new();
        let reference = scene.write("ref.jsonl", "old");
        scene.differs("a", &reference, Drawn::MOVED);
        let slot = scene.only().held[0].slot.clone();
        void(&slot.join("change"));
        let changes = scene.pending().changes().expect("the store reads");
        let counts = (changes.waiting.len(), changes.unreadable.len());
        assert_eq!(counts, (0, 0), "{changes:?}");
        // One that a hold leaves while the slot is cleared stays.
        remove_void(&slot, || scene.differs("a", &reference, Drawn::MOVED));
        assert_eq!(scene.only().reference(), reference);
        void(&slot.join("change"));
        scene.pending().clear().expect("the store reads");
        let left = std::fs::read_dir(store(&scene.path("target"))).expect("the store");
        assert_eq!(left.count(), 0);
    }
}

/// A test makes its scratch files in cargo's directory, which is in the workspace: they are nobody's to
/// take. A workspace that is itself in such a directory has files as any other.
#[test]
fn what_waits_for_a_file_of_cargos_directory_is_not_of_the_workspace() {
    let scene = Scene::new();
    scene.differs("a", &scene.write("target/tmp/a.jsonl", "old"), Drawn::MOVED);
    scene.differs("b", &scene.write("own.jsonl", "old"), Drawn::MOVED);
    for (target, elsewhere) in [("app/target", 1), ("app", 0), ("", 0)] {
        let mut pending = Pending::try_of(&scene.path(target), &scene.path("app"));
        let pending = pending.as_mut().expect("the workspace");
        pending.store = store(&scene.path("target"));
        let changes = pending.changes().expect("the store reads");
        let counts = (changes.waiting.len(), changes.elsewhere);
        assert_eq!(counts, (2 - elsewhere, elsewhere), "{target:?}");
    }
}

#[test]
fn a_store_with_more_than_is_looked_at_says_so() {
    let scene = Scene::new();
    let of_one = store(&scene.path("target")).join("00000000000000aa");
    for at in 0..=MAX_ENTRIES {
        let slot = of_one.join(format!("{at:016x}"));
        std::fs::create_dir_all(&slot).expect("a slot");
        std::fs::write(slot.join("change"), "no record").expect("a record");
    }
    let changes = scene.pending().changes().expect("the store reads");
    assert!(changes.is_cut);
    assert_eq!(changes.unreadable.len(), MAX_ENTRIES);
}
