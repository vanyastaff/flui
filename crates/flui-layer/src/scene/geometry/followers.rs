//! What a follower resolves to: the map that lands its children on its leader, and where the
//! scene draws a leader (ADR-0276, ADR-0304 §4).

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_painting::paint::BlendMode;
use smallvec::SmallVec;

use super::Geometry;
use super::camera::projected;
use super::links::{GridStep, Link, Links};
use super::reach::{Reach, mapped};
use crate::layer::Layer;
use crate::link::{MAX_FOLLOWER_NESTING, invert};
use crate::scene::content::{BoundaryContent, EntryIndex};
use crate::scene::id::NodeKey;
use crate::scene::version::{Address, LeaderPlacement};
use crate::track::TrackTime;
use crate::{LayerLink, LeaderClip};

/// Why a follower draws nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnresolvedReason {
    /// Unlinked and hidden, or a singular or non-finite chain.
    Hidden,
    /// Followers nest past [`MAX_FOLLOWER_NESTING`], or cycle through their
    /// leaders.
    TooDeep,
}

/// One step from an entry toward the surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// The effect at this address holds the entry below it.
    Effect(Address),
    /// The node's placement maps its content into its parent's.
    Place(NodeKey),
}

/// The node is not under the root, so nothing of it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnattachedNode;

/// Where an entry stands in the paint order of its scene: the slots down to its node, outermost
/// first, and its own entry. The greater is painted later.
pub(crate) type PaintOrder = SmallVec<[EntryIndex; 8]>;

/// Where an entry drawn in place stands ([`Geometry::drawn_in_place`]).
pub(crate) struct InPlace {
    pub(crate) order: PaintOrder,
    pub(crate) placement: LeaderPlacement,
    /// The effects it is under, innermost first.
    pub(crate) under: SmallVec<[Address; 8]>,
    /// The way to it from the surface, outermost first.
    pub(crate) steps: SmallVec<[GridStep; 8]>,
}

/// Whether what stands under `layer` is drawn somewhere else than at its place, or changed on
/// its way there, so that a view of the system under the surface cannot stand for it.
fn takes_pixels_elsewhere(layer: &Layer) -> bool {
    match layer {
        Layer::ColorFilter(_)
        | Layer::ImageFilter(_)
        | Layer::ShaderMask(_)
        | Layer::MeshSurface(_)
        | Layer::Popup(_)
        | Layer::OverPopups(_) => true,
        Layer::Opacity(layer) => layer.composite().blend() != BlendMode::SrcOver,
        Layer::Picture(_)
        | Layer::ClipRect(_)
        | Layer::ClipRRect(_)
        | Layer::ClipPath(_)
        | Layer::ClipSuperellipse(_)
        | Layer::Offset(_)
        | Layer::Transform(_)
        | Layer::BackdropFilter(_)
        | Layer::Leader(_)
        | Layer::Follower(_)
        | Layer::Crossing(_)
        | Layer::MeshMotion(_)
        | Layer::PictureMotion(_)
        | Layer::AnnotatedRegion(_) => false,
    }
}

impl<'v> Geometry<'v> {
    /// The leader a follower of `link` resolves against: the last attached
    /// one in the index. A published node no slot reaches draws nothing, so a
    /// leader in it never shadows the leader the scene draws, as
    /// [`SceneVersion::flatten`](super::super::SceneVersion::flatten) leaves it out.
    pub(crate) fn leader(self, link: LayerLink) -> Option<Address> {
        self.version
            .links
            .get(link.id())?
            .leaders
            .iter()
            .rev()
            .copied()
            .find(|leader| self.is_attached(leader.node))
    }

    /// The transform the follower at `at` applies to its children so their
    /// content lands on its leader: `F⁻¹ · L · translate(linked_offset)`,
    /// with `F` the map of the follower's parent space and `L` the leader's,
    /// its own offset applied, both from their lowest common ancestor. This is
    /// `resolve_follower_transform`'s rule (ADR-0276), its nesting counted
    /// the same way. Only a reader of what is shown
    /// ([`Self::shown`]) consults the leader clips that hide a follower, this one or one on either
    /// chain: a footprint that shows a hidden one over-reports.
    ///
    /// Tracks are read at rest whenever the scene is drawn, as the renderer reads them: a
    /// follower inside a tracked transform moves with it, and one whose leader is stands where
    /// the leader stops.
    pub(crate) fn resolve(self, at: Address, nesting: usize) -> Result<Matrix4, UnresolvedReason> {
        self.at(TrackTime::REST).resolve_at_rest(at, nesting)
    }

