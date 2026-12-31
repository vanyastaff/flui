//! `LeaderLayer`: the anchor a [`FollowerLayer`](super::FollowerLayer)
//! positions itself against (tooltips, dropdowns, connected overlays).

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::typography::TextBox;

use crate::LayerLink;

/// Publishes a [`LayerLink`] at a position in the layer tree.
///
/// `offset` is the layer's own translation — the position it gives its
/// children and the point a follower resolves to — and `size` is what a
/// follower's anchor aligns within. A leader over a place in a text also holds
/// its [`LeaderParts`], one of whose ends a follower may align within
/// instead. The
/// tree indexes every leader by link as it is pushed
/// ([`LayerTree::leader`](crate::LayerTree::leader)).
#[derive(Debug, Clone)]
pub struct LeaderLayer {
    link: LayerLink,
    size: Size<f64>,
    offset: Offset<f64>,
    parts: Option<Arc<LeaderParts>>,
}

/// Where a place in a text starts, ends and lies, in the space of the leader
/// that stands over it (ADR-0553 §3).
///
/// The leader's rectangle covers every box of the range, so one that several
/// lines or both directions split has room in it that is not of the range.
/// A caret alone has one `start` and `end` and no fragment.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LeaderParts {
    /// The caret before the range's first grapheme in reading order, with the
    /// direction of the run it stands in.
    pub start: TextBox,
    /// The caret after its last one, with the direction of the run it stands
    /// in.
    pub end: TextBox,
    /// One box per stretch of one direction on one line, in visual order line
    /// by line.
    pub fragments: Box<[TextBox]>,
}

impl LeaderParts {
    /// The parts of a range from the caret `start` to the caret `end`, drawn
    /// in `fragments`.
    #[must_use]
    pub fn new(start: TextBox, end: TextBox, fragments: Box<[TextBox]>) -> Self {
        Self {
            start,
            end,
            fragments,
        }
    }
}

/// Which part of its leader a follower aligns within.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[derive(flui_foundation::inspect::Inspect)]
pub enum LeaderPart {
    /// The leader's whole rectangle.
    #[default]
    Whole,
    /// The caret the leader's place in the text starts at.
    Start,
    /// The caret the leader's place in the text ends at.
    End,
}

impl LeaderLayer {
    /// A leader at the paint origin.
    #[inline]
    #[must_use]
    pub fn new(link: LayerLink, size: Size<f64>) -> Self {
        Self::with_offset(link, size, Offset::ZERO)
    }

    /// A leader translated by `offset` within its parent.
    #[inline]
    #[must_use]
    pub fn with_offset(link: LayerLink, size: Size<f64>, offset: Offset<f64>) -> Self {
        Self {
            link,
            size,
            offset,
            parts: None,
        }
    }

    /// This leader moved by `offset`; its ends and boxes are in its own space and stay.
    #[inline]
    #[must_use]
    pub fn translate_offset(mut self, offset: Offset<f64>) -> Self {
        self.offset += offset;
        self
    }

    /// This leader over a range of text whose ends and boxes are `parts`. A caret alone is a range that
    /// starts and ends there and has no box.
    #[inline]
    #[must_use]
    pub fn with_parts(mut self, parts: Arc<LeaderParts>) -> Self {
        self.parts = Some(parts);
        self
    }

    /// The link followers target.
    #[inline]
    #[must_use]
    pub fn link(&self) -> LayerLink {
        self.link
    }

    /// The extent a follower's leader anchor aligns within.
    #[inline]
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        self.size
    }

    /// Where the leader is, from the corner of the layer it is in.
    #[inline]
    #[must_use]
    pub fn offset(&self) -> Offset<f64> {
        self.offset
    }

    /// The ends and the boxes of the place in a text this leader stands over; `None` for
    /// a leader that is not in a text.
    #[inline]
    #[must_use]
    pub fn parts(&self) -> Option<&Arc<LeaderParts>> {
        self.parts.as_ref()
    }

    /// The caret `part` names; `None` for the whole leader and for one with no
    /// parts.
    pub(crate) fn caret(&self, part: LeaderPart) -> Option<TextBox> {
        let parts = self.parts.as_deref()?;
        match part {
            LeaderPart::Whole => None,
            LeaderPart::Start => Some(parts.start),
            LeaderPart::End => Some(parts.end),
        }
    }

    /// The leader's rectangle in its parent's coordinates.
    #[inline]
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        Rect::from_xywh(
            self.offset.dx,
            self.offset.dy,
            self.size.width,
            self.size.height,
        )
    }
}

impl PartialEq for LeaderLayer {
    /// Parts held by one `Arc` are equal unread: a repaint that keeps a
    /// range's parts compares no box of them.
    fn eq(&self, other: &Self) -> bool {
        self.link == other.link
            && self.size == other.size
            && self.offset == other.offset
            && match (&self.parts, &other.parts) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                _ => false,
            }
    }
}
