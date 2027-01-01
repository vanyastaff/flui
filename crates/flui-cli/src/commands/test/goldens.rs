//! The goldens of a run: what a frame that a test holds against its picture comes to (ADR-0400 §6),
//! and what the run says of them.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use console::style;
use flui_driver::references;
use serde::Serialize;
use serde_json::json;

use super::programs::{Program, Project};
use super::review::counted;
use crate::error::{CliError, CliResult, ResultExt};
use crate::runner::CargoCommand;
use crate::ui;

/// Names the policy to `flui_painting::pixels::GoldenRun`, before the variables a shell may have
/// left set for `cargo test`.
const POLICY: &str = "FLUI_GOLDENS";
/// The file each hold adds a line to.
const LOG: &str = "FLUI_GOLDENS_LOG";

/// How Mesa's software adapter draws the same bytes on every machine: by one thread, and by code for
/// vectors of one width. A value the caller set stays.
const DRAWN_ALIKE: [(&str, &str); 2] = [("LP_NUM_THREADS", "1"), ("LP_NATIVE_VECTOR_WIDTH", "256")];

/// What a run asks of the frames its tests hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoldenPolicy {
    /// A frame that differs fails its test, and one that this machine cannot verify does not.
    Verified,
    /// Each frame is verified, or its test fails.
    Required,
    /// A frame that differs from its reference, or has none, becomes it.
    Blessed,
}

/// The record of one run's goldens, which is gone with it.
#[derive(Debug)]
pub(super) struct Goldens {
    policy: GoldenPolicy,
    log: tempfile::NamedTempFile,
    /// Where what differs waits for a review.
    store: PathBuf,
}

/// The log of one test's process, beside that of its run: what the test could not verify is told of the test.
#[derive(Debug)]
pub(super) struct TestLog {
    of_the_run: PathBuf,
    its_own: tempfile::NamedTempFile,
}

impl TestLog {
    /// Has `command`, a process of `program`, write in a log of its own; `None` where the run keeps none, or no
    /// file can be made: the process writes in that of the run then, and is told of with the others.
    pub(super) fn of(program: &Program, command: &mut std::process::Command) -> Option<Self> {
        let of_the_run = PathBuf::from(program.variable(LOG)?);
        let its_own = tempfile::Builder::new()
            .prefix("goldens-")
            .tempfile_in(of_the_run.parent()?)
            .ok()?;
        command.env(LOG, its_own.path());
        Some(Self {
            of_the_run,
            its_own,
        })
    }

    /// Adds what the process wrote to the log of the run, in one write, and gives it back.
    pub(super) fn end(self) -> String {
        let said = std::fs::read(self.its_own.path()).unwrap_or_default();
        if !said.is_empty() {
            let added = (std::fs::OpenOptions::new().append(true))
                .open(&self.of_the_run)
                .and_then(|mut log| log.write_all(&said));
            if let Err(error) = added {
                ui::debug(format!("the goldens of a test are not counted: {error}"));
            }
        }
        String::from_utf8_lossy(&said).into_owned()
    }
}

/// The references that `log`, that of a test's process, says the test could not verify, from `directory`
/// where they are in it.
pub(super) fn unverified(log: &str, directory: &Path) -> Vec<PathBuf> {
    GoldenSummary::of(log, directory).unverified
}

/// What the goldens of a run came to.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct GoldenSummary {
    matching: usize,
    /// Drawn on another adapter than their references, and like them.
    alike: usize,
    blessed: Vec<PathBuf>,
    differing: Vec<PathBuf>,
    unverified: Vec<PathBuf>,
}

