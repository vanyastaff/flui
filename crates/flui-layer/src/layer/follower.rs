//! `FollowerLayer` — content positioned relative to a
//! [`LeaderLayer`] elsewhere in the tree.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_painting::Alignment;

use super::leader::{LeaderLayer, LeaderPart};
use crate::LayerLink;

/// What a follower does while its leader's anchor point is outside a clip
/// that the leader sits under and the follower does not.
///
/// A follower usually lives in an overlay, so its common ancestor with the
/// leader sits near the root and a scroll viewport's clip around the leader
/// never reaches it. Clips at or above that common ancestor clip the follower
/// itself and are never consulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[derive(flui_foundation::inspect::Inspect)]
pub enum LeaderClip {
    /// Paint wherever the leader is, past the leader's clips: a tooltip or a
    /// menu stays whole when its anchor is near a viewport edge.
    #[default]
    Escape,
    /// Paint nothing and take no hits while the leader's anchor point lies
    /// outside any of those clips: a selection handle hides when its end
    /// scrolls out. The clip shapes are closed, so an anchor on a clip's edge
    /// is inside it.
    Hide,
}

/// Positions its subtree relative to the leader that shares its link.
///
/// Both anchors and the follower's own `size` live on the layer so
/// [`linked_offset`] can run at composite time from the layer tree alone.
/// Anchors outside `[-1, 1]` are legal off-rectangle pivots.
///
/// The resolved transform is computed by
/// [`SceneVersion::follower_transform`](crate::SceneVersion::follower_transform), not
/// stored here.
///
/// [`linked_offset`]: Self::linked_offset
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FollowerLayer {
    link: LayerLink,
    target_offset: Offset<f64>,
    show_when_unlinked: bool,
    leader_part: LeaderPart,
    leader_anchor: Alignment,
    follower_anchor: Alignment,
    size: Size<f64>,
    origin: Offset<f64>,
    leader_clip: LeaderClip,
}

impl FollowerLayer {
    /// A follower aligned top-left to top-left with its leader, shown at its
    /// `target_offset` when unlinked.
    #[inline]
    #[must_use]
    pub fn new(link: LayerLink) -> Self {
        Self {
            link,
            target_offset: Offset::ZERO,
            show_when_unlinked: true,
            leader_part: LeaderPart::Whole,
            leader_anchor: Alignment::TOP_LEFT,
            follower_anchor: Alignment::TOP_LEFT,
            size: Size::ZERO,
            origin: Offset::ZERO,
            leader_clip: LeaderClip::Escape,
        }
    }

    /// Extra translation applied after the anchors align;
    /// `linkedOffset`); also the paint-origin-relative position when unlinked.
    #[inline]
    #[must_use]
    pub fn with_target_offset(mut self, offset: Offset<f64>) -> Self {
        self.target_offset = offset;
        self
    }

    /// Whether the subtree paints at all when no leader is registered.
    #[inline]
    #[must_use]
    pub fn with_show_when_unlinked(mut self, show: bool) -> Self {
        self.show_when_unlinked = show;
        self
    }

    /// The part of the leader the follower aligns within.
    ///
    /// [`LeaderPart::Start`] and [`LeaderPart::End`] are carets of a leader
    /// with [parts](LeaderLayer::parts). There both anchors and the target
    /// offset are stated for left-to-right text, and a caret in right-to-left
    /// text mirrors them, so one setting puts a marker past the last word in
    /// either script. On a leader without parts each part is the whole
    /// rectangle, and nothing is mirrored.
    #[inline]
    #[must_use]
    pub fn with_leader_part(mut self, part: LeaderPart) -> Self {
        self.leader_part = part;
        self
    }

    /// The point on that part of the leader the follower anchors to.
    #[inline]
    #[must_use]
    pub fn with_leader_anchor(mut self, anchor: Alignment) -> Self {
        self.leader_anchor = anchor;
        self
    }

    /// The point on the follower's own rectangle placed at the leader anchor.
    #[inline]
    #[must_use]
    pub fn with_follower_anchor(mut self, anchor: Alignment) -> Self {
        self.follower_anchor = anchor;
        self
    }

