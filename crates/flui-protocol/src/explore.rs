//! What the tool that started the app does when a client asks it to look for what nobody tried
//! (`app.explore`, ADR-0238 §10).
//!
//! An exploration starts the application afresh many times over and plays input into it, so it is
//! no method of a running app: `flui run` serves it at the run endpoint its session file names,
//! builds what the sources say now and explores processes of its own, not the app the client is
//! connected to.

use std::time::Duration;

use crate::audit::{AuditRule, NotChecked};
use crate::emulation::TextScale;
use crate::locator::Locator;

/// The longest a client may have an application explored, in seconds.
pub const MAX_SECONDS: u32 = 600;

/// How long an application is explored where the client does not say, in seconds.
pub const DEFAULT_SECONDS: u32 = 30;

/// For how many seconds a failure found is shortened at most, once the search has ended.
pub const SHORTENING_SECONDS: u32 = 60;

/// The most locators of what is left alone.
pub const MAX_AVOIDED: usize = 32;

/// The most steps a report lists as those nothing came of.
pub const MAX_SILENT: usize = 16;

/// The most operations refused with all their values an [`ExploreReport`] names.
pub const MAX_REFUSED: usize = 16;

/// The most defects of screens an [`ExploreReport`] names.
pub const MAX_DEFECTS: usize = 32;

/// The longest way to a defect a [`ScreenDefect`] tells.
pub const MAX_STEPS_TO_A_DEFECT: usize = 16;

/// `app.explore`: use the application as somebody would who tries everything, until something goes
/// wrong in it.
///
/// `{"seconds": 60, "avoid": [{"role": "button", "name": "Sign out"}]}`.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ExploreParams {
    /// For how many seconds to look: 30 when absent, at most 600. The answer takes longer, by the build
    /// before and by the shortening of a failure found, a minute at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    #[cfg_attr(feature = "schemars", schemars(range(min = 1, max = MAX_SECONDS)))]
    pub seconds: Option<u32>,
    /// What to choose the steps from: an application that does the same for the same input is
    /// explored the same way again, and another way from another seed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub seed: u64,
    /// Press keys alone, as a person who uses no pointer does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub keyboard: bool,
    /// What is left alone, and all within it: elements by what they say of themselves, not by where
    /// they stand.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "avoided"
        )
    )]
    #[cfg_attr(feature = "schemars", schemars(length(max = MAX_AVOIDED)))]
    pub avoid: Vec<Locator>,
}

impl ExploreParams {
    /// For how long to look.
    #[must_use]
    pub fn looks_for(&self) -> Duration {
        Duration::from_secs(self.seconds.unwrap_or(DEFAULT_SECONDS).into())
    }

    /// How long the answer takes once the application is built: the search and the shortening of what it
    /// found, but for the step, or the start of the application, under way at the end of either.
    #[must_use]
    pub fn holds_for(&self) -> Duration {
        self.looks_for() + Duration::from_secs(SHORTENING_SECONDS.into())
    }
}

/// The locators of what is left alone, read up to [`MAX_AVOIDED`].
#[cfg(feature = "serde")]
pub(crate) fn avoided<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Locator>, D::Error> {
    crate::bounded::at_most::<D, Locator, MAX_AVOIDED>(deserializer, "locators")
}

/// What an exploration saw and found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ExploreReport {
    /// What the steps were chosen from.
    pub seed: u64,
    /// The steps taken.
    pub steps: u32,
    /// How often the application was started.
    pub launches: u32,
    /// The different screens seen.
    pub screens: u32,
    /// The different places of the application's code that ran: handlers, keys, signals and marks.
    pub places: u32,
    /// What went wrong; nothing when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub found: Option<FoundFailure>,
    /// Steps nothing came of: a control that says it can be pressed, and does nothing. At most
    /// [`MAX_SILENT`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub silent: Vec<String>,
    /// Operations the application refused with all the values they were given, though each lay within what it says
    /// the operation takes. At most [`MAX_REFUSED`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub refused: Vec<String>,
    /// How many looks at a screen `audit.screen` answered: with none, that no defect is named says nothing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub audits: u32,
    /// What is wrong with the screens it came by, by the rules of `audit.screen`, each kind of defect
    /// once, in the order they were come upon, those only larger text shows last. At most [`MAX_DEFECTS`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub defects: Vec<ScreenDefect>,
    /// The kinds of defect past [`MAX_DEFECTS`], counted and not named.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub more_defects: u32,
    /// The audits it did not answer, a line for those of the screens as they are and one for those with larger
    /// text, each with why.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub unanswered: Vec<String>,
    /// The rules that did not run on some screen, or not over all of it, each with why it was so first: that such
    /// a rule names no defect is not that there is none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub not_checked: Vec<NotChecked>,
    /// The most findings one audit counted and did not carry: with any, a kind of defect may be missing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub truncated: u32,
    /// Why it ended before its time did.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub cut_short: Option<String>,
}

/// Something that went wrong in the application, and the shortest way there that was found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundFailure {
    /// What went wrong, with the place in the application's code where it is known.
    pub what: String,
    /// What to do to a fresh start of the application to see it, a line for each step, 50 at most.
    pub steps: Vec<String>,
    /// How many steps come after those.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub more_steps: u32,
    /// Whether it needs each of the steps: leaving out any one of them lost it.
    pub is_minimal: bool,
    /// How many of `runs` the steps failed in the same way: fewer than all is an application that
    /// does not do the same every time.
    pub failed: u32,
    /// How often the steps were done again; 0 when the time for it was spent.
    pub runs: u32,
    /// The same as the source of a Rust test for the application's package, which fails until the
    /// failure is mended; it needs `flui-driver` as a dev-dependency. Absent where the steps cannot be written
    /// as one, or it is longer than 32 KiB: `flui drive explore` writes a test of any length to a file.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub test: Option<String>,
}

/// Something wrong with a screen that nothing failed on: what one rule says of the elements it finds, told
/// once however many screens show it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ScreenDefect {
    /// The rule broken.
    pub rule: AuditRule,
    /// What is wrong, as the first finding of the kind says it.
    pub detail: String,
    /// The element of that finding, where the application tells it from others.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub element: Option<String>,
    /// The most elements one screen showed it on, of the findings an audit carries.
    pub elements: u32,
    /// What to do to a fresh start of the application to come to it, a line for each step: none where it
    /// opens with it. Absent past [`MAX_STEPS_TO_A_DEFECT`] of them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub steps: Option<Vec<String>>,
    /// How many times its size the text had: one of the steps set it. Absent where the application shows it as
    /// it is.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_scale: Option<TextScale>,
    /// Whether a fresh start of the application showed it again by those steps. Where not, they are all that was
    /// done before it was seen, and may not do.
    pub is_seen_again: bool,
}

impl ScreenDefect {
    /// The defect `rule` finds and words as `detail`, on one element, on the screen the application opens
    /// with.
    #[must_use]
    pub fn new(rule: AuditRule, detail: impl Into<String>) -> Self {
        Self {
            rule,
            detail: detail.into(),
            element: None,
            elements: 1,
            steps: Some(Vec::new()),
            text_scale: None,
            is_seen_again: true,
        }
    }
}
