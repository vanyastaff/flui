//! Which files the runs of a watch write themselves, and which a person saved.
//!
//! No system tells who wrote a file. A run's own file that is taken for a save starts a run, which
//! writes it again, and so on for good; a save that is taken for a run's own is lost. So each file is
//! judged by what it is and by when it changed:
//!
//! - A source that is there is a person's at any time, and ends the run it comes in. A source that the
//!   runs write with another content each time so starts them for ever, as it has cargo build for ever.
//! - Any other file that changes in a run, or right after it, may be either. It starts one run more, and
//!   one that changes in or after that run too is the runs' own.
//! - A new file has a new name, which may be another in each run. One that comes in a run is the run's
//!   own if nothing is built of it, for it has no reader yet, or if the run before made one too.
//! - Once the runs are over for a while, a file is a person's, whatever it was before.
//!
//! What is taken for the runs' own is told, so that a person whose save it was can save again.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::SystemTime;

use super::sources::{Change, Saved};

/// The files that changed since a person last did something.
#[derive(Debug, Default)]
pub(super) struct OwnFiles {
    /// Those that started this run, though it is not known that a person saved them.
    suspects: BTreeSet<PathBuf>,
    /// Those that changed while this run went on.
    changed: BTreeSet<PathBuf>,
    /// The runs' own.
    own: BTreeSet<PathBuf>,
    /// Those of them that are not told yet.
    untold: BTreeSet<PathBuf>,
}

impl OwnFiles {
    /// Takes up what changed while a run goes on: adds to `left` what the next one is for. Whether a
    /// person did it, which ends this run.
    pub(super) fn change_in_run(&mut self, change: Change, left: &mut Change) -> bool {
        let mut is_a_persons = false;
        for (file, saved) in change.files {
            is_a_persons |= self.change_of(file, saved, left);
        }
        if is_a_persons {
            self.suspects.clear();
        }
        is_a_persons
    }

    /// The run is over, and the next one is for what is `left` of it.
    pub(super) fn end_run(&mut self, left: &Change) {
        if !left.is_empty() {
            self.suspects = left.files.keys().cloned().collect();
        }
    }

    pub(super) fn start_run(&mut self) {
        self.changed.clear();
    }

    /// What there is to run for after a change right after a run that `ended`.
    pub(super) fn change_after_run(&mut self, change: Change, ended: SystemTime) -> Change {
        let mut left = Change::default();
        let mut is_a_persons = false;
        for (file, saved) in change.files {
            // A system may tell of a file some time after it was written.
            if saved.written.is_some_and(|written| written < ended) {
                is_a_persons |= self.change_of(file, saved, &mut left);
            } else if saved.is_built || saved.is_new {
                is_a_persons = true;
                self.own.remove(&file);
                left.files.insert(file, saved);
            } else if self.own.contains(&file) || self.suspects.contains(&file) {
                // A log goes on for a moment. What did not change in the run may well be a save.
                if !self.changed.contains(&file) {
                    self.untold.insert(file.clone());
                }
                self.own.insert(file);
            } else {
                left.files.insert(file, saved);
            }
        }
        if is_a_persons {
            self.suspects.clear();
        } else {
            self.end_run(&left);
        }
        left
    }

    /// A person saved the files of `change`, or asked for something: no run goes on, nor did a moment
    /// ago.
    pub(super) fn change_by_person(&mut self, change: &Change) {
        self.suspects.clear();
        self.own.retain(|file| !change.files.contains_key(file));
    }

    /// The files taken for the runs' own since this was last asked.
    pub(super) fn take_untold(&mut self) -> BTreeSet<PathBuf> {
        std::mem::take(&mut self.untold)
    }