    /// The follower's extent, which its own anchor aligns within.
    #[inline]
    #[must_use]
    pub fn with_size(mut self, size: Size<f64>) -> Self {
        self.size = size;
        self
    }

    /// Where the follower's own rectangle stands among what the layer holds: its top-left corner.
    ///
    /// What a render object paints inside carries its place in the boundary, and that place, not
    /// the boundary's corner, is what goes to the leader.
    #[inline]
    #[must_use]
    pub fn with_origin(mut self, origin: Offset<f64>) -> Self {
        self.origin = origin;
        self
    }

    /// What this follower does while its leader's anchor is clipped out.
    #[inline]
    #[must_use]
    pub fn with_leader_clip(mut self, leader_clip: LeaderClip) -> Self {
        self.leader_clip = leader_clip;
        self
    }

    /// The link this follower targets.
    #[inline]
    #[must_use]
    pub fn link(&self) -> LayerLink {
        self.link
    }

    /// See [`Self::with_target_offset`].
    #[inline]
    #[must_use]
    pub fn target_offset(&self) -> Offset<f64> {
        self.target_offset
    }

    /// See [`Self::with_show_when_unlinked`].
    #[inline]
    #[must_use]
    pub fn show_when_unlinked(&self) -> bool {
        self.show_when_unlinked
    }

    /// See [`Self::with_leader_part`].
    #[inline]
    #[must_use]
    pub fn leader_part(&self) -> LeaderPart {
        self.leader_part
    }

    /// See [`Self::with_leader_anchor`].
    #[inline]
    #[must_use]
    pub fn leader_anchor(&self) -> Alignment {
        self.leader_anchor
    }

    /// See [`Self::with_follower_anchor`].
    #[inline]
    #[must_use]
    pub fn follower_anchor(&self) -> Alignment {
        self.follower_anchor
    }

    /// See [`Self::with_size`].
    #[inline]
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        self.size
    }

    /// See [`Self::with_origin`].
    #[inline]
    #[must_use]
    pub fn origin(&self) -> Offset<f64> {
        self.origin
    }

    /// See [`Self::with_leader_clip`].
    #[inline]
    #[must_use]
    pub fn leader_clip(&self) -> LeaderClip {
        self.leader_clip
    }

    /// The point of `leader` this follower hangs from, in the leader's own
    /// coordinates: its leader anchor within the part it aligns within. It is
    /// the point [`LeaderClip::Hide`] tests.
    #[must_use]
    pub fn anchor_point(&self, leader: &LeaderLayer) -> Offset<f64> {
        match leader.caret(self.leader_part) {
            Some(caret) => {
                let anchor = toward(caret.direction, self.leader_anchor);
                Offset::new(caret.rect.left(), caret.rect.top())
                    + anchor.along_size(caret.rect.size())
            }
            None => self.leader_anchor.along_size(leader.size()),
        }
    }

    /// Where the corner of the space this follower's content is painted in sits in its leader's
    /// own coordinates.
    ///
    /// [`Self::anchor_point`], plus `target_offset`, minus `follower_anchor`
    /// within this layer's own `size`, minus [`Self::origin`]; the offset and the anchor mirrored
    /// too at an end in right-to-left text. The resolver maps that space onto the follower's,
    /// scale and rotation included.
    #[must_use]
    pub fn linked_offset(&self, leader: &LeaderLayer) -> Offset<f64> {
        let (gap, own) = match leader.caret(self.leader_part) {
            Some(caret) if !caret.direction.is_ltr() => (
                Offset::new(-self.target_offset.dx, self.target_offset.dy),
                toward(caret.direction, self.follower_anchor),
            ),
            _ => (self.target_offset, self.follower_anchor),
        };
        self.anchor_point(leader) + gap - own.along_size(self.size) - self.origin
    }
}

/// `anchor`, stated for left-to-right text, in text that runs in `direction`.
fn toward(direction: TextDirection, anchor: Alignment) -> Alignment {
    if direction.is_ltr() {
        anchor
    } else {
        Alignment::new(-anchor.x, anchor.y)
    }
}