    /// [`Self::resolve`], by a reader at rest.
    fn resolve_at_rest(self, at: Address, nesting: usize) -> Result<Matrix4, UnresolvedReason> {
        if let Some(resolutions) = self.resolutions {
            resolutions.set(resolutions.get().saturating_add(1));
        }
        if nesting > MAX_FOLLOWER_NESTING {
            return Err(UnresolvedReason::TooDeep);
        }
        // A follower on either chain resolves one level deeper, as
        // `resolve_follower_transform` counts it.
        let chains = nesting + 1;
        let Some(Layer::Follower(follower)) = self.record(at.node).content().effect_layer(at.entry)
        else {
            return Err(UnresolvedReason::Hidden);
        };
        let unlinked = || {
            if follower.show_when_unlinked() {
                let offset = follower.target_offset();
                finite(Matrix4::translation(offset.dx, offset.dy, 0.0))
            } else {
                Err(UnresolvedReason::Hidden)
            }
        };
        let Some(leader_at) = self.leader(follower.link()) else {
            return unlinked();
        };
        let Some(Layer::Leader(leader)) = self
            .record(leader_at.node)
            .content()
            .effect_layer(leader_at.entry)
        else {
            return unlinked();
        };
        if self.is_inside(leader_at, at) {
            tracing::warn!(
                "a leader is inside its follower's subtree (a leader must precede its \
                 follower in paint order); using the unlinked contract",
            );
            return unlinked();
        }
        // Both chains stop at the lowest common ancestor, as
        // `resolve_follower_transform` walks them: the shared part would
        // cancel, and resolving the followers on it again for each chain
        // multiplies the work by every level of nesting.
        let Ok(mut leader_up) = self.ancestry(leader_at) else {
            return unlinked();
        };
        leader_up.insert(0, Up::Effect(leader_at));
        let mut follower_up = self
            .ancestry(at)
            .map_err(|UnattachedNode| UnresolvedReason::Hidden)?;
        while leader_up.last().is_some() && leader_up.last() == follower_up.last() {
            leader_up.pop();
            follower_up.pop();
        }
        let mut leader_links = Links::new();
        // Where the links of each step end, outermost first.
        let mut ends: SmallVec<[usize; 16]> = SmallVec::new();
        for step in leader_up.iter().rev() {
            self.up_links(std::slice::from_ref(step), &mut leader_links, chains);
            ends.push(leader_links.steps().len());
        }
        if self.clip_hides && follower.leader_clip() == LeaderClip::Hide {
            let anchor = follower.anchor_point(leader);
            self.admit_anchor(&leader_up, &leader_links, &ends, anchor)?;
        }
        let mut follower_links = Links::new();
        self.up_links(&follower_up, &mut follower_links, chains);
        let leader_ctm = product(&leader_links)?;
        let follower_ctm = product(&follower_links)?;
        let linked = follower.linked_offset(leader);
        let transform = invert(&follower_ctm).ok_or(UnresolvedReason::Hidden)?
            * leader_ctm
            * Matrix4::translation(linked.dx, linked.dy, 0.0);
        invert(&transform).ok_or(UnresolvedReason::Hidden)?;
        finite(transform)
    }

    /// The steps above the entry at `at` up to the surface, innermost first:
    /// each effect over it in its node, the node's placement, then the
    /// effects over the slot that names it, and so on to the root's
    /// placement.
    fn ancestry(self, at: Address) -> Result<SmallVec<[Up; 16]>, UnattachedNode> {
        let mut steps = SmallVec::new();
        let (mut node, mut entry) = (at.node, at.entry);
        loop {
            let content = self.record(node).content();
            let mut above = content.entries()[entry.get()].parent();
            while let Some(effect) = above {
                steps.push(Up::Effect(Address {
                    node,
                    entry: effect,
                }));
                above = content.entries()[effect.get()].parent();
            }
            steps.push(Up::Place(node));
            match self.version.slot_of(node) {
                Some(slot) => (node, entry) = (slot.node, slot.entry),
                None if node == self.version.root => return Ok(steps),
                None => return Err(UnattachedNode),
            }
        }
    }

