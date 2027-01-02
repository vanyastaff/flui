//! A persistent scene version and its indexes (ADR-0304 §1).

use std::sync::Arc;

use flui_painting::paint::TextureId;
use smallvec::SmallVec;

use flui_foundation::PopupId;
use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_foundation::panic::FirstPanic;

use super::content::{BoundaryContent, EntryIndex, LinkRole};
use super::cull::{SubtreeCull, SubtreeCullScratch};
use super::footprint::RedrawScratch;
use super::geometry::{Geometry, Reach, Scope};
use super::holders::{Feature, Holders};
use super::id::{Lineage, NodeKey, SceneNodeId, SceneVersionId};
use super::owner::Placement;
use super::popups::Popups;
use super::table::{Spares, Table, TableCost};
use crate::damage::{DamageRegion, Region};
use crate::layer::{Layer, PopupLayer};
use crate::link::LayerLink;
use crate::track::TrackTime;

/// Where a leader is drawn on the surface ([`SceneVersion::leader_placement`]),
/// in the surface's device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LeaderPlacement {
    /// The map from the leader's local space onto the surface: every
    /// placement, offset and transform on its chain, a follower's resolved
    /// placement included.
    pub transform: Matrix4,
    /// The part of the surface the clips on the leader's chain leave it, each
    /// clip mapped onto the surface as the rect that covers it; `None` when
    /// no clip lies on the chain, and `Rect::ZERO` when the clips leave
    /// nothing, two that only touch included.
    /// Under a popup it is the popup's page, cut by the clips below that alone.
    pub clip: Option<Rect<f64>>,
    /// Whether the leader is drawn on the surface of a popup, so its place may lie past the edge
    /// of the window's (ADR-0536 §5).
    pub on_popup: bool,
}

/// Where an entry sits: its boundary's node and its index in that content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "an entry stands at one index of one node"
)]
pub struct EntryAddress {
    /// The boundary.
    pub node: SceneNodeId,
    /// The entry in the boundary's content.
    pub entry: EntryIndex,
}

/// An entry's address inside its version, whose lineage it shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) node: NodeKey,
    pub(crate) entry: EntryIndex,
}

/// One boundary as the table stores it: every reference is a key of the
/// version's own lineage.
#[derive(Debug, Clone)]
pub(crate) struct NodeRecord {
    key: NodeKey,
    parent: Option<NodeKey>,
    depth: u32,
    placement: Placement,
    content: Arc<BoundaryContent>,
    /// What the node and its subtree draw, in its own space: its content folded
    /// over its children's, whatever patches led here (ADR-0304 §4).
    drawn: Scope,
}

impl NodeRecord {
    pub(crate) fn new(key: NodeKey, content: Arc<BoundaryContent>) -> Self {
        Self {
            key,
            parent: None,
            depth: 0,
            placement: Placement::ZERO,
            content,
            drawn: Scope::EMPTY,
        }
    }

    pub(crate) fn key(&self) -> NodeKey {
        self.key
    }

    /// Whether this is `key`'s record, its slot not reused since.
    pub(crate) fn is(&self, key: NodeKey) -> bool {
        self.key == key
    }

    pub(crate) fn parent(&self) -> Option<NodeKey> {
        self.parent
    }

    pub(crate) fn depth(&self) -> u32 {
        self.depth
    }

    pub(crate) fn content(&self) -> &Arc<BoundaryContent> {
        &self.content
    }

    pub(crate) fn set_parent(&mut self, parent: Option<NodeKey>) {
        self.parent = parent;
    }

    pub(crate) fn set_depth(&mut self, depth: u32) {
        self.depth = depth;
    }

    pub(crate) fn set_placement(&mut self, placement: Placement) {
        self.placement = placement;
    }

    pub(crate) fn placement(&self) -> Placement {
        self.placement
    }

    /// What the node and its subtree draw in its own space, as stored.
    pub(crate) fn scope(&self) -> Scope {
        self.drawn
    }

    /// Stores what the node and its subtree draw.
    pub(crate) fn set_scope(&mut self, drawn: Scope) {
        self.drawn = drawn;
    }

    pub(crate) fn set_content(&mut self, content: Arc<BoundaryContent>) {
        self.content = content;
    }
}

/// One boundary in a version, read through the version that holds it.
#[derive(Debug, Clone, Copy)]
pub struct SceneNode<'a> {
    lineage: Lineage,
    record: &'a NodeRecord,
}

impl<'a> SceneNode<'a> {
    /// The node's id.
    #[must_use]
    pub fn id(self) -> SceneNodeId {
        SceneNodeId::new(self.lineage, self.record.key)
    }

    /// The node whose content names it in a slot, `None` for the root and an
    /// unattached node.
    #[must_use]
    pub fn parent(self) -> Option<SceneNodeId> {
        self.record
            .parent
            .map(|parent| SceneNodeId::new(self.lineage, parent))
    }

    /// How many parents lie above it: 0 for the root and for the top of an
    /// unattached subtree.
    #[must_use]
    pub fn depth(self) -> u32 {
        self.record.depth
    }

    /// Its offset in its parent's slot space.
    #[must_use]
    pub fn placement(self) -> Placement {
        self.record.placement
    }

