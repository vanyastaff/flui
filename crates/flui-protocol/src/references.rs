//! `references.list`, `references.show`, `references.accept` and `references.refuse`: what the runs of
//! a project's tests would change in its references, the files that they hold a result to: a golden, a layout, the
//! baseline of a capture (ADR-0610).
//!
//! The driver answers them with no application running, from the store in cargo's directory. A client
//! names a change by its [`ChangeId`] and never a file: a reference is a file of the project, and only
//! the store says which.

use std::fmt;
use std::str::FromStr;

use crate::error::ErrorObject;
use crate::tree::ParseHandleError;

/// The most changes one answer of `references.list` describes; the rest is counted.
pub const MAX_LISTED: usize = 100;

/// The most changes one call takes or refuses.
pub const MAX_IDS: usize = 1024;

/// A change that waits, sixteen hexadecimal digits on the wire: a digest of the file, of what a test read
/// in it and of what it would be. One that a later run replaced has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChangeId(u64);

impl ChangeId {
    /// The change whose digest is `digest`.
    #[must_use]
    pub const fn new(digest: u64) -> Self {
        Self(digest)
    }

    /// The digest.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ChangeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl FromStr for ChangeId {
    type Err = ParseHandleError;

    /// Only the spelling [`Display`](fmt::Display) writes.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        Some(text)
            .filter(|text| text.len() == 16 && text.bytes().all(is_digit))
            .and_then(|text| u64::from_str_radix(text, 16).ok())
            .map(Self)
            .ok_or_else(|| {
                ParseHandleError::new(
                    text,
                    "a change as `references.list` names it, sixteen of `0` to `9` and `a` to `f`",
                )
            })
    }
}

crate::tree::handle_text!(ChangeId, "^[0-9a-f]{16}$");

/// `references.list`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListReferencesParams {
    /// List what is after this change: the last one listed, where the answer before had `omitted` more. After
    /// one that waits no more the list is from the first again.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub after: Option<ChangeId>,
}

impl ListReferencesParams {
    /// Lists from the first.
    #[must_use]
    pub const fn new() -> Self {
        Self { after: None }
    }

    /// Lists what is after `change`.
    #[must_use]
    pub const fn after(mut self, change: ChangeId) -> Self {
        self.after = Some(change);
        self
    }
}

/// `references.show`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ShowReferenceParams {
    /// The change, as `references.list` names it.
    pub id: ChangeId,
}

impl ShowReferenceParams {
    /// Shows the change `id`.
    #[must_use]
    pub const fn new(id: ChangeId) -> Self {
        Self { id }
    }
}

/// `references.accept` and `references.refuse`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferencesParams {
    /// The changes, as `references.list` names them: 1024 at most, and from a model 100.
    pub ids: Vec<ChangeId>,
}

impl ReferencesParams {
    /// Takes or refuses `ids`.
    #[must_use]
    pub const fn new(ids: Vec<ChangeId>) -> Self {
        Self { ids }
    }
}

/// What waits for the files of the project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceChanges {
    /// The root of the project, whose tests left them and whose files they are of.
    pub project: String,
    /// In the order of their files, 100 at most. A model is sent fewer where their texts are long.
    pub changes: Vec<ReferenceChange>,
    /// How many more wait after these: `after` the last of them lists on.
    pub omitted: u32,
    /// How many wait for files outside the project, or in cargo's directory: none is taken from here.
    pub elsewhere: u32,
    /// How many could not be read; `flui test --review` says which and why.
    pub unreadable: u32,
    /// Whether the store holds more than was looked at: these are the first of it.
    pub is_cut: bool,
}

/// One file as a run would change it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceChange {
    /// What names it.
    pub id: ChangeId,
    /// What kind of reference it is, in a word of the test's: `golden`, `layout`.
    pub kind: String,
    /// The file, from the root of the project. A model is sent the end of a long path.
    pub reference: String,
    /// Whether there was no such file when the test held it.
    pub is_new: bool,
    /// The numbers, in the words of the test; the first of them where they are long.
    pub summary: String,
    /// The tests that left it; the first of many.
    pub held_by: Vec<ReferenceHolder>,
    /// How many more tests did.
    pub more_holders: u32,
    /// Why it cannot be taken as things are, whoever asks: a file changed since the test ran. Left out where
    /// nothing of the change stands against it. It says nothing of `CI`, where none is taken or refused.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub trouble: Option<String>,
}