    /// Takes up `file`, which was `saved` while a run went on. Whether a person did it.
    fn change_of(&mut self, file: PathBuf, saved: Saved, left: &mut Change) -> bool {
        self.changed.insert(file.clone());
        if self.own.contains(&file) {
            return false;
        }
        if let Some(earlier) = left.files.get_mut(&file) {
            let is_of_the_project = earlier.is_of_the_project || saved.is_of_the_project;
            *earlier = Saved {
                is_of_the_project,
                ..saved
            };
            return false;
        }
        let is_there = saved.written.is_some();
        let is_suspect = self.suspects.contains(&file);
        let is_own = if saved.is_new {
            !saved.is_built || !self.suspects.is_empty()
        } else {
            // Of a source, the end alone: what a run makes it may take away.
            is_suspect && !(saved.is_built && is_there)
        };
        if is_own {
            self.untold.insert(file.clone());
            self.own.insert(file);
            return false;
        }
        let is_a_persons = saved.is_built && !saved.is_new;
        left.files.insert(file, saved);
        is_a_persons
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use super::{Change, OwnFiles, Saved};

    /// What happens to a file.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Of {
        Made,
        Written,
        Deleted,
    }
    use Of::{Deleted, Made, Written};

    const NONE: [&str; 0] = [];

    /// When the runs of these tests end.
    fn ended() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(100)
    }

    /// `files` as they changed, a second before the end of the run or after it.
    fn change(files: &[(&str, Of)], is_after: bool) -> Change {
        let second = Duration::from_secs(1);
        let at = if is_after {
            ended() + second
        } else {
            ended() - second
        };
        let files = files.iter().map(|&(file, of)| {
            let saved = Saved {
                path: PathBuf::from(file),
                package: Some("app".to_owned()),
                is_built: Path::new(file).extension().is_some_and(|of| of == "rs"),
                is_new: of == Made,
                written: (of != Deleted).then_some(at),
                is_of_the_project: of != Written,
            };
            (PathBuf::from(file), saved)
        });
        Change {
            files: files.collect(),
        }
    }

    /// The names of the files in `change`.
    fn names(change: &Change) -> Vec<&str> {
        let names = change.files.keys().map(|file| file.to_str());
        names.map(|name| name.expect("a name")).collect()
    }

    /// A run in which `batches` change, one after the other: whether a person ended it, and what the next
    /// one is for.
    fn run(own: &mut OwnFiles, batches: &[&[(&str, Of)]]) -> (bool, Vec<String>) {
        own.start_run();
        let mut left = Change::default();
        let is_ended = batches
            .iter()
            .any(|files| own.change_in_run(change(files, false), &mut left));
        if !is_ended {
            own.end_run(&left);
        }
        (
            is_ended,
            names(&left).into_iter().map(str::to_owned).collect(),
        )
    }

    /// What there is to run for after `files` changed right after a run.
    fn after(own: &mut OwnFiles, files: &[(&str, Of)]) -> Vec<String> {
        let left = own.change_after_run(change(files, true), ended());
        names(&left).into_iter().map(str::to_owned).collect()
    }

    fn untold(own: &mut OwnFiles) -> Vec<String> {
        let untold = own.take_untold().into_iter();
        untold.map(|file| file.display().to_string()).collect()
    }

    #[test]
    fn a_source_that_is_there_is_a_persons_at_any_time() {
        let mut own = OwnFiles::default();
        for _ in 0..3 {
            let saved = run(&mut own, &[&[("a.rs", Written)]]);
            assert_eq!(saved, (true, vec!["a.rs".to_owned()]));
            assert_eq!(after(&mut own, &[("a.rs", Written)]), ["a.rs"]);
        }
        assert!(run(&mut own, &[&[("a.rs", Deleted)]]).0);
        assert_eq!(untold(&mut own), NONE);
    }

    #[test]
    fn a_file_that_changes_in_two_runs_is_theirs() {
        let mut own = OwnFiles::default();
        assert_eq!(
            run(&mut own, &[&[("log", Written)]]),
            (false, vec!["log".to_owned()])
        );
        assert_eq!(untold(&mut own), NONE);
        assert_eq!(run(&mut own, &[&[("log", Written)]]), (false, Vec::new()));
        assert_eq!(untold(&mut own), ["log"]);
        // What the last run said, and the runs from here on.
        assert_eq!(after(&mut own, &[("log", Written)]), NONE);
        assert_eq!(run(&mut own, &[&[("log", Written)]]), (false, Vec::new()));
        assert_eq!(untold(&mut own), NONE);
    }

    #[test]
    fn a_file_that_changes_after_two_runs_is_theirs_and_is_told_each_time() {
        let mut own = OwnFiles::default();
        run(&mut own, &[]);
        assert_eq!(after(&mut own, &[("late", Written)]), ["late"]);
        for _ in 0..2 {
            run(&mut own, &[]);
            assert_eq!(after(&mut own, &[("late", Written)]), NONE);
            assert_eq!(untold(&mut own), ["late"]);
        }
    }

    #[test]
    fn a_file_is_a_persons_again_once_it_changes_outside_the_runs() {
        let mut own = OwnFiles::default();
        for _ in 0..2 {
            run(&mut own, &[&[("data", Written)]]);
        }
        own.change_by_person(&change(&[("data", Written)], true));
        assert_eq!(run(&mut own, &[&[("data", Written)]]).1, ["data"]);
    }

    #[test]
    fn files_that_change_in_one_run_each_are_all_a_persons() {
        let mut own = OwnFiles::default();
        for file in ["a", "b", "c"] {
            assert_eq!(run(&mut own, &[&[(file, Written)]]).1, [file]);
        }
    }

    /// A package a test makes, changes and takes away again, under another name in each run.
    #[test]
    fn sources_a_run_makes_start_one_run_more() {
        let mut own = OwnFiles::default();
        assert_eq!(
            run(
                &mut own,
                &[
                    &[("1.rs", Made)],
                    &[("1.rs", Written)],
                    &[("1.rs", Deleted)]
                ]
            ),
            (false, vec!["1.rs".to_owned()])
        );
        assert_eq!(
            run(
                &mut own,
                &[
                    &[("2.rs", Made)],
                    &[("2.rs", Written)],
                    &[("2.rs", Deleted)]
                ]
            ),
            (false, Vec::new())
        );
        assert_eq!(untold(&mut own), ["2.rs"]);
        // Told of only now, though the run did it.
        let late = own.change_after_run(change(&[("3.rs", Made)], false), ended());
        assert!(late.is_empty());
    }

    /// A source a person makes while tests run is theirs once they write on.
    #[test]
    fn a_source_a_person_makes_and_writes_on_is_theirs() {
        let mut own = OwnFiles::default();
        assert_eq!(
            run(&mut own, &[&[("new.rs", Made)]]),
            (false, vec!["new.rs".to_owned()])
        );
        assert_eq!(
            run(&mut own, &[&[("new.rs", Written)]]),
            (true, vec!["new.rs".to_owned()])
        );
        run(&mut own, &[&[("data", Written)]]);
        run(&mut own, &[&[("other.rs", Made)]]);
        assert_eq!(untold(&mut own), ["other.rs"]);
        assert_eq!(after(&mut own, &[("other.rs", Written)]), ["other.rs"]);
    }

    /// A target that is new is so however often its file is saved until the next run.
    #[test]
    fn a_source_made_and_saved_in_one_run_is_still_a_new_one() {
        let mut own = OwnFiles::default();
        own.start_run();
        let mut left = Change::default();
        for of in [Made, Written] {
            assert!(!own.change_in_run(change(&[("new.rs", of)], false), &mut left));
        }
        assert!(left.is_of_the_project());
    }

    #[test]
    fn a_new_file_is_a_persons_after_a_run_and_the_runs_in_it() {
        let mut own = OwnFiles::default();
        assert_eq!(run(&mut own, &[&[("1.txt", Made)]]), (false, Vec::new()));
        assert_eq!(untold(&mut own), ["1.txt"]);
        for (file, in_the_run) in [("2.txt", "2.rs"), ("3.txt", "3.rs"), ("4.rs", "5.rs")] {
            assert_eq!(after(&mut own, &[(file, Made)]), [file]);
            // The run it starts is the first that makes something, as after any save.
            assert_eq!(run(&mut own, &[&[(in_the_run, Made)]]).1, [in_the_run]);
        }
        let late = own.change_after_run(change(&[("6.txt", Made)], false), ended());
        assert!(late.is_empty());
    }
}