    /// What it paints.
    #[must_use]
    pub fn content(self) -> &'a Arc<BoundaryContent> {
        &self.record.content
    }

    /// Whether the node and its subtree change no pixel, wherever they land.
    #[must_use]
    pub fn draws_nothing(self) -> bool {
        self.record.scope().local == Reach::Nothing
    }

    /// What the node and its subtree draw in its own space, as the version
    /// stores it for footprints and the cull (ADR-0304 §4).
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn subtree_bounds(self) -> SubtreeBounds {
        let drawn = self.record.drawn;
        SubtreeBounds {
            bounds: drawn.local.bounds(),
            kernel: drawn.kernel,
            turned: drawn.turned,
        }
    }
}

/// What a node and its subtree draw, as a version stores it
/// ([`SceneNode::subtree_bounds`]).
#[cfg(feature = "testing")]
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SubtreeBounds {
    /// In the node's own space, a blur's reach in it.
    pub bounds: super::content::ContentExtent,
    /// The device pixels its filters and moving translations add to it on the surface, past what
    /// `bounds` holds of a filter's lengths.
    pub kernel: f64,
    /// The device pixels at which one that shows what a clip left can stand beside `bounds`, where a
    /// map in the node turned the two.
    pub turned: f64,
}

/// The users of one link, each in the order it entered the index.
#[derive(Debug, Clone, Default)]
pub(crate) struct LinkUsers {
    pub(crate) leaders: SmallVec<[Address; 1]>,
    pub(crate) followers: SmallVec<[Address; 2]>,
}

impl LinkUsers {
    fn is_empty(&self) -> bool {
        self.leaders.is_empty() && self.followers.is_empty()
    }
}

/// The entries that draw one texture.
pub(crate) type TextureUsers = SmallVec<[Address; 2]>;

/// One immutable state of a retained scene.
///
/// Cloning is one reference-count increment; a version keeps every node it
/// was applied with whatever its owner does next, and shares each node it
/// did not change with the version before it.
#[derive(Debug, Clone)]
pub struct SceneVersion(Arc<VersionInner>);

#[derive(Debug, Clone)]
pub(crate) struct VersionInner {
    pub(crate) id: SceneVersionId,
    pub(crate) root: NodeKey,
    /// By slot.
    pub(crate) nodes: Table<NodeRecord>,
    /// By `LayerLink` id.
    pub(crate) links: Table<LinkUsers>,
    /// By `TextureId` value.
    pub(crate) textures: Table<TextureUsers>,
    pub(crate) holders: Holders,
    /// The popups the scene shows.
    pub(crate) popups: Popups,
    /// Total node retirements applied on this lineage.
    pub(crate) retired_total: u64,
    /// What a frame of this version clears to before content.
    pub(crate) background: super::SceneBackground,
}

/// The most emptied version records a [`VersionSpares`] keeps: an apply
/// takes one.
const SPARE_VERSIONS: usize = 2;

/// What versions nobody reads any more held alone, emptied, for the next
/// applies to write into before allocating (ADR-0304 §7).
///
/// Nothing it holds owns a value of the scene, so dropping it frees memory
/// and runs no other code.
#[derive(Debug, Default)]
pub(crate) struct VersionSpares {
    pub(super) nodes: Spares<NodeRecord>,
    links: Spares<LinkUsers>,
    textures: Spares<TextureUsers>,
    /// Of every table of [`Holders`].
    pub(super) holders: Spares<NodeKey>,
    /// Version records whose tables were taken out.
    versions: SmallVec<[Arc<VersionInner>; SPARE_VERSIONS]>,
}

impl VersionSpares {
    /// Moves `other`'s spares in, up to each cap; the rest are freed.
    pub(crate) fn absorb(&mut self, other: &mut Self) {
        self.nodes.absorb(&mut other.nodes);
        self.links.absorb(&mut other.links);
        self.textures.absorb(&mut other.textures);
        self.holders.absorb(&mut other.holders);
        while self.versions.len() < SPARE_VERSIONS {
            let Some(record) = other.versions.pop() else {
                return;
            };
            self.versions.push(record);
        }
        other.versions.clear();
    }

    /// What the writes of its tables cost since this was asked last.
    pub(super) fn take_cost(&mut self) -> TableCost {
        let mut cost = self.nodes.take_cost();
        cost.add(self.links.take_cost());
        cost.add(self.textures.take_cost());
        cost.add(self.holders.take_cost());
        cost
    }

    /// `inner` as a version, in a spare record when one is held.
    pub(crate) fn version(&mut self, inner: VersionInner) -> SceneVersion {
        match self.versions.pop() {
            Some(mut record) => {
                // The spare's tables were taken out: replacing it drops
                // nothing of the scene.
                *Arc::get_mut(&mut record)
                    .expect("BUG: a spare version is held by its pool alone") = inner;
                SceneVersion(record)
            }
            None => SceneVersion::from_inner(inner),
        }
    }

    /// Spares held, of every kind.
    #[cfg(feature = "testing")]
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
            + self.links.len()
            + self.textures.len()
            + self.holders.len()
            + self.versions.len()
    }
}
impl SceneVersion {
    /// Whether no other holder (the raster side, a pipeline, a probe) reads
    /// this version any more.
    pub(crate) fn held_alone(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }

