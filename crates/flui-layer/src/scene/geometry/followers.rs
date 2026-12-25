//! What a follower resolves to: the map that lands its children on its leader, and where the
//! scene draws a leader (ADR-0276, ADR-0304 §4).

use std::cell::Cell;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use smallvec::SmallVec;

use super::Geometry;
use super::links::{Link, Links};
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
pub(crate) enum Unresolved {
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
pub(crate) struct Unattached;

/// What the follower resolutions of a patch's footprint report.
pub(crate) struct Watch<'v> {
    /// Every resolution, nested ones included.
    pub(crate) resolutions: Cell<u64>,
    /// Whether the patch touched or placed a node.
    pub(crate) changed: &'v dyn Fn(NodeKey) -> bool,
    /// Whether a resolution met a follower under [`LeaderClip::Hide`] with a
    /// changed node on its leader's branch: a clip there can show or hide it,
    /// and with it every follower whose chain passes through it, with no
    /// transform changed.
    pub(crate) hiding_changed: Cell<bool>,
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
    /// the same way. A leader clip that hides the follower is not consulted: a
    /// footprint that shows a hidden follower over-reports, and a watching
    /// reader reports each one under `LeaderClip::Hide` whose leader's branch
    /// the patch changed, this one or one on either chain.
    ///
    /// Tracks are read at rest whenever the scene is drawn, as the renderer reads them: a
    /// follower inside a tracked transform moves with it, and one whose leader is stands where
    /// the leader stops.
    pub(crate) fn resolve(self, at: Address, nesting: usize) -> Result<Matrix4, Unresolved> {
        self.at(TrackTime::REST).resolve_at_rest(at, nesting)
    }

