//! The goldens of a run: what a frame that a test holds against its picture comes to (ADR-0400 §6),
//! and what the run says of them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use console::style;
use serde::Serialize;

use crate::error::{CliError, CliResult, ResultExt};
use crate::runner::CargoCommand;
use crate::ui;

/// Takes each frame as its reference (`flui_painting::pixels::GoldenRun`).
const BLESS: &str = "FLUI_BLESS";
/// Fails a frame that cannot be verified.
const REQUIRE: &str = "FLUI_REQUIRE_GOLDENS";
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
}

/// What the goldens of a run came to.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct Told {
    matching: usize,
    blessed: Vec<PathBuf>,
    differing: Vec<PathBuf>,
    unverified: Vec<PathBuf>,
}

impl Goldens {
    /// Kept in `directory`, which is made.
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
        Ok(Self { policy, log })
    }

    /// `cargo`, whose tests hold their frames as the policy says.
    pub(super) fn held(&self, cargo: CargoCommand) -> CargoCommand {
        let cargo = DRAWN_ALIKE
            .into_iter()
            .filter(|(variable, _)| std::env::var_os(variable).is_none())
            .fold(cargo, |cargo, (variable, value)| cargo.env(variable, value))
            .env(LOG, self.log.path());
        match self.policy {
            GoldenPolicy::Verified => cargo,
            // The variable of an earlier bless would take the pictures that are to be verified.
            GoldenPolicy::Required => cargo.env(REQUIRE, "1").without_env(BLESS),
            GoldenPolicy::Blessed => cargo.env(BLESS, "1"),
        }
    }

    /// Says what the goldens came to, their paths from `directory`. Where no test held one, only a
    /// run that `passed` says so, to the user who asked for them.
    ///
    /// # Errors
    ///
    /// What the tests wrote cannot be read.
    pub(super) fn report(&self, directory: &Path, passed: bool) -> CliResult<()> {
        let log = std::fs::read_to_string(self.log.path())
            .map_err(|error| CliError::command_failed(format!("the goldens: {error}"), None))?;
        let told = Told::of(&log, directory);
        if told == Told::default() {
            if passed && self.policy != GoldenPolicy::Verified {
                let _ = ui::warning(
                    "No test held a golden. `t.settle().golden(&goldens!(), \"name\")` holds one, \
                     with the feature `golden` of flui",
                );
            }
            return Ok(());
        }
        ui::emit("test.goldens", &told);
        let _ = ui::info(told.line());
        let groups = [
            ("taken", &told.blessed),
            ("differs", &told.differing),
            ("not verified", &told.unverified),
        ];
        for (what, paths) in groups {
            for path in paths {
                let _ = ui::info(format!("  {what}: {}", style(path.display()).cyan()));
            }
        }
        if !told.unverified.is_empty() {
            let _ = ui::info(
                "  This machine has not the adapter that `goldens.toml` beside a picture names. \
                 To take the pictures on this machine instead, delete that file and run \
                 `flui test --bless`",
            );
        }
        Ok(())
    }
}

impl Told {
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
                "blessed" => told.blessed.push(path),
                "differs" => told.differing.push(path),
                // A word of a later flui is not one that verified the frame.
                _ => told.unverified.push(path),
            }
        }
        told
    }

    /// `Goldens: 3 match, 1 differs`, with no word of what there is none of.
    fn line(&self) -> String {
        let counts = [
            (self.matching, "match", "matches"),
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
                   unchanged\t/app/tests/goldens/b.png\n\
                   differs\t/app/tests/goldens/e.png\n";
        let told = Told::of(log, Path::new("/app"));
        assert_eq!(
            told,
            Told {
                matching: 2,
                blessed: vec!["tests/goldens/c.png".into()],
                differing: vec!["tests/goldens/e.png".into()],
                unverified: vec!["/other/d.png".into()],
            }
        );
        assert_eq!(
            told.line(),
            "Goldens: 2 match, 1 taken, 1 differs, 1 not verified"
        );
    }
}