    /// Takes apart a version nobody else holds into `spares`: its record and
    /// every table node no newer version shares. What it alone held drops
    /// here, an annotation's value among them, so a caller runs this with no
    /// borrow held. A version someone else still holds is let go.
    pub(crate) fn harvest(self, spares: &mut VersionSpares, failed: &mut FirstPanic) {
        let mut record = self.0;
        let Some(inner) = Arc::get_mut(&mut record) else {
            return;
        };
        std::mem::take(&mut inner.nodes).harvest(&mut spares.nodes, failed);
        std::mem::take(&mut inner.links).harvest(&mut spares.links, failed);
        std::mem::take(&mut inner.textures).harvest(&mut spares.textures, failed);
        std::mem::take(&mut inner.holders).harvest(&mut spares.holders, failed);
        if spares.versions.len() < SPARE_VERSIONS {
            spares.versions.push(record);
        }
    }

    pub(crate) fn from_inner(inner: VersionInner) -> Self {
        Self(Arc::new(inner))
    }

    pub(crate) fn inner(&self) -> &VersionInner {
        &self.0
    }

    fn lineage(&self) -> Lineage {
        self.0.id.lineage()
    }

    pub(super) fn address(&self, address: Address) -> EntryAddress {
        EntryAddress {
            node: SceneNodeId::new(self.lineage(), address.node),
            entry: address.entry,
        }
    }

    /// Which version this is.
    #[must_use]
    pub fn id(&self) -> SceneVersionId {
        self.0.id
    }

    /// Total number of node retirements applied across this version's lineage,
    /// saturating. A cache keyed by node that sees it grow drops the nodes
    /// it keeps that [`Self::node`] no longer finds; the version names no
    /// retired node, so a retiring patch allocates nothing for the cache.
    #[must_use]
    pub fn retired_count(&self) -> u64 {
        self.0.retired_total
    }

    /// What a frame of this version clears to before content (ADR-0469 §1):
    /// the background the last patch set ([`SceneWriter::set_background`](super::SceneWriter::set_background)),
    /// white for a version no patch gave one.
    #[must_use]
    pub fn background(&self) -> super::SceneBackground {
        self.0.background
    }

    /// The node every attached boundary hangs under.
    #[must_use]
    pub fn root(&self) -> SceneNodeId {
        SceneNodeId::new(self.lineage(), self.0.root)
    }

