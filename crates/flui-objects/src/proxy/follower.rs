//! [`RenderFollowerLayer`]: positions its subtree relative to whichever
//! [`RenderLeaderLayer`](super::leader::RenderLeaderLayer) currently
//! publishes under the same [`LayerLink`].
//!
//! The object pushes a `Layer::Follower` with its link, anchors and size.
//! Where the subtree stands is resolved against the applied scene version, by
//! `SceneVersion::follower_transform`: it takes the leader's full transform
//! (scale and rotation included) and, under [`LeaderClip::Hide`], hides the
//! follower while the leader's anchor is clipped out.
//!
//! A hit test consults that same resolved transform, which `PipelineOwner`
//! keeps for each follower of the applied paint: the walk maps the position
//! into the subtree and skips the subtree of a hidden follower. The object
//! passes the position on to its child wherever it lies, since the child is
//! shown away from this node's box (flui-rendering ARCHITECTURE.md, follower
//! hit-testing).

use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{FollowerLayer, LayerLink, LeaderClip, LeaderPart};
use flui_painting::Alignment;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through, Watched};

use super::link_claims::LinkClaims;

/// A render object that positions its subtree relative to a
/// [`RenderLeaderLayer`](super::leader::RenderLeaderLayer) linked via the
/// same [`LayerLink`].
///
/// It pushes its layer whether or not it has a child, as the leader does, and
/// is never hit itself.
#[derive(Debug, RenderConfig)]
pub struct RenderFollowerLayer {
    #[affects(paint)]
    link: LayerLink,
    /// Read at each paint in place of `link`, where the leader may be another one while the node
    /// is mounted.
    #[affects(paint)]
    claims: Option<Watched<LinkClaims>>,
    #[affects(paint)]
    show_when_unlinked: bool,
    #[affects(paint)]
    offset: Offset,
    #[affects(paint)]
    leader_part: LeaderPart,
    #[affects(paint)]
    leader_anchor: Alignment,
    #[affects(paint)]
    follower_anchor: Alignment,
    #[affects(paint)]
    leader_clip: LeaderClip,
}

impl RenderFollowerLayer {
    /// Creates a follower layer targeting `link`, with these defaults:
    /// `show_when_unlinked = true`, zero `offset`, `TOP_LEFT` anchors on
    /// both sides.
    #[must_use]
    pub const fn new(link: LayerLink) -> Self {
        Self {
            link,
            claims: None,
            show_when_unlinked: true,
            offset: Offset::ZERO,
            leader_part: LeaderPart::Whole,
            leader_anchor: Alignment::TOP_LEFT,
            follower_anchor: Alignment::TOP_LEFT,
            leader_clip: LeaderClip::Escape,
        }
    }

    /// As [`new`](Self::new), standing by the newest of `claims` at each paint. While nothing claims
    /// the name the follower has no leader.
    #[must_use]
    pub fn of_claims(claims: LinkClaims) -> Self {
        let mut follower = Self::new(claims.followed());
        follower.claims = Some(Watched::new(claims));
        follower
    }

    /// The link followed now.
    fn followed(&self) -> LayerLink {
        self.claims
            .as_ref()
            .map_or(self.link, |claims| claims.source().followed())
    }

    /// Whether the subtree stays visible while no leader publishes under the
    /// link. Default `true`.
    #[must_use]
    pub const fn with_show_when_unlinked(mut self, show_when_unlinked: bool) -> Self {
        self.show_when_unlinked = show_when_unlinked;
        self
    }

    /// The gap between the two anchors, and the position of the subtree while
    /// it is shown without a leader.
    #[must_use]
    pub const fn with_offset(mut self, offset: Offset) -> Self {
        self.offset = offset;
        self
    }

    /// The part of the leader the follower aligns within. Default
    /// [`LeaderPart::Whole`].
    ///
    /// See [`FollowerLayer::with_leader_part`] for how an end in right-to-left text mirrors the
    /// anchors and the offset.
    #[must_use]
    pub const fn with_leader_part(mut self, leader_part: LeaderPart) -> Self {
        self.leader_part = leader_part;
        self
    }

    /// The anchor point on that part of the leader. Default `TOP_LEFT`.
    #[must_use]
    pub const fn with_leader_anchor(mut self, leader_anchor: Alignment) -> Self {
        self.leader_anchor = leader_anchor;
        self
    }

    /// The anchor point on this follower's own rect. Default `TOP_LEFT`.
    #[must_use]
    pub const fn with_follower_anchor(mut self, follower_anchor: Alignment) -> Self {
        self.follower_anchor = follower_anchor;
        self
    }

    /// What the follower does while its leader's anchor is
    /// clipped out of a clip the follower is not under. Default
    /// [`LeaderClip::Escape`].
    #[must_use]
    pub const fn with_leader_clip(mut self, leader_clip: LeaderClip) -> Self {
        self.leader_clip = leader_clip;
        self
    }
}

impl Inspect for RenderFollowerLayer {
    fn kind(&self) -> &'static str {
        "RenderFollowerLayer"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("link", &self.followed());
        out.field("show_when_unlinked", &self.show_when_unlinked)
            .default(&true);
        out.field("offset", &self.offset).unit(Unit::LogicalPx);
        out.field("leader_part", &self.leader_part)
            .default(&LeaderPart::Whole);
        out.field("leader_anchor", &self.leader_anchor)
            .unit(Unit::Fraction);
        out.field("follower_anchor", &self.follower_anchor)
            .unit(Unit::Fraction);
        out.field("leader_clip", &self.leader_clip);
    }
}

impl Render for RenderFollowerLayer {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let node = shown.node;
            ctx.with_follower(
                FollowerLayer::new(node.followed())
                    .with_target_offset(node.offset)
                    .with_show_when_unlinked(node.show_when_unlinked)
                    .with_leader_part(node.leader_part)
                    .with_leader_anchor(node.leader_anchor)
                    .with_follower_anchor(node.follower_anchor)
                    .with_leader_clip(node.leader_clip),
                PaintContext::paint_children_in_order,
            );
        })
        .asks_child_outside_size();
}