    /// Whether the nodes over the entry at `at` tell where it is drawn: the root reaches it,
    /// through no follower, whose place another leader's chain tells too.
    pub(crate) fn stands_by_its_chain(self, at: Address) -> bool {
        let (mut node, mut entry) = (at.node, at.entry);
        loop {
            let content = self.record(node).content();
            let mut above = content.entries()[entry.get()].parent();
            while let Some(effect) = above {
                if let Some(Layer::Follower(_)) = content.effect_layer(effect) {
                    return false;
                }
                above = content.entries()[effect.get()].parent();
            }
            let Some(slot) = self.version.slot_of(node) else {
                return node == self.version.root;
            };
            (node, entry) = (slot.node, slot.entry);
        }
    }

    /// Where the leader publishing `link` has its top-left corner on the
    /// surface: `None` without an attached leader, or when its chain is
    /// singular, not finite or holds a follower that resolves to nothing.
    pub(crate) fn leader_origin(self, link: LayerLink) -> Option<Point<f64>> {
        let rest = self.at(TrackTime::REST);
        let at = rest.leader(link)?;
        let mut steps = rest.ancestry(at).ok()?;
        steps.insert(0, Up::Effect(at));
        let mut links = Links::new();
        // A follower on the chain resolves one level deep, as `leader_origin`
        // over a layer tree counts it.
        rest.up_links(&steps, &mut links, 1);
        let (x, y) = surface_product(&links)
            .ok()?
            .project_plane_point(0.0, 0.0)?;
        (x.is_finite() && y.is_finite()).then(|| Point::new(x, y))
    }

    /// The map from the local space of the leader publishing `link` onto the
    /// surface, and the part of the surface the clips on its chain leave it,
    /// read over the chain [`Self::leader_origin`] reads: `None` without an
    /// attached leader, when the chain is not finite or holds a follower
    /// that resolves to nothing, and when a clip on it has no rect on the
    /// surface: one that is not finite, or one a perspective puts partly at
    /// or behind the eye. That last refusal is conservative: a reader of the
    /// clip is never told the leader is unclipped where the scene cannot say.
    pub(crate) fn leader_placement(self, link: LayerLink) -> Option<LeaderPlacement> {
        let rest = self.at(TrackTime::REST);
        let at = rest.leader(link)?;
        let mut steps = rest.ancestry(at).ok()?;
        steps.insert(0, Up::Effect(at));
        let mut links = Links::new();
        rest.up_links(&steps, &mut links, 1);
        Self::placed(&links)
    }

    /// The map from the space of the entry at `at` onto the surface at this reader's time, and
    /// the part of the surface the clips over it leave it, as [`Self::leader_placement`] tells a
    /// leader's; with its place in the scene's paint order. `None` where that refuses, for an
    /// entry the root does not reach, and for one under a layer whose pixels are not drawn where
    /// they stand or not as they are: a perspective, a filter, a shader's mask, a mesh, a popup.
    pub(crate) fn drawn_in_place(self, at: Address) -> Option<InPlace> {
        let steps = self.ancestry(at).ok()?;
        let mut under = SmallVec::new();
        let mut order = PaintOrder::from_elem(at.entry, 1);
        for step in &steps {
            match *step {
                Up::Effect(at) => {
                    if (self.record(at.node).content().effect_layer(at.entry))
                        .is_none_or(takes_pixels_elsewhere)
                    {
                        return None;
                    }
                    under.push(at);
                }
                Up::Place(node) => order.extend(self.version.slot_of(node).map(|slot| slot.entry)),
            }
        }
        order.reverse();
        let mut links = Links::new();
        self.up_links(&steps, &mut links, 1);
        // What a camera shows is drawn flat, aside, and brought to its place as a picture.
        if links.has_camera() {
            return None;
        }
        Some(InPlace {
            order,
            placement: Self::placed(&links)?,
            under,
            steps: links.grid_steps().collect(),
        })
    }