    /// How many nodes the version holds, unattached ones included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.nodes.len()
    }

    /// Whether the version holds no node; never true, since it holds its
    /// root.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.nodes.len() == 0
    }

    /// The node `id` names, `None` when the version holds no node under that
    /// id: another lineage's id and a stale generation included.
    #[must_use]
    pub fn node(&self, id: SceneNodeId) -> Option<SceneNode<'_>> {
        self.held(id).map(|record| SceneNode {
            lineage: self.lineage(),
            record,
        })
    }

    /// Every node, by slot.
    pub fn nodes(&self) -> impl Iterator<Item = SceneNode<'_>> + '_ {
        let lineage = self.lineage();
        self.0
            .nodes
            .iter()
            .map(move |(_, record)| SceneNode { lineage, record })
    }

    /// The leader entries publishing `link`, in the order they entered the
    /// index, unattached nodes included; a scene resolves a follower against
    /// the last attached one.
    pub fn leaders(&self, link: LayerLink) -> impl Iterator<Item = EntryAddress> + '_ {
        self.0
            .links
            .get(link.id())
            .into_iter()
            .flat_map(|users| users.leaders.iter().map(|address| self.address(*address)))
    }

    /// The follower entries positioned against `link`.
    pub fn followers(&self, link: LayerLink) -> impl Iterator<Item = EntryAddress> + '_ {
        self.0
            .links
            .get(link.id())
            .into_iter()
            .flat_map(|users| users.followers.iter().map(|address| self.address(*address)))
    }

    /// The entries that draw `texture`.
    pub fn texture_users(&self, texture: TextureId) -> impl Iterator<Item = EntryAddress> + '_ {
        self.0
            .textures
            .get(texture.get())
            .into_iter()
            .flat_map(|users| users.iter().map(|address| self.address(*address)))
    }

    /// Whether an entry the root reaches draws `texture`: what a new image
    /// of it would damage ([`Self::texture_damage`]). An unattached node's
    /// users draw nothing. It costs the texture's users, each by the depth
    /// of its node.
    #[must_use]
    pub fn draws_texture(&self, texture: TextureId) -> bool {
        let geometry = Geometry::new(&self.0);
        self.0
            .textures
            .get(texture.get())
            .into_iter()
            .flatten()
            .any(|user| geometry.is_attached(user.node))
    }

    /// The layer whose subtree the surface of `popup` shows, with where it stands. Two of a
    /// scene name one popup only while one takes the place of another: the one indexed last is
    /// answered. `None` when the root reaches none.
    #[must_use]
    pub fn popup(&self, popup: PopupId) -> Option<(EntryAddress, &PopupLayer)> {
        let geometry = Geometry::new(&self.0);
        let at = self.0.popups.layer(popup, geometry)?;
        match self.0.record(at.node)?.content().effect_layer(at.entry)? {
            Layer::Popup(layer) => Some((self.address(at), layer)),
            _ => None,
        }
    }

    /// The layers whose subtrees the surface of `popup` shows over its page, cut to it, in the
    /// order the window paints them: each with the map from the space it holds to the device pixels of
    /// the page, from the corner of the page ([`OverPopupsLayer`](crate::OverPopupsLayer)). One
    /// that meets no part of the page is left out.
    pub fn over_popup(&self, popup: PopupId) -> impl Iterator<Item = (EntryAddress, Matrix4)> + '_ {
        let over = self.0.popups.over(popup, Geometry::new(&self.0));
        over.map(|(at, to_page)| (self.address(at), to_page))
    }

    /// The version that last changed what the surface of `popup` shows, `None` where the root
    /// reaches no layer of it. The damage a patch answers is of the window's surface alone: a
    /// popup's is drawn again where this is another version than the one it was drawn from, as
    /// well as for a track ([`Self::popup_moved`]) and a new image of a texture on it
    /// ([`Self::popup_draws`]).
    #[must_use]
    pub fn popup_changed(&self, popup: PopupId) -> Option<SceneVersionId> {
        self.0.popups.changed(popup)
    }

    /// Whether the root reaches a layer of any popup.
    #[must_use]
    pub fn shows_popups(&self) -> bool {
        self.0.popups.is_shown()
    }

    /// Whether a track draws anything the surface of `popup` shows otherwise at `to` than at
    /// `from`.
    #[must_use]
    pub fn popup_moved(&self, popup: PopupId, from: TrackTime, to: TrackTime) -> bool {
        super::popups::page_moved(&self.0, popup, (from, to))
    }

    /// Whether the surface of `popup` shows one of `textures`, so a new image of it draws the page
    /// again: neither [`Self::popup_changed`] nor [`Self::texture_damage`] says so. It costs the
    /// users of `textures`, each by the depth of its node, and nothing without a popup.
    #[must_use]
    pub fn popup_draws(
        &self,
        popup: PopupId,
        textures: impl IntoIterator<Item = TextureId>,
    ) -> bool {
        super::popups::page_draws(&self.0, popup, textures)
    }

    /// The transform the renderer applies at the follower entry `at` so its
    /// content lands on its leader under ADR-0276's rule, read off the version
    /// in place; the `testing` feature's `resolve_follower_transform` answers
    /// the same over `Self::flatten`'s tree. `None` when nothing is drawn or
    /// hit there: `at` is not an attached follower of this version, it is
    /// unlinked and hidden, a clip
    /// on the leader's chain leaves out its anchor under
    /// [`LeaderClip::Hide`](crate::LeaderClip::Hide), a chain is singular or
    /// not finite, or followers nest past the limit.
    #[must_use]
    pub fn follower_transform(&self, at: EntryAddress) -> Option<Matrix4> {
        if at.node.lineage() != self.lineage() {
            return None;
        }
        let record = self.0.record(at.node.key())?;
        if !matches!(
            record.content().effect_layer(at.entry),
            Some(crate::Layer::Follower(_))
        ) {
            return None;
        }
        let geometry = Geometry::shown(&self.0);
        if !geometry.is_attached(at.node.key()) {
            return None;
        }
        geometry
            .resolve(
                Address {
                    node: at.node.key(),
                    entry: at.entry,
                },
                0,
            )
            .ok()
    }

    /// Where the leader publishing `link` has its top-left corner on the
    /// surface, as the `testing` feature's `leader_origin` answers over
    /// `Self::flatten`'s tree: `None` without an attached leader, or when a
    /// transform on its chain is singular or not finite, or a follower on it
    /// resolves to nothing.
    #[must_use]
    pub fn leader_origin(&self, link: LayerLink) -> Option<Point<f64>> {
        Geometry::shown(&self.0).leader_origin(link)
    }

    /// Where the leader publishing `link` is drawn on the surface: the map
    /// from its local space and the part of the surface the clips on its
    /// chain leave it, over the chain [`Self::leader_origin`] reads. `None`
    /// without an attached leader, when its chain is not finite or holds a
    /// follower that resolves to nothing, and when a clip on it has no rect
    /// on the surface: one that is not finite, or one a perspective puts
    /// partly at or behind the eye, which is refused rather than read as no
    /// clip.
    #[must_use]
    pub fn leader_placement(&self, link: LayerLink) -> Option<LeaderPlacement> {
        Geometry::shown(&self.0).leader_placement(link)
    }

    /// The leader publishing `link` that a follower resolves against, the last attached one, as
    /// [`LayerTree::leaders`]' leader answers over `Self::flatten`'s tree; `None` without one.
    ///
    /// [`LayerTree::leaders`]: crate::LayerTree::leaders
    #[must_use]
    pub fn leader(&self, link: LayerLink) -> Option<&crate::LeaderLayer> {
        let users = self.0.links.get(link.id())?;
        let geometry = Geometry::shown(&self.0);
        users
            .leaders
            .iter()
            .rev()
            .filter(|at| geometry.is_attached(at.node))
            .find_map(
                |at| match self.0.record(at.node)?.content().effect_layer(at.entry) {
                    Some(crate::Layer::Leader(leader)) => Some(leader),
                    _ => None,
                },
            )
    }

    /// The nodes whose content holds an effect that reads pixels outside the
    /// content under it (a backdrop or image filter), by slot.
    pub fn filtered_nodes(&self) -> impl Iterator<Item = SceneNodeId> + '_ {
        let lineage = self.lineage();
        self.0
            .holders
            .of(Feature::Closure)
            .map(move |key| SceneNodeId::new(lineage, key))
    }

    /// The last time a track of the scene settles at, `None` for a scene that states no
    /// track (ADR-0439 §4): until then what the scene shows changes with time alone, and
    /// the raster side samples it at each tick. Reads the nodes that state a track and no
    /// other, and allocates nothing.
    #[must_use]
    pub fn tracks_settle_at(&self) -> Option<TrackTime> {
        let geometry = Geometry::new(&self.0);
        self.0
            .holders
            .of(Feature::Track)
            .filter(|&key| geometry.is_attached(key))
            .filter_map(|key| self.0.record(key)?.content().tracks_settle_at())
            .max()
    }

    /// When the last track that comes to rest does (ADR-0439 §6), whatever moves without end beside
    /// it; `None` for a scene with no other track than such. Reads each layer that states a track and
    /// allocates nothing.
    #[must_use]
    pub fn tracks_rest_at(&self) -> Option<TrackTime> {
        let geometry = Geometry::new(&self.0);
        (self.0.holders.of(Feature::Track))
            .filter(|&key| geometry.is_attached(key))
            .filter_map(|key| Some(self.0.record(key)?.content()))
            .flat_map(|content| content.tracked_layers())
            .filter_map(|(_, layer)| layer.track_settles_at())
            .filter(|settles| *settles < TrackTime::REST)
            .max()
    }

    /// A reader of what can reach `rect`, in surface pixels: what the raster
    /// side asks to skip an entry of a boundary outside a partial frame's
    /// damage (ADR-0304 §9). See [`SubtreeCull`].
    #[must_use]
    pub fn subtree_cull(&self, rect: Rect<f64>) -> SubtreeCull<'_> {
        self.subtree_cull_with(rect, SubtreeCullScratch::default())
    }

    /// As [`Self::subtree_cull`], of what can reach any rect of `region`: one
    /// walk reads what a walk per rect would, and skips what lies between
    /// them.
    #[must_use]
    pub fn region_cull(&self, region: &Region) -> SubtreeCull<'_> {
        self.region_cull_with(region, SubtreeCullScratch::default())
    }

    /// As [`Self::region_cull`], in the room `scratch` holds: a walk as deep
    /// as one before it asks the heap for nothing (ADR-0463 §6). Take the
    /// room back with [`SubtreeCull::into_scratch`].
    #[must_use]
    pub fn region_cull_with(
        &self,
        region: &Region,
        scratch: SubtreeCullScratch,
    ) -> SubtreeCull<'_> {
        let rects = match region.rects() {
            [_] => SmallVec::new(),
            rects => rects.iter().map(|rect| rect.to_rect()).collect(),
        };
        SubtreeCull::over(self, region.bounds().to_rect(), rects, scratch)
    }

    /// As [`Self::subtree_cull`], in the room `scratch` holds: a walk as deep
    /// as one before it asks the heap for nothing (ADR-0463 §6). Take the
    /// room back with [`SubtreeCull::into_scratch`].
    #[must_use]
    pub fn subtree_cull_with(
        &self,
        rect: Rect<f64>,
        scratch: SubtreeCullScratch,
    ) -> SubtreeCull<'_> {
        SubtreeCull::over(self, rect, SmallVec::new(), scratch)
    }

    /// The record of the node `id` names, as [`Self::node`] finds it.
    pub(crate) fn held(&self, id: SceneNodeId) -> Option<&NodeRecord> {
        (id.lineage() == self.lineage())
            .then(|| self.0.record(id.key()))
            .flatten()
    }

    /// `region`, on a surface of `surface` pixels, closed over what this
    /// version's filters and destination-reading chunks read where it
    /// redraws them with its tracks at `at` (ADR-0304 §6): what the raster
    /// side redraws when the damage it owes joins more than one publication,
    /// each closed under its own version.
    #[must_use]
    pub fn close_damage(
        &self,
        region: DamageRegion,
        surface: (u32, u32),
        at: TrackTime,
        scratch: &mut RedrawScratch,
    ) -> DamageRegion {
        super::footprint::close_damage(&self.0, region, surface, at, scratch)
    }

    /// What new images of `textures` damage on a surface of `surface`
    /// pixels: the device footprint of every attached entry of this version
    /// that draws one of them, closed over what its filters and
    /// destination-reading chunks read (ADR-0304 §9). `Unchanged` when no
    /// attached entry draws one. It costs the users of `textures`, read off
    /// the texture index, each by the depth of its node; when they damage
    /// anything, the closure reads this version's filtered nodes too. It
    /// works in `scratch`, which the caller keeps between frames.
    #[must_use]
    pub fn texture_damage(
        &self,
        textures: impl IntoIterator<Item = TextureId>,
        surface: (u32, u32),
        scratch: &mut RedrawScratch,
    ) -> DamageRegion {
        super::footprint::texture_damage(&self.0, textures, surface, scratch)
    }

    /// What this version's tracks change on a surface of `surface` pixels
    /// between its picture at `from` and its picture at `to` (ADR-0530 §1):
    /// where each layer a track moved or faded in between was and is, closed
    /// over what its filters and destination-reading chunks read.
    /// `Unchanged` for a version with no track, or none that shows the two
    /// times apart. A layer that differs from another version's is that
    /// version's patch's to damage, at whatever time either was drawn.
    #[must_use]
    pub fn track_damage(
        &self,
        from: TrackTime,
        to: TrackTime,
        surface: (u32, u32),
        scratch: &mut RedrawScratch,
    ) -> DamageRegion {
        super::footprint::track_damage(&self.0, (from, to), surface, scratch)
    }
}

