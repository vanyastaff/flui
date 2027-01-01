#[cfg(unix)]
use crate::hold::hold_for;
use std::fs;
use std::path::Path;
#[cfg(unix)]
use std::time::{Duration, Instant};

use super::{CancelToken, PREVIOUS_OUTPUT, Publication, scratch_of};
#[cfg(unix)]
use super::{OutputKind, ToolRunner, check_destination, tree_bytes};
#[cfg(unix)]
use crate::build::error::BuildError;

/// The names under `dir`, sorted, but `keep`.
fn entries_but(dir: &Path, keep: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("a directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name != keep)
        .collect();
    names.sort();
    names
}

/// An earlier output at `dir/name` holding `sentinel` = `old`.
fn earlier_output(dir: &Path, name: &str) -> std::path::PathBuf {
    let output = dir.join(name);
    fs::create_dir(&output).expect("an earlier output");
    fs::write(output.join("sentinel"), "old").expect("sentinel");
    output
}

/// A publication whose second rename fails puts the earlier output back;
/// when putting it back fails too, the scratch keeps it and the error names
/// where. A successful one removes its scratch and its lock.
#[test]
fn publication_rolls_back_and_retains_backup_when_rollback_fails() {
    for rollback_fails in [false, true] {
        let dir = tempfile::tempdir().expect("temp");
        let output = earlier_output(dir.path(), "flui.xcframework");
        let mut work = Publication::begin(dir.path(), "flui.xcframework", None).expect("work");
        let scratch = work.path().to_path_buf();
        let staged = scratch.join("new");
        fs::create_dir(&staged).expect("new");
        let mut calls = 0;
        let error = work
            .swap(&staged, |from, to| {
                calls += 1;
                if calls == 2 || (calls == 3 && rollback_fails) {
                    Err(std::io::Error::other("injected rename failure"))
                } else {
                    fs::rename(from, to)
                }
            })
            .expect_err("publication failure");
        drop(work);
        if rollback_fails {
            assert!(error.to_string().contains(scratch.to_str().expect("path")));
            assert_eq!(
                fs::read(scratch.join("previous-output/sentinel")).expect("retained backup"),
                b"old"
            );
            // The next build of the output puts it back.
            let next = Publication::begin(dir.path(), "flui.xcframework", None).expect("next");
            assert_eq!(fs::read(output.join("sentinel")).expect("put back"), b"old");
            assert!(!scratch.exists());
            assert_eq!(next.told.len(), 1, "{:?}", next.told);
        } else {
            assert_eq!(
                fs::read(output.join("sentinel")).expect("restored old"),
                b"old"
            );
            assert!(!scratch.exists());
            assert_eq!(
                entries_but(dir.path(), "flui.xcframework"),
                Vec::<String>::new()
            );
        }
    }

    // Over an earlier output, and where there is none.
    for earlier in [true, false] {
        let dir = tempfile::tempdir().expect("temp");
        let output = dir.path().join("Notes.app");
        if earlier {
            earlier_output(dir.path(), "Notes.app");
        }
        let work = Publication::begin(dir.path(), "Notes.app", None).expect("work");
        let staged = work.path().join("Notes.app");
        fs::create_dir(&staged).expect("staged");
        fs::write(staged.join("sentinel"), "new").expect("new sentinel");
        work.publish(&staged).expect("published");
        assert_eq!(fs::read(output.join("sentinel")).expect("new"), b"new");
        assert_eq!(entries_but(dir.path(), "Notes.app"), Vec::<String>::new());
    }
}

/// A cancelled build publishes nothing and leaves the earlier output; a
/// cancellation once the publication has begun changes nothing.
#[test]
fn cancelled_before_publication_preserves_destination() {
    let dir = tempfile::tempdir().expect("temp");
    let output = earlier_output(dir.path(), "flui.xcframework");
    let token = CancelToken::default();
    let work =
        Publication::begin(dir.path(), "flui.xcframework", Some(token.clone())).expect("work");
    let staged = work.path().join("new");
    fs::create_dir(&staged).expect("new");
    drop(token.cancel_on_drop());
    assert!(work.publish(&staged).is_err());
    assert_eq!(
        fs::read(output.join("sentinel")).expect("old output"),
        b"old"
    );
    assert_eq!(
        entries_but(dir.path(), "flui.xcframework"),
        Vec::<String>::new()
    );

    let token = CancelToken::default();
    assert!(token.begin_publication());
    token.cancel();
    assert!(!token.is_cancelled());
    assert!(!token.begin_publication(), "a publication begins once");
}

/// An output that is a symbolic link or a file is refused before anything
/// is staged, and so is a publication over one; a directory or nothing is
/// what a publication replaces.
#[cfg(unix)]
#[test]
fn a_link_or_a_file_at_the_output_is_refused() {
    let dir = tempfile::tempdir().expect("temp");
    let target = dir.path().join("elsewhere");
    fs::create_dir(&target).expect("a directory");
    let link = dir.path().join("Linked.app");
    std::os::unix::fs::symlink(&target, &link).expect("a link");
    let file = dir.path().join("File.app");
    fs::write(&file, b"a file").expect("a file");
    for (path, refusal) in [
        (&link, "must not be a symbolic link"),
        (&file, "is not a directory"),
    ] {
        let refused = check_destination(path, OutputKind::Directory).expect_err("refused");
        assert!(refused.to_string().contains(refusal), "{refused}");
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a name");
        assert!(
            Publication::begin(dir.path(), name, None).is_err(),
            "{name}"
        );
    }
    check_destination(&target, OutputKind::Directory).expect("a directory is replaced");
    check_destination(&dir.path().join("New.app"), OutputKind::Directory)
        .expect("nothing is replaced");

    // The output becomes a link while the build runs.
    let work = Publication::begin(dir.path(), "Late.app", None).expect("work");
    let staged = work.path().join("Late.app");
    fs::create_dir(&staged).expect("staged");
    std::os::unix::fs::symlink(&target, dir.path().join("Late.app")).expect("a late link");
    let refused = work.publish(&staged).expect_err("refused");
    assert!(refused.to_string().contains("symbolic link"), "{refused}");
    assert_eq!(entries_but(&target, ""), Vec::<String>::new());
}

/// A package replaces the file an earlier build left, and nothing else: a
/// directory and a link are refused, and what a killed build of the package
/// left is removed.
#[cfg(unix)]
#[test]
fn a_file_is_published_over_a_file_alone() {
    let dir = tempfile::tempdir().expect("temp");
    let name = "notes-x86_64.AppImage";
    let output = dir.path().join(name);
    fs::write(&output, b"old").expect("an earlier package");
    // What a killed build leaves: a scratch, and its lock that no one holds.
    let ended = dir
        .path()
        .join(format!(".flui-stage-0123456789abcdef-{name}"));
    fs::create_dir(&ended).expect("a scratch");
    fs::write(ended.with_added_extension("lock"), b"").expect("its lock");

    let mut work = Publication::begin_file(dir.path(), name, None).expect("work");
    assert!(!ended.exists());
    let staged = work.path().join("made");
    fs::write(&staged, b"new").expect("staged");
    // The one rename that fails is the only one: at no moment is there no
    // package at the output.
    let mut renames = Vec::new();
    let refused = work.swap(&staged, |from, to| {
        renames.push((from.to_path_buf(), to.to_path_buf()));
        Err(std::io::Error::other("a full disk"))
    });
    assert!(refused.is_err());
    assert_eq!(renames, [(staged.clone(), output.clone())]);
    assert_eq!(fs::read(&output).expect("the earlier package"), b"old");
    work.publish(&staged).expect("published");
    assert_eq!(fs::read(&output).expect("the package"), b"new");
    assert_eq!(entries_but(dir.path(), name), Vec::<String>::new());

    let directory = dir.path().join("directory");
    fs::create_dir(&directory).expect("a directory");
    std::os::unix::fs::symlink(&output, dir.path().join("link")).expect("a link");
    for (name, refusal) in [
        ("directory", "is not a file"),
        ("link", "must not be a symbolic link"),
    ] {
        for refused in [
            Publication::begin_file(dir.path(), name, None).err(),
            Publication::check_file(&dir.path().join(name)).err(),
        ] {
            let refused = refused.expect("refused").to_string();
            assert!(refused.contains(refusal), "{refused}");
        }
    }
    assert!(Publication::check_file(&dir.path().join("none/made")).is_ok());
}

/// The size of a staged output counts its files and the links inside it
/// (a framework's `Versions/Current -> A`) as nothing, without following
/// them; a link to an absolute path or out of the output is refused.
#[cfg(unix)]
#[test]
fn the_size_walk_counts_files_and_refuses_a_link_out_of_the_output() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().expect("temp");
    let bundle = dir.path().join("Notes.app");
    let framework = bundle.join("Contents/Frameworks/Core.framework");
    fs::create_dir_all(framework.join("Versions/A")).expect("a framework");
    fs::write(framework.join("Versions/A/Core"), [0u8; 10]).expect("its binary");
    fs::write(bundle.join("Contents/Info.plist"), [0u8; 5]).expect("a plist");
    symlink("A", framework.join("Versions/Current")).expect("Current");
    symlink("Versions/Current/Core", framework.join("Core")).expect("Core");
    assert_eq!(tree_bytes(&bundle).expect("legal links"), 15);

    for (name, target) in [
        ("absolute", "/etc/passwd"),
        ("escaping", "../../../../outside"),
    ] {
        let link = framework.join(name);
        symlink(target, &link).expect("a link");
        let refused = tree_bytes(&bundle).expect_err("refused");
        assert!(
            refused.to_string().contains("outside it"),
            "{name}: {refused}"
        );
        fs::remove_file(&link).expect("removed");
    }
    let root_link = dir.path().join("Root.app");
    symlink(&bundle, &root_link).expect("a root link");
    assert!(tree_bytes(&root_link).is_err(), "the output itself a link");
}

