//! What a test's run on broken code says of the test.

use std::fmt;
use std::path::Path;
use std::process::{ExitCode, Output};

use crate::scan::Site;
use crate::tree::tail;

/// What became of one break.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verdict {
    /// The test failed, as its comment says.
    Noticed,
    /// The test that runs the case failed, and no panic it printed stands in the case itself: the
    /// case that failed may be another.
    NoticedElsewhere,
    /// The test ended early for want of a capability (`testing::capability`).
    Skipped(String),
    /// The test passed: it does not hold what its comment says.
    Unnoticed,
    /// The broken code does not compile, so nothing ran.
    DoesNotBuild(String),
    /// No test of that name ran.
    NoTest,
    /// cargo-nextest ended in a way that says nothing of the test.
    Unknown(String),
}

impl Verdict {
    /// Whether the break shows that its test works.
    #[must_use]
    pub const fn is_proof(&self) -> bool {
        matches!(self, Self::Noticed | Self::NoticedElsewhere)
    }

    /// Whether the test ended early for want of a capability.
    #[must_use]
    pub const fn is_skipped(&self) -> bool {
        matches!(self, Self::Skipped(_))
    }

    /// Of `run`, which ran `test` for `site`.
    pub(crate) fn of(run: &Output, package: &Path, site: &Site, test: &str) -> Self {
        // cargo-nextest's documented exit codes (`nextest_metadata::NextestExitCode`).
        match run.status.code() {
            Some(0) if test == site.function => {
                skipped_in(run).map_or(Self::Unnoticed, Self::Skipped)
            }
            Some(0) => Self::Unnoticed,
            Some(100) if test == site.function => Self::Noticed,
            Some(100) => Self::of_a_case(&String::from_utf8_lossy(&run.stderr), package, site),
            Some(101) => Self::DoesNotBuild(tail(run)),
            Some(4) => Self::NoTest,
            _ => Self::Unknown(tail(run)),
        }
    }

    fn of_a_case(said: &str, package: &Path, site: &Site) -> Self {
        let file = package.join(&site.file);
        let file = file.to_string_lossy().replace('\\', "/");
        let is_in_the_site = said.lines().any(|line| {
            line.replace('\\', "/")
                .split_once(&format!("{file}:"))
                .and_then(|(_, place)| place.split(':').next()?.parse().ok())
                .is_some_and(|line: usize| site.lines.contains(&line))
        });
        if is_in_the_site {
            Self::Noticed
        } else {
            Self::NoticedElsewhere
        }
    }
}

/// What `testing::capability` printed when a standalone test ended early.
///
/// Any passing standalone test that wrote a `skipped: no ` line is taken as skipped, including one
/// that ran a fallback after `Capability::missing` or `tried`: a `Red-check:` belongs on a path
/// that runs without fallback, or fails when the capability is missing.
fn skipped_in(run: &Output) -> Option<String> {
    for bytes in [&run.stderr, &run.stdout] {
        let text = String::from_utf8_lossy(bytes);
        if let Some(line) = text
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("skipped: no "))
        {
            return Some(line.to_owned());
        }
    }
    None
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (word, output) = match self {
            Self::Noticed => ("noticed", None),
            Self::NoticedElsewhere => ("noticed, though the case itself shows no panic", None),
            Self::Skipped(why) => (why.as_str(), None),
            Self::Unnoticed => ("NOT NOTICED: the test passes on broken code", None),
            Self::DoesNotBuild(output) => ("the broken code does not build", Some(output)),
            Self::NoTest => ("no such test ran", None),
            Self::Unknown(output) => ("cargo nextest could not say", Some(output)),
        };
        f.write_str(word)?;
        output.map_or(Ok(()), |output| write!(f, "\n{output}"))
    }
}

/// Counts what a run found across its breaks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Breaks that a test failed on.
    pub proofs: usize,
    /// Breaks whose standalone test ended early for want of a capability.
    pub skipped: usize,
    /// Breaks that went unnoticed, did not compile, or ran no test.
    pub faults: usize,
}

impl Tally {
    /// Counts `verdict`, and answers whether it is a fault whose break is printed.
    pub fn record(&mut self, verdict: &Verdict) -> bool {
        if verdict.is_proof() {
            self.proofs += 1;
            false
        } else if verdict.is_skipped() {
            self.skipped += 1;
            false
        } else {
            self.faults += 1;
            true
        }
    }

    /// The process exit code for this tally.
    pub const fn exit_code(self) -> ExitCode {
        if self.faults == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

impl fmt::Display for Tally {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.skipped == 0 {
            write!(f, "{} noticed, {} not", self.proofs, self.faults)
        } else {
            write!(
                f,
                "{} noticed, {} skipped, {} not",
                self.proofs, self.skipped, self.faults
            )
        }
    }
}