impl VersionInner {
    /// The record `key` names, `None` for an empty slot or another
    /// generation.
    pub(crate) fn record(&self, key: NodeKey) -> Option<&NodeRecord> {
        self.nodes
            .get(key.table_key())
            .filter(|record| record.is(key))
    }

    /// The slot that names `node` in its parent's content, `None` for one without a parent.
    pub(crate) fn slot_of(&self, node: NodeKey) -> Option<Address> {
        let parent = self.record(node).and_then(NodeRecord::parent)?;
        let entry = (self.record(parent))
            .and_then(|parent| parent.content().slot_entry(node))
            .expect("BUG: a node's parent names it in a slot");
        Some(Address {
            node: parent,
            entry,
        })
    }

    /// Takes every address of a removed node out of the named link and
    /// texture buckets, filtering each bucket once however many removed
    /// entries it held. `links` and `textures` are sorted and deduplicated.
    pub(crate) fn unindex(
        &mut self,
        links: &[u64],
        textures: &[u64],
        removed: impl Fn(NodeKey) -> bool,
        spares: &mut VersionSpares,
    ) {
        let kept = |address: &Address| !removed(address.node);
        self.popups.unindex(&removed);
        for &link in links {
            if let Some(users) = self.links.get_mut(link, &mut spares.links) {
                users.leaders.retain(|address| kept(address));
                users.followers.retain(|address| kept(address));
                if users.is_empty() {
                    self.links.remove(link, &mut spares.links);
                }
            }
        }
        for &texture in textures {
            if let Some(users) = self.textures.get_mut(texture, &mut spares.textures) {
                users.retain(|address| kept(address));
                if users.is_empty() {
                    self.textures.remove(texture, &mut spares.textures);
                }
            }
        }
    }