impl ReferenceChange {
    /// The change `id` of the file `reference`, of which the test said `summary`.
    #[must_use]
    pub fn new(
        id: ChangeId,
        kind: impl Into<String>,
        reference: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            id,
            kind: kind.into(),
            reference: reference.into(),
            is_new: false,
            summary: summary.into(),
            held_by: Vec::new(),
            more_holders: 0,
            trouble: None,
        }
    }
}

/// A test that holds a reference which it would change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceHolder {
    /// The test, its program and its package.
    pub test: String,
    /// How long ago it left the change, in milliseconds, where that can be told.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub age_ms: Option<u64>,
}

impl ReferenceHolder {
    /// The test `test`, which left the change `age_ms` ago.
    #[must_use]
    pub fn new(test: impl Into<String>, age_ms: Option<u64>) -> Self {
        Self {
            test: test.into(),
            age_ms,
        }
    }
}

/// One change as it is seen: a picture, the lines of a text, or why neither is shown.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceReading {
    /// What the list says of it, its numbers at length.
    pub change: ReferenceChange,
    /// Where the pictures are in the one image that follows the answer.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub picture: Option<ReferencePicture>,
    /// The lines that differ, for a reference that is a text.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text: Option<ReferenceText>,
    /// Why there is neither.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub not_shown: Option<String>,
}

impl ReferenceReading {
    /// `change`, with nothing of it shown yet.
    #[must_use]
    pub const fn new(change: ReferenceChange) -> Self {
        Self {
            change,
            picture: None,
            text: None,
            not_shown: None,
        }
    }
}

/// The part of a picture that differs, before, after and marked, side by side in one image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferencePicture {
    /// The part of the whole picture that is shown: all that differs, and a margin. The whole picture
    /// where there is none to compare it with, or one of another size.
    pub region: PixelRect,
    /// How many pixels of the image one of the picture's is: 1, or less where it was made to fit.
    pub scale: f64,
    /// What is in the image, and where. The difference is red where a pixel differs.
    pub panes: Vec<ReferencePane>,
}

impl ReferencePicture {
    /// `region` at `scale`, in `panes`.
    #[must_use]
    pub const fn new(region: PixelRect, scale: f64, panes: Vec<ReferencePane>) -> Self {
        Self {
            region,
            scale,
            panes,
        }
    }
}

/// One of the pictures of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferencePane {
    /// Which it is.
    pub shows: ReferenceView,
    /// Where it is in the image.
    pub at: PixelRect,
}

impl ReferencePane {
    /// `shows` at `at`.
    #[must_use]
    pub const fn new(shows: ReferenceView, at: PixelRect) -> Self {
        Self { shows, at }
    }
}

vocabulary! {
    /// What a picture of a change shows.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ReferenceView {
        /// The reference as it is.
        Before => "before",
        /// What the test drew, which the reference would be.
        After => "after",
        /// The reference, faint, and each pixel that differs in red.
        Difference => "difference",
    }
}

/// A part of a picture, in its own pixels from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PixelRect {
    /// From the left.
    pub x: u32,
    /// From the top.
    pub y: u32,
    /// How wide it is.
    pub width: u32,
    /// How high it is.
    pub height: u32,
}

impl PixelRect {
    /// `width` by `height` at (`x`, `y`).
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// How a text differs, line by line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceText {
    /// Each opens with `-` where it goes, `+` where it comes, a space where it stays, and `@` where
    /// lines that stay were left out.
    pub lines: Vec<String>,
    /// How many more there are.
    pub omitted: u32,
}

impl ReferenceText {
    /// `lines`, of which `omitted` more there are.
    #[must_use]
    pub const fn new(lines: Vec<String>, omitted: u32) -> Self {
        Self { lines, omitted }
    }
}

/// What became of each change a call named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferencesOutcome {
    /// The root of the project the files are of.
    pub project: String,
    /// Those that were taken, or refused, as the call asked.
    pub done: Vec<ReferenceDone>,
    /// Those that were not: each file is as it was.
    pub failed: Vec<ReferenceFailed>,
}

/// A change that waits no more.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceDone {
    /// The change.
    pub id: ChangeId,
    /// Its file, from the root of the project.
    pub reference: String,
}

impl ReferenceDone {
    /// The change `id` of the file `reference`.
    #[must_use]
    pub fn new(id: ChangeId, reference: impl Into<String>) -> Self {
        Self {
            id,
            reference: reference.into(),
        }
    }
}

/// A change that nothing was done with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReferenceFailed {
    /// The change.
    pub id: ChangeId,
    /// Why.
    pub error: ErrorObject,
}

impl ReferenceFailed {
    /// The change `id`, for `error`.
    #[must_use]
    pub const fn new(id: ChangeId, error: ErrorObject) -> Self {
        Self { id, error }
    }
}