    /// What [`Self::leader_placement`] answers over the chain `links`.
    fn placed(links: &Links<'_>) -> Option<LeaderPlacement> {
        // Each clip is mapped onto the surface by the steps outside it and
        // cut from what the clips outside it left, as the renderer applies
        // them, a clip under a rotation by the rect that covers it.
        let mut ctm = Matrix4::IDENTITY;
        let mut clip: Option<Rect<f64>> = None;
        // The surface of a popup shows its page whole: the clips outside it cut nothing of it.
        let page = links
            .steps()
            .iter()
            .rposition(|link| matches!(link, Link::Popup(_)));
        for (index, link) in links.steps().iter().enumerate() {
            match *link {
                Link::Clip(..) if page.is_some_and(|page| index < page) => {}
                Link::Popup(rect) => {
                    ctm = at_its_corner(&ctm).ok()?;
                    clip = Some(clip_on_surface(&ctm, rect)?);
                }
                Link::Clip(rect, _) => {
                    let on_surface = clip_on_surface(&ctm, rect)?;
                    clip = Some(clip.map_or(on_surface, |outer| {
                        outer
                            .intersect(&on_surface)
                            .filter(|left| left.width() > 0.0 && left.height() > 0.0)
                            .unwrap_or(Rect::ZERO)
                    }));
                }
                Link::Hidden => return None,
                Link::Swept(_) | Link::Filter(..) | Link::Extent(_) | Link::Everywhere => {}
                Link::Translate(_)
                | Link::Matrix(..)
                | Link::Resolved(_)
                | Link::Carried(_)
                | Link::Swung(_) => {
                    if let Some(map) = links.map(link) {
                        map.after(&mut ctm);
                    }
                }
            }
        }
        let transform = finite(ctm).ok()?;
        Some(LeaderPlacement {
            transform,
            clip,
            on_popup: page.is_some(),
        })
    }

    /// Whether every clip above the leader on its chain (`steps`, innermost
    /// first and the leader itself first of all) admits the leader's anchor
    /// point, projected through the chain below that clip, as
    /// `resolve_follower_transform` tests it: `Hidden` when one leaves it out. The page of a popup is
    /// the last clip tested.
    ///
    /// `links` are those of the steps, outermost first, and `ends` where those of each step end: the
    /// followers among the steps are resolved in them once, for the clips and for the chain.
    fn admit_anchor(
        self,
        steps: &[Up],
        links: &Links<'_>,
        ends: &[usize],
        anchor: Offset,
    ) -> Result<(), UnresolvedReason> {
        let mut chain = Matrix4::IDENTITY;
        for (index, step) in steps.iter().enumerate() {
            if index > 0
                && let Up::Effect(at) = *step
                && let Some(layer) = self.record(at.node).content().effect_layer(at.entry)
            {
                let (x, y) = chain
                    .project_plane_point(anchor.dx, anchor.dy)
                    .ok_or(UnresolvedReason::Hidden)?;
                if let Layer::Popup(popup) = layer {
                    // The page is shown whole on its surface: what clips it above cuts
                    // nothing of it.
                    return if popup.page().contains(Point::new(x, y)) {
                        Ok(())
                    } else {
                        Err(UnresolvedReason::Hidden)
                    };
                }
                if !layer.clip_admits(Point::new(x, y)) {
                    return Err(UnresolvedReason::Hidden);
                }
            }
            let outer = ends.len() - 1 - index;
            let start = outer.checked_sub(1).map_or(0, |outside| ends[outside]);
            chain = product_of(links, &links.steps()[start..ends[outer]], |_| Ok(()))? * chain;
        }
        Ok(())
    }

    /// The links of `steps` (innermost first), outermost first.
    fn up_links(self, steps: &[Up], out: &mut Links<'v>, nesting: usize) {
        for step in steps.iter().rev() {
            match *step {
                Up::Place(node) => {
                    out.push(Link::Translate(self.record(node).placement().offset()));
                }
                Up::Effect(at) => {
                    if let Some(layer) = self.record(at.node).content().effect_layer(at.entry) {
                        self.effect_links(layer, at, out, nesting);
                    }
                }
            }
        }
    }