    /// Puts `node`'s entries in `content` into the indexes.
    pub(crate) fn index(
        &mut self,
        node: NodeKey,
        content: &BoundaryContent,
        spares: &mut VersionSpares,
    ) {
        // Each bucket is unshared once and extended in place, so entries that
        // share a link or a texture cost one copy, not one per entry.
        for (link, role, entry) in content.links() {
            let address = Address {
                node,
                entry: *entry,
            };
            let users = self.links.get_or_default(link.id(), &mut spares.links);
            match role {
                LinkRole::Leader => users.leaders.push(address),
                LinkRole::Follower => users.followers.push(address),
            }
        }
        self.popups.index(node, content);
        for (texture, entry) in content.textures() {
            self.textures
                .get_or_default(texture.get(), &mut spares.textures)
                .push(Address { node, entry });
        }
        self.holders.insert(node, content, &mut spares.holders);
    }
}

#[cfg(any(test, feature = "testing"))]
mod flatten {
    use flui_foundation::LayerId;

    use super::SceneVersion;
    use crate::layer::{Layer, OffsetLayer, PictureLayer};
    use crate::scene::content::Entry;
    use crate::scene::id::SceneNodeId;
    use crate::tree::{LayerNode, LayerTree};

    impl SceneVersion {
        /// The layer tree the version paints from its root: each node an
        /// [`OffsetLayer`] at its placement, each effect its layer, each chunk
        /// a [`PictureLayer`]. Unattached nodes are left out. The tree is
        /// numbered as the version's scene, so a layer id kept from an earlier
        /// version is told apart.
        ///
        /// The oracle the engine's walk of a retained version, and the
        /// version's own reads, are compared against (ADR-0304 §11); test
        /// support, behind the `testing` feature.
        #[must_use]
        pub fn flatten(&self) -> LayerTree {
            let root = self
                .node(self.root())
                .expect("BUG: a version holds its root");
            let mut tree = LayerTree::new(Layer::from(OffsetLayer::new(root.placement().offset())));
            let at = tree.root();
            self.fill(&mut tree, self.root(), at, 0);
            tree
        }