    /// [`Self::resolve`], by a reader at rest.
    fn resolve_at_rest(self, at: Address, nesting: usize) -> Result<Matrix4, Unresolved> {
        if let Some(watch) = self.watch {
            watch
                .resolutions
                .set(watch.resolutions.get().saturating_add(1));
        }
        if nesting > MAX_FOLLOWER_NESTING {
            return Err(Unresolved::TooDeep);
        }
        // A follower on either chain resolves one level deeper, as
        // `resolve_follower_transform` counts it.
        let chains = nesting + 1;
        let Some(Layer::Follower(follower)) = self.record(at.node).content().effect_layer(at.entry)
        else {
            return Err(Unresolved::Hidden);
        };
        let unlinked = || {
            if follower.show_when_unlinked() {
                let offset = follower.target_offset();
                finite(Matrix4::translation(offset.dx, offset.dy, 0.0))
            } else {
                Err(Unresolved::Hidden)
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
        if let Some(watch) = self.watch
            && follower.leader_clip() == LeaderClip::Hide
            && self.path_up(leader_at.node).any(watch.changed)
        {
            watch.hiding_changed.set(true);
        }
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
        let mut follower_up = self.ancestry(at).map_err(|Unattached| Unresolved::Hidden)?;
        while leader_up.last().is_some() && leader_up.last() == follower_up.last() {
            leader_up.pop();
            follower_up.pop();
        }
        if self.clip_hides && follower.leader_clip() == LeaderClip::Hide {
            self.admit_anchor(
                &leader_up,
                follower.leader_anchor().along_size(leader.size()),
                chains,
            )?;
        }
        let mut leader_links = Links::new();
        self.up_links(&leader_up, &mut leader_links, chains);
        let mut follower_links = Links::new();
        self.up_links(&follower_up, &mut follower_links, chains);
        let leader_ctm = product(&leader_links)?;
        let follower_ctm = product(&follower_links)?;
        let linked = follower.linked_offset(leader.size());
        let transform = invert(&follower_ctm).ok_or(Unresolved::Hidden)?
            * leader_ctm
            * Matrix4::translation(linked.dx, linked.dy, 0.0);
        invert(&transform).ok_or(Unresolved::Hidden)?;
        finite(transform)
    }

    /// The steps above the entry at `at` up to the surface, innermost first:
    /// each effect over it in its node, the node's placement, then the
    /// effects over the slot that names it, and so on to the root's
    /// placement.
    fn ancestry(self, at: Address) -> Result<SmallVec<[Up; 16]>, Unattached> {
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
                None => return Err(Unattached),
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
                Link::Clip(_) if page.is_some_and(|page| index < page) => {}
                Link::Popup(rect) => {
                    ctm = at_its_corner(&ctm).ok()?;
                    clip = Some(clip_on_surface(&ctm, rect)?);
                }
                Link::Clip(rect) => {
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
                Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) | Link::Carried(_) => {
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
    fn admit_anchor(self, steps: &[Up], anchor: Offset, nesting: usize) -> Result<(), Unresolved> {
        let mut chain = Matrix4::IDENTITY;
        for (index, step) in steps.iter().enumerate() {
            let mut links = Links::new();
            match *step {
                Up::Place(node) => {
                    links.push(Link::Translate(self.record(node).placement().offset()));
                }
                Up::Effect(at) => {
                    let Some(layer) = self.record(at.node).content().effect_layer(at.entry) else {
                        continue;
                    };
                    if index > 0 {
                        let (x, y) = chain
                            .project_plane_point(anchor.dx, anchor.dy)
                            .ok_or(Unresolved::Hidden)?;
                        if let Layer::Popup(popup) = layer {
                            // The page is shown whole on its surface: what clips it above cuts
                            // nothing of it.
                            return if popup.page().contains(Point::new(x, y)) {
                                Ok(())
                            } else {
                                Err(Unresolved::Hidden)
                            };
                        }
                        if !layer.clip_admits(Point::new(x, y)) {
                            return Err(Unresolved::Hidden);
                        }
                    }
                    self.effect_links(layer, at, &mut links, nesting);
                }
            }
            chain = product(&links)? * chain;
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
    fn is_inside(self, inner: Address, outer: Address) -> bool {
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
        // `mapped` bounds no projective map: project the corners here.
        Reach::Unbounded => {}
    }
    let m = &ctm.m;
    let mut covering: Option<Rect<f64>> = None;
    for (x, y) in [
        (clip.left(), clip.top()),
        (clip.right(), clip.top()),
        (clip.left(), clip.bottom()),
        (clip.right(), clip.bottom()),
    ] {
        let w = m[3] * x + m[7] * y + m[15];
        if !(w.is_finite() && w > 0.0) {
            return None;
        }
        let (px, py) = (
            (m[0] * x + m[4] * y + m[12]) / w,
            (m[1] * x + m[5] * y + m[13]) / w,
        );
        if !(px.is_finite() && py.is_finite()) {
            return None;
        }
        let corner = Rect::from_ltrb(px, py, px, py);
        covering = Some(covering.map_or(corner, |covering| covering.union(&corner)));
    }
    let covering = covering?;
    Some(if covering.width() > 0.0 && covering.height() > 0.0 {
        covering
    } else {
        Rect::ZERO
    })
}

/// The map `links`, outermost first, lead out through. A popup among them keeps the scale and the
/// turn above it.
pub(super) fn product(links: &Links<'_>) -> Result<Matrix4, Unresolved> {
    product_by(links, |_| Ok(()))
}

/// As [`product`], for links that start at the surface: what is above a popup moves the corner of its
/// page alone, which is drawn on a surface of its own (ADR-0536 §5).
fn surface_product(links: &Links<'_>) -> Result<Matrix4, Unresolved> {
    product_by(links, |ctm| {
        *ctm = at_its_corner(ctm)?;
        Ok(())
    })
}

/// The move that takes the origin where `ctm` does: where the page of a popup laid out under it lies.
fn at_its_corner(ctm: &Matrix4) -> Result<Matrix4, Unresolved> {
    let (x, y) = ctm
        .project_plane_point(0.0, 0.0)
        .ok_or(Unresolved::Hidden)?;
    finite(Matrix4::translation(x, y, 0.0))
}

/// The product of `links`, with what `at_popup` makes of the map above each popup.
fn product_by(
    links: &Links<'_>,
    at_popup: impl Fn(&mut Matrix4) -> Result<(), Unresolved>,
) -> Result<Matrix4, Unresolved> {
    let mut ctm = Matrix4::IDENTITY;
    for link in links.steps() {
        match link {
            Link::Hidden => return Err(Unresolved::Hidden),
            Link::Popup(_) => at_popup(&mut ctm)?,
            Link::Clip(_)
            | Link::Swept(_)
            | Link::Filter(..)
            | Link::Extent(_)
            | Link::Everywhere => {}
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) | Link::Carried(_) => {
                if let Some(map) = links.map(link) {
                    map.after(&mut ctm);
                }
            }
        }
    }
    finite(ctm)
}

fn finite(transform: Matrix4) -> Result<Matrix4, Unresolved> {
    if transform.m.iter().all(|value| value.is_finite()) {
        Ok(transform)
    } else {
        Err(Unresolved::Hidden)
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
