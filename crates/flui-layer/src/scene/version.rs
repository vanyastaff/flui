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
use super::geometry::{Geometry, Scope};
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
    pub bounds: super::content::Bounds,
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
    /// The nodes whose content holds an effect that reads pixels outside the
    /// content under it, by slot.
    pub(crate) filtered: Table<NodeKey>,
    /// The nodes whose content states a track (ADR-0439 §4), by slot.
    pub(crate) tracked: Table<NodeKey>,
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
    nodes: Spares<NodeRecord>,
    links: Spares<LinkUsers>,
    textures: Spares<TextureUsers>,
    filtered: Spares<NodeKey>,
    tracked: Spares<NodeKey>,
    /// Version records whose tables were taken out.
    versions: SmallVec<[Arc<VersionInner>; SPARE_VERSIONS]>,
}

impl VersionSpares {
    /// Moves `other`'s spares in, up to each cap; the rest are freed.
    pub(crate) fn absorb(&mut self, other: &mut Self) {
        self.nodes.absorb(&mut other.nodes);
        self.links.absorb(&mut other.links);
        self.textures.absorb(&mut other.textures);
        self.filtered.absorb(&mut other.filtered);
        self.tracked.absorb(&mut other.tracked);
        while self.versions.len() < SPARE_VERSIONS {
            let Some(record) = other.versions.pop() else {
                return;
            };
            self.versions.push(record);
        }
        other.versions.clear();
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
            + self.filtered.len()
            + self.tracked.len()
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
        std::mem::take(&mut inner.filtered).harvest(&mut spares.filtered, failed);
        std::mem::take(&mut inner.tracked).harvest(&mut spares.tracked, failed);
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

    fn address(&self, address: Address) -> EntryAddress {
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
    /// order they were indexed: each with the map from the space it holds to the device pixels of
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
        let geometry = Geometry::shown(&self.0);
        self.leaders(link)
            .filter(|at| geometry.is_attached(at.node.key()))
            .filter_map(
                |at| match self.node(at.node)?.content().effect_layer(at.entry) {
                    Some(crate::Layer::Leader(leader)) => Some(leader),
                    _ => None,
                },
            )
            .last()
    }

    /// The nodes whose content holds an effect that reads pixels outside the
    /// content under it (a backdrop or image filter), by slot.
    pub fn filtered_nodes(&self) -> impl Iterator<Item = SceneNodeId> + '_ {
        let lineage = self.lineage();
        self.0
            .filtered
            .iter()
            .map(move |(_, key)| SceneNodeId::new(lineage, *key))
    }

    /// The last time a track of the scene settles at, `None` for a scene that states no
    /// track (ADR-0439 §4): until then what the scene shows changes with time alone, and
    /// the raster side samples it at each tick. Reads the nodes that state a track and no
    /// other, and allocates nothing.
    #[must_use]
    pub fn tracks_settle_at(&self) -> Option<TrackTime> {
        self.0
            .tracked
            .iter()
            .filter_map(|(_, key)| self.0.record(*key)?.content().tracks_settle_at())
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
        let rects = match region.rects() {
            [_] => SmallVec::new(),
            rects => rects.iter().map(|rect| rect.to_rect()).collect(),
        };
        SubtreeCull::over(
            self,
            region.bounds().to_rect(),
            rects,
            SubtreeCullScratch::default(),
        )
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
    /// Lends the tables the spares their writes take before allocating.
    pub(crate) fn lend_spares(&mut self, spares: &mut VersionSpares) {
        self.nodes.lend_spares(&mut spares.nodes);
        self.links.lend_spares(&mut spares.links);
        self.textures.lend_spares(&mut spares.textures);
        self.filtered.lend_spares(&mut spares.filtered);
        self.tracked.lend_spares(&mut spares.tracked);
    }

    /// Hands back the spares the tables' writes left.
    pub(crate) fn return_spares(&mut self, spares: &mut VersionSpares) {
        self.nodes.return_spares(&mut spares.nodes);
        self.links.return_spares(&mut spares.links);
        self.textures.return_spares(&mut spares.textures);
        self.filtered.return_spares(&mut spares.filtered);
        self.tracked.return_spares(&mut spares.tracked);
    }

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
        cost: &mut TableCost,
    ) {
        let kept = |address: &Address| !removed(address.node);
        self.popups.unindex(&removed);
        for &link in links {
            if let Some(users) = self.links.get_mut(link, cost) {
                users.leaders.retain(|address| kept(address));
                users.followers.retain(|address| kept(address));
                if users.is_empty() {
                    self.links.remove(link, cost);
                }
            }
        }
        for &texture in textures {
            if let Some(users) = self.textures.get_mut(texture, cost) {
                users.retain(|address| kept(address));
                if users.is_empty() {
                    self.textures.remove(texture, cost);
                }
            }
        }
    }