        /// The layer tree `node` paints, rooted at the effect its whole
        /// content sits under when there is one, else at an [`OffsetLayer`]
        /// at its placement: a pipeline's frame node flattens to the tree its
        /// paint built before the scene was retained, rooted at its
        /// device-pixel-ratio layer. `None` when the version holds no such node.
        #[must_use]
        pub fn flatten_node(&self, node: SceneNodeId) -> Option<LayerTree> {
            let held = self.node(node)?;
            let content = held.content();
            let entries = content.entries();
            let enclosing = matches!(entries.first(), Some(Entry::Effect { .. }))
                && entries.iter().skip(1).all(|entry| entry.parent().is_some());
            if enclosing
                && let Some(Entry::Effect { owner, .. }) = entries.first()
                && let Some((_, layer)) = content.effect_layers().next()
            {
                let mut tree = LayerTree::new(LayerNode::new(layer.clone()).with_render(*owner));
                let at = tree.root();
                // An effect over one child at its origin holds that child's
                // content directly: the root boundary under a frame's
                // device-pixel-ratio layer.
                if entries.len() == 2
                    && let Some(Entry::Slot { node: child, .. }) = entries.get(1)
                    && self.node(*child).is_some_and(|child| {
                        child.placement().offset() == flui_foundation::geometry::Offset::ZERO
                    })
                {
                    self.fill(&mut tree, *child, at, 0);
                } else {
                    self.fill(&mut tree, node, at, 1);
                }
                return Some(tree);
            }
            let mut tree = LayerTree::new(Layer::from(OffsetLayer::new(held.placement().offset())));
            let at = tree.root();
            self.fill(&mut tree, node, at, 0);
            Some(tree)
        }

        /// Pushes the entries of `node` from `skip` on, and the nodes they
        /// slot, under `at`; an entry under a skipped one goes under `at`.
        fn fill(&self, tree: &mut LayerTree, node: SceneNodeId, at: LayerId, skip: usize) {
            let mut pending = vec![(node, at, skip)];
            while let Some((id, at, skip)) = pending.pop() {
                let node = self
                    .node(id)
                    .expect("BUG: a slot names a node of its version");
                let content = node.content();
                let mut placed: Vec<LayerId> = Vec::with_capacity(content.entries().len());
                // The effects are in paint order, so a cursor walks their layers.
                let mut layers = content.effect_layers().map(|(_, layer)| layer);
                for (position, entry) in content.entries().iter().enumerate() {
                    let effect_layer = match entry {
                        Entry::Effect { .. } => layers.next(),
                        Entry::Chunk { .. } | Entry::Slot { .. } => None,
                    };
                    if position < skip {
                        placed.push(at);
                        continue;
                    }
                    let parent = entry.parent().map_or(at, |index| placed[index.get()]);
                    let layer = match entry {
                        Entry::Effect { owner, .. } => tree.push_child(
                            parent,
                            LayerNode::new(
                                effect_layer
                                    .expect("BUG: each effect entry has a layer")
                                    .clone(),
                            )
                            .with_render(*owner),
                        ),
                        Entry::Chunk { chunk, .. } => tree.push_child(
                            parent,
                            LayerNode::new(Layer::from(PictureLayer::new(
                                chunk.commands().clone(),
                            )))
                            .with_render(chunk.owner()),
                        ),
                        Entry::Slot { node: child, .. } => {
                            let placement = self
                                .node(*child)
                                .expect("BUG: a slot names a node of its version")
                                .placement();
                            let offset = tree.push_child(
                                parent,
                                Layer::from(OffsetLayer::new(placement.offset())),
                            );
                            pending.push((*child, offset, 0));
                            offset
                        }
                    };
                    placed.push(layer);
                }
            }
        }
    }
}

pub use annotations::AnnotationScratch;

mod annotations {
    use std::any::Any;
    use std::sync::Arc;

    use flui_foundation::geometry::Point;
    use smallvec::SmallVec;

    use super::{Address, EntryAddress, Feature, NodeKey, SceneVersion};
    use crate::layer::Layer;
    use crate::scene::content::EntryIndex;

    /// The working vectors of [`SceneVersion::find_annotation_with`], kept by
    /// a caller that probes every frame so a probe allocates only when a
    /// region stands deeper than those before it.
    #[derive(Debug, Default)]
    pub struct AnnotationScratch {
        /// The way from the root to the region read: the slot in each content above it, then its
        /// own entry. Later in paint order is greater, and a region is greater than one around it.
        way: SmallVec<[EntryIndex; 16]>,
        /// The way to the topmost region found.
        topmost: SmallVec<[EntryIndex; 16]>,
        /// The nodes on `way`, the region's own last.
        nodes: SmallVec<[NodeKey; 16]>,
        /// The effects over the entry read in its content, innermost first.
        above: SmallVec<[EntryIndex; 16]>,
    }

    impl SceneVersion {
        /// The topmost `T` an annotated region holds at `point` on the
        /// surface, as the `testing` feature's `LayerTree::find_annotation`
        /// answers over `Self::flatten`'s tree, read off the version without
        /// building it.
        #[must_use]
        pub fn find_annotation<T: Any + Send + Sync>(&self, point: Point<f64>) -> Option<Arc<T>> {
            self.find_annotation_with(point, &mut AnnotationScratch::default())
        }

