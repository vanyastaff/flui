//! What the tool that started the app does when a client asks it what is wrong with the application and
//! where it is slow (`app.check`, ADR-0238 §10).
//!
//! A check is an exploration ([`crate::explore`]) that also measures: what each step cost, what an audit
//! says of the screen it led to, and what the ways there and back leave on the heap. `flui run` serves it
//! as it serves `app.explore`, over a build and processes of its own.

use std::time::Duration;

use crate::explore::{DEFAULT_SECONDS, FoundFailure};
use crate::locator::Locator;
use crate::timeline::WorkKind;

/// The most failures a check looks for.
pub const MAX_FAILURES: u32 = 5;

/// For how many seconds each failure found is shortened at most. The search does not lose that time.
pub const SHORTENING_SECONDS: u32 = 20;

/// The most entries of a list of a [`CheckReport`].
pub const MAX_LISTED: usize = 8;

/// `app.check`: use the application as somebody would who tries everything, and say what is wrong with it.
///
/// `{"seconds": 45, "avoid": [{"role": "button", "name": "Sign out"}]}`.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckParams {
    /// For how many seconds to look: 30 when absent, at most 600. The answer takes longer: by the build before,
    /// by as long again at most to repeat the ways there and back, and by up to 20 seconds for each failure
    /// found, to shorten it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    #[cfg_attr(feature = "schemars", schemars(range(min = 1, max = crate::explore::MAX_SECONDS)))]
    pub seconds: Option<u32>,
    /// What to choose the steps from: an application that does the same for the same input is checked the
    /// same way again, and another way from another seed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub seed: u64,
    /// Drop the earlier check it would be held against, and hold later ones against this if it goes on to its
    /// end: for a state to go on from though it is worse than before.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub afresh: bool,
    /// What is left alone, and all within it: elements by what they say of themselves, not by where
    /// they stand.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::explore::avoided"
        )
    )]
    #[cfg_attr(feature = "schemars", schemars(length(max = crate::explore::MAX_AVOIDED)))]
    pub avoid: Vec<Locator>,
}

impl CheckParams {
    /// For how long to look, and for how long again at most to repeat the ways there and back.
    #[must_use]
    pub fn looks_for(&self) -> Duration {
        Duration::from_secs(self.seconds.unwrap_or(DEFAULT_SECONDS).into())
    }

    /// How long the answer takes at most once the application is built, but for the step, or the start of the
    /// application, under way at the end of each part.
    #[must_use]
    pub fn holds_for(&self) -> Duration {
        self.looks_for() * 2 + Duration::from_secs((MAX_FAILURES * SHORTENING_SECONDS).into())
    }
}

/// How an application did in a check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CheckVerdict {
    /// A failure was found, whatever the score.
    #[default]
    Failing,
    /// A score under 50.
    Critical,
    /// A score from 50.
    NeedsWork,
    /// A score from 90.
    Good,
}

/// One part of a check's score.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckPart {
    /// The points it earned.
    pub earned: u8,
    /// The points it could earn; 0 where it could not be judged, and it then weighs nothing.
    pub of: u8,
    /// What it was judged by.
    pub says: String,
    /// What else a reader of it should know.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub notes: Vec<String>,
}

/// A step whose frames ran late.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LateStep {
    /// What it did, after the steps before it that the app was not waited for.
    pub action: String,
    /// The time its frames ran past their refresh periods, summed, in milliseconds.
    pub late_ms: f64,
    /// Its longest frame, in milliseconds.
    pub worst_ms: f64,
    /// What its longest frame spent the most time of its own on: a build, a layout, a paint or another part
    /// of the work on one type.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub longest: Option<CheckedWork>,
    /// The view whose builds took the longest in it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub view: Option<CheckedView>,
}

/// The work that a check names as what kept a frame.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckedWork {
    /// What was done.
    pub kind: WorkKind,
    /// The type of the view that was built, or of the render object.
    pub name: String,
    /// Where the view is created, `src/lib.rs:46:26`, in a build that keeps it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
    /// How long it took in that frame, without the work it held, in milliseconds.
    pub ms: f64,
}

impl CheckedWork {
    /// `kind` on `name`, which took `ms` milliseconds.
    #[must_use]
    pub fn new(
        kind: WorkKind,
        name: impl Into<String>,
        created_at: Option<String>,
        ms: f64,
    ) -> Self {
        Self {
            kind,
            name: name.into(),
            created_at,
            ms,
        }
    }
}

/// A view of the application that a check names.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckedView {
    /// The view's name.
    pub view: String,
    /// Where it is created, `src/lib.rs:46:26`, in a build that keeps it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
    /// The time its builds took, in milliseconds.
    pub ms: f64,
}

/// A view that built again and again because its parent did, and was never skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SkippableView {
    /// The view's name.
    pub view: String,
    /// Where it is created, `src/lib.rs:46:26`, in a build that keeps it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub created_at: Option<String>,
    /// Its builds that had its parent's build for a cause.
    pub builds: u64,
    /// What lets it be skipped.
    pub how: String,
}

/// A defect of the screens: what one rule of `audit.screen` says, in one wording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckedDefect {
    /// The rule broken.
    pub rule: String,
    /// What is wrong, and what mends it.
    pub detail: String,
    /// The step after which it first showed; 0 for the screen the application opens with.
    pub first_step: u32,
    /// The most elements that showed it at once.
    pub elements: u32,
}

/// What is new since an earlier check of this run that was asked for alike: the last that was no worse than the
/// one it was held against itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SinceCheck {
    /// The earlier check's score.
    pub score: u8,
    /// Whether this one found a failure, a kind of defect or a way that keeps memory the earlier had not.
    pub is_worse: bool,
    /// What is new, what was not seen this time, and what the two cannot be compared in, a line each. What
    /// was not seen may be there still: two checks need not reach the same screens.
    pub says: Vec<String>,
}

/// What a check found, the heaviest first in each list. A list has [`MAX_LISTED`] entries at most, and
/// [`omitted`](Self::omitted) counts the rest but for the costliest views, a choice among all there are.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckReport {
    /// From 0 to 100, over the parts that could be judged.
    pub score: u8,
    /// How the application did.
    pub verdict: CheckVerdict,
    /// What the failures cost.
    pub failures: CheckPart,
    /// What the late frames cost.
    pub speed: CheckPart,
    /// What the defects of the screens cost.
    pub screen: CheckPart,
    /// What the ways there and back that keep memory cost.
    pub memory: CheckPart,
    /// The steps taken.
    pub steps: u32,
    /// The different screens seen.
    pub screens: u32,
    /// What went wrong, each with the steps to it and a test.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub found: Vec<FoundFailure>,
    /// The ways there and back that leave more on the heap every time, with the bytes.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub leaks: Vec<String>,
    /// The steps whose frames ran late.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub late_steps: Vec<LateStep>,
    /// The views whose builds took the longest over the whole check.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub costliest_views: Vec<CheckedView>,
    /// The application's views that could be skipped and are not.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub could_skip: Vec<SkippableView>,
    /// What is wrong with the screens.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub defects: Vec<CheckedDefect>,
    /// Steps nothing came of: a control that says it can be pressed, and does nothing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub silent: Vec<String>,
    /// How many entries the lists leave out, all together, but for `costliest_views`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub omitted: u32,
    /// Why it ended before its time did.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub cut_short: Option<String>,
    /// What is new since the last check of this run that was asked for with the same parameters, went on to its end
    /// and was not worse than the one it was held against itself. Absent where there is none: a check that
    /// stopped at its failures is not kept, and a note of `failures` says so.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<SinceCheck>,
}
