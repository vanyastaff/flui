//! What a test run does with the files its tests hold something against: golden pictures and layouts.
//! One policy for every kind, so `flui test --bless` writes them all and says which.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The variable that makes a run bless.
pub const BLESS: &str = "FLUI_BLESS";
/// The variable that makes what a run cannot verify fail it.
pub const REQUIRE: &str = "FLUI_REQUIRE_GOLDENS";
/// The variable in which `flui test` names the policy, before either of those.
pub const POLICY: &str = "FLUI_GOLDENS";
/// The variable naming the file each hold adds a line to.
pub const LOG: &str = "FLUI_GOLDENS_LOG";

/// The policy of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReferenceRun {
    /// Whether what differs from its reference, or has none, becomes it.
    pub bless: bool,
    /// Whether what cannot be verified fails its test.
    pub require: bool,
    log: Option<PathBuf>,
}

impl ReferenceRun {
    /// The policy of this run, from its environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_vars(|name| std::env::var_os(name))
    }

    /// The policy `var` gives, as [`Self::from_env`] reads it from the environment.
    #[must_use]
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let policy = var(POLICY);
        let (bless, require) = match policy.as_deref().and_then(|policy| policy.to_str()) {
            Some("blessed") => (true, false),
            Some("required") => (false, true),
            _ => (var(BLESS).is_some(), var(REQUIRE).is_some()),
        };
        Self {
            bless,
            require,
            log: var(LOG).map(PathBuf::from),
        }
    }

    /// Adds the line of one hold to the run's log, in one write, as the tests of a run hold at once. A
    /// log that cannot be written costs the run its summary, not a test.
    pub fn log(&self, outcome: HoldOutcome, reference: &Path) {
        let Some(log) = &self.log else { return };
        let line = format!("{}\t{}\n", outcome.word(), reference.display());
        let added = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .and_then(|mut log| log.write_all(line.as_bytes()));
        if let Err(error) = added {
            tracing::debug!(log = %log.display(), %error, "the golden log was not written");
        }
    }
}

/// What holding something against its reference came to: the word its line in the log opens with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the words `flui test` reads, which a new one has to reach"
)]
pub enum HoldOutcome {
    /// It is as its reference.
    Matches,
    /// A bless found the reference equal and left it.
    Unchanged,
    /// It was written as its reference.
    Blessed,
    /// It differs from its reference.
    Differs,
    /// Drawn on another adapter than its reference, it looks like it.
    Alike,
    /// The run could not verify it.
    Unverified,
}

impl HoldOutcome {
    const fn word(self) -> &'static str {
        match self {
            Self::Matches => "matches",
            Self::Unchanged => "unchanged",
            Self::Blessed => "blessed",
            Self::Differs => "differs",
            Self::Alike => "alike",
            Self::Unverified => "unverified",
        }
    }
}