impl Goldens {
    /// Kept in cargo's `directory`, which is made, as what differs is.
    ///
    /// # Errors
    ///
    /// The file that cannot be made there.
    pub(super) fn try_in(directory: &Path, policy: GoldenPolicy) -> CliResult<Self> {
        let log = std::fs::create_dir_all(directory)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix("goldens-")
                    .tempfile_in(directory)
            })
            .context("failed to create a file for the goldens")?;
        Ok(Self {
            policy,
            log,
            store: references::store(directory),
        })
    }

    /// `cargo`, whose tests hold their frames as the policy says.
    pub(super) fn held(&self, cargo: CargoCommand) -> CargoCommand {
        let cargo = DRAWN_ALIKE
            .into_iter()
            .filter(|(variable, _)| std::env::var_os(variable).is_none())
            .fold(cargo, |cargo, (variable, value)| cargo.env(variable, value))
            .env(LOG, self.log.path())
            .env(references::VARIABLE, &self.store);
        match self.policy {
            GoldenPolicy::Verified => cargo,
            GoldenPolicy::Required => cargo.env(POLICY, "required"),
            GoldenPolicy::Blessed => cargo.env(POLICY, "blessed"),
        }
    }

    /// Says what the goldens of `project` came to, and what waits for a review, whichever run left it.
    /// Where no test held one, only a run that `passed` says so, to the user who asked for them.
    ///
    /// # Errors
    ///
    /// What the tests wrote cannot be read.
    pub(super) fn report(&self, project: &Project, passed: bool) -> CliResult<()> {
        let waiting = self.waiting(project);
        let log = std::fs::read_to_string(self.log.path())
            .map_err(|error| CliError::command_failed(format!("the goldens: {error}"), None))?;
        let told = GoldenSummary::of(&log, project.directory());
        if told != GoldenSummary::default() {
            told.say();
        } else if passed && self.policy != GoldenPolicy::Verified {
            let _ = ui::warning(
                "No test holds a result to a reference. `t.settle().golden(&goldens!(), \"name\")` holds a \
                 golden, with the feature `golden` of flui, and \
                 `t.settle().expect_layout(\"tests/layouts/name.jsonl\")` a layout",
            );
        }
        if waiting > 0 {
            let review = "flui test --review";
            ui::emit(
                "test.waiting",
                &json!({ "changes": waiting, "review": review }),
            );
            let _ = ui::info(format!("{}: {review}", counted(waiting)));
        }
        Ok(())
    }

    /// How many changes wait for the files of `project`, once what no one can want is cleared. A store that
    /// cannot be read costs the run this line, not its end.
    fn waiting(&self, project: &Project) -> usize {
        if !self.store.exists() {
            return 0;
        }
        let waiting = references::Pending::try_of(project.target_directory(), project.root())
            .and_then(|pending| {
                pending.clear()?;
                Ok(pending.changes()?.waiting.len())
            });
        waiting.unwrap_or_else(|error| {
            let _ = ui::warning(format!(
                "What waits in {} cannot be told: {error}",
                ui::path(&self.store)
            ));
            0
        })
    }
}

impl GoldenSummary {
    /// What the lines of `log` say. A test that was run again says so again, and its last word
    /// holds.
    fn of(log: &str, directory: &Path) -> Self {
        let last: BTreeMap<&str, &str> = log
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(outcome, path)| (path, outcome))
            .collect();
        let mut told = Self::default();
        for (path, outcome) in last {
            let path = Path::new(path);
            let path = path.strip_prefix(directory).unwrap_or(path).to_owned();
            match outcome {
                "matches" | "unchanged" => told.matching += 1,
                "alike" => told.alike += 1,
                "blessed" => told.blessed.push(path),
                "differs" => told.differing.push(path),
                // A word of a later flui is not one that verified the frame.
                _ => told.unverified.push(path),
            }
        }
        told
    }

    fn say(&self) {
        ui::emit("test.goldens", self);
        let _ = ui::info(self.line());
        let groups = [
            ("taken", &self.blessed),
            ("differs", &self.differing),
            ("not verified", &self.unverified),
        ];
        for (what, paths) in groups {
            for path in paths {
                let _ = ui::info(format!("  {what}: {}", style(path.display()).cyan()));
            }
        }
        if !self.unverified.is_empty() {
            let _ = ui::info(
                "  This machine has not the adapter that `goldens.toml` beside a picture names. \
                 To take the pictures on this machine instead, delete that file and run \
                 `flui test --bless`",
            );
        }
    }

    /// `Goldens: 3 match, 1 differs`, with no word of what there is none of.
    fn line(&self) -> String {
        let counts = [
            (self.matching, "match", "matches"),
            (self.alike, "look alike", "looks alike"),
            (self.blessed.len(), "taken", "taken"),
            (self.differing.len(), "differ", "differs"),
            (self.unverified.len(), "not verified", "not verified"),
        ];
        let said: Vec<String> = counts
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, many, one)| format!("{count} {}", if count == 1 { one } else { many }))
            .collect();
        format!("Goldens: {}", said.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_word_of_each_golden_is_told() {
        let log = "matches\t/app/tests/goldens/a.png\n\
                   differs\t/app/tests/goldens/b.png\n\
                   blessed\t/app/tests/goldens/c.png\n\
                   unverified\t/other/d.png\n\
                   alike\t/app/tests/goldens/f.png\n\
                   unchanged\t/app/tests/goldens/b.png\n\
                   differs\t/app/tests/goldens/e.png\n";
        let told = GoldenSummary::of(log, Path::new("/app"));
        assert_eq!(
            told,
            GoldenSummary {
                matching: 2,
                alike: 1,
                blessed: vec!["tests/goldens/c.png".into()],
                differing: vec!["tests/goldens/e.png".into()],
                unverified: vec!["/other/d.png".into()],
            }
        );
        assert_eq!(
            told.line(),
            "Goldens: 2 match, 1 looks alike, 1 taken, 1 differs, 1 not verified"
        );
    }
}
