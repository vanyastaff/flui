//! What a box answers about the room its content has ([`RenderBox::content_fit`]).
//!
//! [`RenderBox::content_fit`]: crate::traits::RenderBox::content_fit

use flui_foundation::geometry::Size;
use flui_painting::typography::SharedText;

/// How the content of a laid-out box stands to the size the box took.
///
/// The box says only what it alone knows: whether its children are meant to stand inside it, and
/// whether a text it lays out itself is shown whole. The walk
/// ([`PipelineOwner::audit_content_fit`](crate::pipeline::PipelineOwner::audit_content_fit))
/// compares the children's places, so a box that lays out children keeps nothing for it.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum ContentFit {
    /// The box makes no promise: its children may stand anywhere (a `Stack` with a badge past its
    /// corner, an `OverflowBox`, a viewport), or it has no content of its own. The default.
    #[default]
    Unjudged,
    /// The box is meant to hold its children: one that stands past an edge had no room.
    HoldsChildren,
    /// Text the box lays out has no room, and nothing in its place says so.
    Text(UnfitText),
    /// The content changed and is not laid out again yet, so there is nothing to compare.
    AwaitsLayout,
}

/// A text its box has no room for, with no ellipsis to say so ([`ContentFit::Text`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct UnfitText {
    /// The text, whole.
    pub text: SharedText,
    /// The room the lines that were kept take, in logical pixels.
    pub lines: Size,
    /// What becomes of the part with no room.
    pub rest: UnfitPart,
}

/// What becomes of the part of a text its box has no room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a reader says each case in words, so a new one has to stop its build"
)]
pub enum UnfitPart {
    /// Lines past the most the text may keep are left out.
    LeftOut,
    /// It is clipped at the edge of the box.
    Clipped,
    /// It is painted past the edge, over whatever stands there.
    PaintedPast,
}

impl UnfitText {
    /// `text`, whose kept lines take `lines` of room.
    #[must_use]
    pub const fn new(text: SharedText, lines: Size, rest: UnfitPart) -> Self {
        Self { text, lines, rest }
    }
}