/// A tool's standard output is its answer; a tool that fails gives
/// `CommandFailed` with its exit code and what it wrote; one past its
/// deadline, or whose build is cancelled, is stopped and refused.
#[cfg(unix)]
#[test]
fn the_tool_runner_answers_fails_and_stops() {
    let dir = tempfile::tempdir().expect("temp");
    let mut runner = ToolRunner::new(dir.path(), None);
    assert_eq!(
        runner
            .run("sh", &["-c".into(), "printf out".into()])
            .expect("ran"),
        b"out"
    );
    match runner.run(
        "sh",
        &["-c".into(), "echo oops >&2; echo partial; exit 3".into()],
    ) {
        Err(BuildError::CommandFailed {
            command,
            exit_code: 3,
            stderr,
        }) => {
            assert!(command.starts_with("sh -c"), "{command}");
            assert_eq!(stderr, "oops\npartial\n");
        }
        other => panic!("not CommandFailed: {other:?}"),
    }
    let missing = runner.run("no-such-program", &[]).expect_err("no program");
    assert!(
        matches!(missing, BuildError::ToolNotFound { .. }),
        "{missing:?}"
    );

    runner.deadline = Duration::from_millis(200);
    let started = Instant::now();
    let refused = runner
        .run("sleep", &["30".into()])
        .expect_err("past its deadline");
    assert!(refused.to_string().contains("deadline"), "{refused}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(runner.child.is_none(), "the tool is reaped");

    let token = CancelToken::default();
    let mut runner = ToolRunner::new(dir.path(), Some(token.clone()));
    let canceller = std::thread::spawn(move || {
        hold_for(Duration::from_millis(200));
        token.cancel();
    });
    let started = Instant::now();
    let refused = runner.run("sleep", &["30".into()]).expect_err("cancelled");
    canceller.join().expect("the canceller");
    assert!(refused.to_string().contains("cancelled"), "{refused}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(runner.child.is_none(), "the tool is reaped");
    let refused = runner
        .run("sh", &["-c".into(), "true".into()])
        .expect_err("no tool runs once cancelled");
    assert!(refused.to_string().contains("cancelled"), "{refused}");
}

/// A build killed between its two renames left no output and the earlier
/// one in its scratch: the next build of that output puts it back and
/// says so, then removes the ended scratch and its lock. A live build's
/// scratch, another output's and one whose output was published stay or
/// go as they should.
#[test]
fn the_next_build_puts_back_what_a_killed_one_left() {
    let dir = tempfile::tempdir().expect("temp");
    let parent = dir.path();
    let ended = ".flui-stage-00000000000000aa-Notes.app";
    let other = ".flui-stage-00000000000000bb-x-Notes.app";
    for scratch in [ended, other] {
        fs::create_dir_all(parent.join(scratch).join(PREVIOUS_OUTPUT)).expect("a scratch");
        fs::write(
            parent.join(scratch).join(PREVIOUS_OUTPUT).join("sentinel"),
            "old",
        )
        .expect("the earlier output");
        fs::write(parent.join(format!("{scratch}.lock")), b"").expect("its lock");
    }
    let live = ".flui-stage-00000000000000cc-Notes.app";
    fs::create_dir(parent.join(live)).expect("a live scratch");
    let held = fs::File::create(parent.join(format!("{live}.lock"))).expect("a live lock");
    held.lock().expect("held");

    let work = Publication::begin(parent, "Notes.app", None).expect("work");
    assert_eq!(
        fs::read(parent.join("Notes.app/sentinel")).expect("put back"),
        b"old"
    );
    assert!(
        work.told.len() == 1 && work.told[0].contains("is put back from"),
        "{:?}",
        work.told
    );
    assert!(!parent.join(ended).exists());
    assert!(!parent.join(format!("{ended}.lock")).exists());
    assert!(parent.join(live).exists(), "a live build's scratch stays");
    assert!(
        parent.join(other).exists(),
        "another output's scratch stays"
    );
    drop(work);
    drop(held);

    // The live build has ended, and an output is at the path: its scratch
    // goes and the output stays.
    let work = Publication::begin(parent, "Notes.app", None).expect("work");
    assert!(work.told.is_empty(), "{:?}", work.told);
    assert!(!parent.join(live).exists());
    assert_eq!(
        fs::read(parent.join("Notes.app/sentinel")).expect("kept"),
        b"old"
    );

    assert_eq!(
        scratch_of(&format!("{ended}.lock"), "Notes.app"),
        Some(ended)
    );
    assert_eq!(scratch_of(&format!("{other}.lock"), "Notes.app"), None);
    assert_eq!(
        scratch_of(ended, "Notes.app"),
        None,
        "a scratch is not a lock"
    );
    assert_eq!(
        scratch_of(".flui-stage-zz000000000000aa-Notes.app.lock", "Notes.app"),
        None
    );
}

/// A scratch that cannot be removed when the build ends is reported, and
/// its lock stays for the next build of the output to remove it.
#[test]
fn a_scratch_that_cannot_be_removed_is_reported() {
    let dir = tempfile::tempdir().expect("temp");
    let mut work = Publication::begin(dir.path(), "Notes.app", None).expect("work");
    let scratch = work.path().to_path_buf();
    work.end(|scratch| {
        let _ = scratch.keep();
        Err(std::io::Error::other("busy"))
    });
    assert!(
        work.told.len() == 1
            && work.told[0].contains("could not be removed (busy)")
            && work.told[0].contains(scratch.to_str().expect("path")),
        "{:?}",
        work.told
    );
    drop(work);
    assert!(scratch.exists());
    let next = Publication::begin(dir.path(), "Notes.app", None).expect("next");
    assert!(!scratch.exists(), "the next build removes it");
    drop(next);
    assert_eq!(entries_but(dir.path(), ""), Vec::<String>::new());
}