    /// Whether the entry at `inner` lies in the scope of the effect at
    /// `outer`, in its own content or in a boundary a slot of that scope
    /// names.
    pub(crate) fn is_inside(self, inner: Address, outer: Address) -> bool {
        let (mut node, mut entry) = (inner.node, inner.entry);
        loop {
            if node == outer.node {
                return in_scope(self.record(node).content(), entry, outer.entry);
            }
            let Some(slot) = self.version.slot_of(node) else {
                return false;
            };
            (node, entry) = (slot.node, slot.entry);
        }
    }
}

/// `clip`, in the space `ctm` maps onto the surface, as the rect of the
/// surface that covers it: `Rect::ZERO` when it covers nothing, and `None`
/// when the surface has no rect for it: a clip that is not finite, or one a
/// perspective puts partly at or behind the eye. A perspective with every
/// corner in front of the eye maps the clip to the convex quad its corners
/// project to, which the rect over those corners covers.
fn clip_on_surface(ctm: &Matrix4, clip: Rect<f64>) -> Option<Rect<f64>> {
    match mapped(ctm, clip) {
        Reach::Rect(rect) => return Some(rect),
        Reach::Nothing => return Some(Rect::ZERO),
        Reach::NonFinite => return None,
        // `mapped` bounds no projective map.
        Reach::Unbounded => {}
    }
    let covering = projected(ctm, clip)?;
    Some(if covering.width() > 0.0 && covering.height() > 0.0 {
        covering
    } else {
        Rect::ZERO
    })
}

/// The map `links`, outermost first, lead out through. A popup among them keeps the scale and the
/// turn above it.
pub(super) fn product(links: &Links<'_>) -> Result<Matrix4, UnresolvedReason> {
    product_of(links, links.steps(), |_| Ok(()))
}

/// As [`product`], for links that start at the surface: what is above a popup moves the corner of its
/// page alone, which is drawn on a surface of its own (ADR-0536 §5).
fn surface_product(links: &Links<'_>) -> Result<Matrix4, UnresolvedReason> {
    product_of(links, links.steps(), |ctm| {
        *ctm = at_its_corner(ctm)?;
        Ok(())
    })
}

/// The move that takes the origin where `ctm` does: where the page of a popup laid out under it lies.
fn at_its_corner(ctm: &Matrix4) -> Result<Matrix4, UnresolvedReason> {
    let (x, y) = ctm
        .project_plane_point(0.0, 0.0)
        .ok_or(UnresolvedReason::Hidden)?;
    finite(Matrix4::translation(x, y, 0.0))
}

/// The product of `steps` of `links`, with what `at_popup` makes of the map above each popup.
fn product_of<'v>(
    links: &Links<'v>,
    steps: &[Link<'v>],
    at_popup: impl Fn(&mut Matrix4) -> Result<(), UnresolvedReason>,
) -> Result<Matrix4, UnresolvedReason> {
    let mut ctm = Matrix4::IDENTITY;
    for link in steps {
        match link {
            Link::Hidden => return Err(UnresolvedReason::Hidden),
            Link::Popup(_) => at_popup(&mut ctm)?,
            Link::Clip(..)
            | Link::Swept(_)
            | Link::Filter(..)
            | Link::Extent(_)
            | Link::Everywhere => {}
            Link::Translate(_)
            | Link::Matrix(..)
            | Link::Resolved(_)
            | Link::Carried(_)
            | Link::Swung(_) => {
                if let Some(map) = links.map(link) {
                    map.after(&mut ctm);
                }
            }
        }
    }
    finite(ctm)
}

fn finite(transform: Matrix4) -> Result<Matrix4, UnresolvedReason> {
    if transform.m.iter().all(|value| value.is_finite()) {
        Ok(transform)
    } else {
        Err(UnresolvedReason::Hidden)
    }
}

/// Whether `entry` sits under `effect` in `content`.
fn in_scope(content: &BoundaryContent, entry: EntryIndex, effect: EntryIndex) -> bool {
    let mut at = content.entries()[entry.get()].parent();
    while let Some(parent) = at {
        if parent == effect {
            return true;
        }
        at = content.entries()[parent.get()].parent();
    }
    false
}