    /// Puts `node`'s entries in `content` into the indexes.
    pub(crate) fn index(&mut self, node: NodeKey, content: &BoundaryContent, cost: &mut TableCost) {
        // Each bucket is unshared once and extended in place, so entries that
        // share a link or a texture cost one copy, not one per entry.
        for (link, role, entry) in content.links() {
            let address = Address {
                node,
                entry: *entry,
            };
            let users = self.links.get_or_default(link.id(), cost);
            match role {
                LinkRole::Leader => users.leaders.push(address),
                LinkRole::Follower => users.followers.push(address),
            }
        }
        self.popups.index(node, content);
        for (texture, entry) in content.textures() {
            self.textures
                .get_or_default(texture.get(), cost)
                .push(Address { node, entry });
        }
        if content.is_filtered() {
            self.filtered.insert(node.table_key(), node, cost);
        }
        if content.tracks_settle_at().is_some() {
            self.tracked.insert(node.table_key(), node, cost);
        }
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
                if let [_, Entry::Slot { node: child, .. }] = entries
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

    use super::{EntryAddress, SceneVersion};
    use crate::layer::Layer;
    use crate::scene::content::{Entry, EntryIndex};
    use crate::scene::id::SceneNodeId;

    /// The working vector of [`SceneVersion::find_annotation_with`], kept by
    /// a caller that probes every frame so a probe allocates only when the
    /// scene outgrows what an earlier one held: one point per effect of the
    /// boundaries on the walk's path, the first 32 inline.
    #[derive(Debug, Default)]
    pub struct AnnotationScratch {
        /// Each effect's point in its own space, by its position among its
        /// content's effects, each walked content's after its parent's.
        points: Points,
    }

    type Points = SmallVec<[Option<Point<f64>>; 32]>;

    impl SceneVersion {
        /// The topmost `T` an annotated region holds at `point` on the
        /// surface, as the `testing` feature's `LayerTree::find_annotation`
        /// answers over `Self::flatten`'s tree, read off the version without
        /// building it.
        #[must_use]
        pub fn find_annotation<T: Any + Send + Sync>(&self, point: Point<f64>) -> Option<Arc<T>> {
            self.find_annotation_with(point, &mut AnnotationScratch::default())
        }

        /// [`Self::find_annotation`], walking in `scratch`'s vector: a probe
        /// made every frame keeps one and asks the heap for nothing once it
        /// holds room for the scene's effects.
        #[must_use]
        pub fn find_annotation_with<T: Any + Send + Sync>(
            &self,
            point: Point<f64>,
            scratch: &mut AnnotationScratch,
        ) -> Option<Arc<T>> {
            if !(point.x.is_finite() && point.y.is_finite()) {
                return None;
            }
            let root = self.node(self.root())?;
            let offset = root.placement().offset();
            let local = Point::new(point.x - offset.dx, point.y - offset.dy);
            if !(local.x.is_finite() && local.y.is_finite()) {
                return None;
            }
            self.annotation_in(self.root(), local, &mut scratch.points)
        }

        /// The topmost `T` in `node`'s content at `point`, in the node's own
        /// space. Its effects' points go into `points` past what it holds,
        /// which is left as it was found, so the walk holds the points of
        /// one path of boundaries at a time.
        fn annotation_in<T: Any + Send + Sync>(
            &self,
            node: SceneNodeId,
            point: Point<f64>,
            points: &mut Points,
        ) -> Option<Arc<T>> {
            let base = points.len();
            let found = self.annotation_in_content(node, point, points, base);
            points.truncate(base);
            found
        }

        /// [`Self::annotation_in`]'s walk, its content's effects at
        /// `points[base..]`.
        fn annotation_in_content<T: Any + Send + Sync>(
            &self,
            node: SceneNodeId,
            point: Point<f64>,
            points: &mut Points,
            base: usize,
        ) -> Option<Arc<T>> {
            let content = Arc::clone(self.node(node)?.content());
            let entries = content.entries();
            // Only effects and slots can hold a region, so the walk reads the
            // content's structural entries and never its chunks: a frame that
            // asks for the system chrome's style costs the content's effects
            // and slots, however many runs its boundary painted.
            let structural = content.structural();
            // Each effect's point in its own space, by its position among the
            // effects (`points[base..]`), `None` where the effect, or one it
            // sits under, does not take `point`. An entry's parent is always
            // an effect.
            let point_under =
                |points: &[Option<Point<f64>>], parent: Option<EntryIndex>| match parent {
                    None => Some(point),
                    Some(parent) => content
                        .effect_position(parent)
                        .and_then(|at| points[base + at]),
                };
            for &index in structural {
                let entry = &entries[index.get()];
                if let Entry::Effect { .. } = entry {
                    let layer = content.layer_at(points.len() - base);
                    let at = point_under(points, entry.parent()).and_then(|under| {
                        self.point_in_effect(node, index.get(), layer, under)
                            .filter(|at| layer.clip_admits(*at))
                    });
                    points.push(at);
                }
            }
            // Reversed paint order is the tree's topmost-first order: an
            // effect's descendants and later siblings come before it.
            let mut effect = points.len() - base;
            for &index in structural.iter().rev() {
                match &entries[index.get()] {
                    Entry::Effect { .. } => {
                        effect -= 1;
                        if let Layer::AnnotatedRegion(region) = content.layer_at(effect)
                            && let Some(at) = points[base + effect]
                            && (region.is_sized_by_parent() || region.bounds().contains(at))
                            && let Some(value) = region.value().downcast::<T>()
                        {
                            return Some(value);
                        }
                    }
                    Entry::Slot {
                        node: child,
                        parent,
                    } => {
                        let Some(under) = point_under(points, *parent) else {
                            continue;
                        };
                        let Some(placed) = self.node(*child) else {
                            continue;
                        };
                        let offset = placed.placement().offset();
                        // The child's effects go past this content's and are
                        // let go when it returns.
                        if let Some(found) = self.annotation_in(
                            *child,
                            Point::new(under.x - offset.dx, under.y - offset.dy),
                            points,
                        ) {
                            return Some(found);
                        }
                    }
                    // The structural entries hold no chunk.
                    Entry::Chunk { .. } => {}
                }
            }
            None
        }

        /// `point` in the effect's own space, `None` when its placement
        /// cannot be inverted or resolved.
        fn point_in_effect(
            &self,
            node: SceneNodeId,
            index: usize,
            layer: &Layer,
            point: Point<f64>,
        ) -> Option<Point<f64>> {
            let transform = match layer {
                Layer::Transform(transform) => transform.transform(),
                Layer::Follower(_) => self.follower_transform(EntryAddress {
                    node,
                    entry: crate::scene::content::EntryIndex::at(index),
                })?,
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
