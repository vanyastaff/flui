//! What a test's run on broken code says of the test.

use std::fmt;
use std::path::Path;
use std::process::Output;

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
    /// The test passed: it does not hold what its comment says.
    Unnoticed,
    /// The test passed and said that it left something out, for want of what this machine lacks
    /// (`skipped: no input-desktop`): a machine that has it can tell.
    Unchecked(String),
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

    /// Whether the test showed that it does not work, or nothing did.
    #[must_use]
    pub const fn is_fault(&self) -> bool {
        !self.is_proof() && !matches!(self, Self::Unchecked(_))
    }

    /// Of `run`, which ran `test` for `site`.
    pub(crate) fn of(run: &Output, package: &Path, site: &Site, test: &str) -> Self {
        // cargo-nextest's documented exit codes (`nextest_metadata::NextestExitCode`).
        match run.status.code() {
            Some(0) => skipped(run).map_or(Self::Unnoticed, Self::Unchecked),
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

/// What the tests of `run` said they left out: the lines `testing::capability` prints, which a run
/// with [`SHOWN`](crate::tree::SHOWN) repeats of a test that passed.
fn skipped(run: &Output) -> Option<String> {
    let said = String::from_utf8_lossy(&run.stderr);
    let lines: Vec<&str> = (said.lines().map(str::trim))
        .filter(|line| line.starts_with("skipped: "))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (word, output) = match self {
            Self::Noticed => ("noticed", None),
            Self::NoticedElsewhere => ("noticed, though the case itself shows no panic", None),
            Self::Unnoticed => ("NOT NOTICED: the test passes on broken code", None),
            Self::Unchecked(why) => ("not checked here", Some(why)),
            Self::DoesNotBuild(output) => ("the broken code does not build", Some(output)),
            Self::NoTest => ("no such test ran", None),
            Self::Unknown(output) => ("cargo nextest could not say", Some(output)),
        };
        f.write_str(word)?;
        output.map_or(Ok(()), |output| write!(f, "\n{output}"))
    }
}