        /// [`Self::find_annotation`], working in `scratch`'s vectors: a probe
        /// made every frame keeps one and asks the heap for nothing once it
        /// holds room for the scene's depth.
        ///
        /// It reads the regions of the scene and the chain over each, so a scene without one
        /// costs nothing, however many boundaries it holds.
        #[must_use]
        pub fn find_annotation_with<T: Any + Send + Sync>(
            &self,
            point: Point<f64>,
            scratch: &mut AnnotationScratch,
        ) -> Option<Arc<T>> {
            if !(point.x.is_finite() && point.y.is_finite()) {
                return None;
            }
            let AnnotationScratch {
                way,
                topmost,
                nodes,
                above,
            } = scratch;
            let mut found = None;
            for node in self.0.holders.of(Feature::Annotation) {
                let Some(record) = self.0.record(node) else {
                    continue;
                };
                if !self.way_to(node, way, nodes) {
                    continue;
                }
                let mut within = None;
                for &entry in record.content().annotated().iter().rev() {
                    let layer = record.content().effect_layer(entry);
                    let Some(Layer::AnnotatedRegion(region)) = layer else {
                        continue;
                    };
                    let Some(value) = region.value().downcast::<T>() else {
                        continue;
                    };
                    way.push(entry);
                    if found.is_some() && *way <= *topmost {
                        // The regions before it lie lower still.
                        break;
                    }
                    let at =
                        *within.get_or_insert_with(|| self.point_in_node(nodes, way, above, point));
                    let at = at.and_then(|at| self.point_under(node, entry, above, at));
                    if at.is_some_and(|at| {
                        region.is_sized_by_parent() || region.bounds().contains(at)
                    }) {
                        found = Some(value);
                        topmost.clear();
                        topmost.extend_from_slice(way);
                        break;
                    }
                    way.pop();
                }
            }
            found
        }

        /// Fills `way` with the slots from the root down to `node`, and `nodes` with the nodes that
        /// hold them and `node` itself; whether the root reaches it.
        fn way_to(
            &self,
            node: NodeKey,
            way: &mut SmallVec<[EntryIndex; 16]>,
            nodes: &mut SmallVec<[NodeKey; 16]>,
        ) -> bool {
            way.clear();
            nodes.clear();
            nodes.push(node);
            while let Some(slot) = nodes.last().and_then(|&node| self.0.slot_of(node)) {
                way.push(slot.entry);
                nodes.push(slot.node);
            }
            way.reverse();
            nodes.reverse();
            nodes.first() == Some(&self.0.root)
        }

        /// `point` on the surface in the space of the last of `nodes`, through the slot of `way` in
        /// each of the others; `None` where an effect on the way does not take it.
        fn point_in_node(
            &self,
            nodes: &[NodeKey],
            way: &[EntryIndex],
            above: &mut SmallVec<[EntryIndex; 16]>,
            point: Point<f64>,
        ) -> Option<Point<f64>> {
            let mut at = point;
            for (index, &node) in nodes.iter().enumerate() {
                let offset = self.0.record(node)?.placement().offset();
                at = Point::new(at.x - offset.dx, at.y - offset.dy);
                if index + 1 < nodes.len() {
                    at = self.point_under(node, way[index], above, at)?;
                }
            }
            (at.x.is_finite() && at.y.is_finite()).then_some(at)
        }

        /// `point` in `node`'s space in the one the effects over the entry at `entry` leave it, `None`
        /// where one of them does not take it.
        fn point_under(
            &self,
            node: NodeKey,
            entry: EntryIndex,
            above: &mut SmallVec<[EntryIndex; 16]>,
            point: Point<f64>,
        ) -> Option<Point<f64>> {
            let content = self.0.record(node)?.content();
            let entries = content.entries();
            above.clear();
            above.extend(std::iter::successors(
                entries[entry.get()].parent(),
                |effect| entries[effect.get()].parent(),
            ));
            above.iter().rev().try_fold(point, |at, &effect| {
                self.point_in(node, content.effect_layer(effect)?, effect, at)
            })
        }

        /// `point` in the effect's own space, `None` where its clip leaves it out.
        fn point_in(
            &self,
            node: NodeKey,
            layer: &Layer,
            entry: EntryIndex,
            point: Point<f64>,
        ) -> Option<Point<f64>> {
            let address = self.address(Address { node, entry });
            self.point_in_effect(address, layer, point)
                .filter(|at| layer.clip_admits(*at))
        }

        /// `point` in the effect's own space, `None` when its placement
        /// cannot be inverted or resolved.
        fn point_in_effect(
            &self,
            address: EntryAddress,
            layer: &Layer,
            point: Point<f64>,
        ) -> Option<Point<f64>> {
            let transform = match layer {
                Layer::Transform(transform) => transform.transform(),
                Layer::Follower(_) => self.follower_transform(address)?,
                _ => {
                    let offset = layer.local_translation();
                    let local = Point::new(point.x - offset.dx, point.y - offset.dy);
                    return (local.x.is_finite() && local.y.is_finite()).then_some(local);
                }
            };
            let inverse = transform.flattened().try_inverse()?;
            let (x, y) = inverse.unproject_to_plane(point.x, point.y)?;
            (x.is_finite() && y.is_finite()).then_some(Point::new(x, y))
        }
    }
}
