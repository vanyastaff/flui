//! A persistent scene version and its indexes (ADR-0304 §1).

use std::sync::Arc;

use flui_painting::paint::TextureId;
use smallvec::SmallVec;

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};

use super::content::{BlockHolds, BoundaryContent, Bounds, Entry, EntryIndex, LinkRole};
use super::footprint::TextureDamageScratch;
use super::geometry::{Folded, Geometry, Links, Reach, Scope};
use super::id::{Lineage, NodeKey, SceneNodeId, SceneVersionId};
use super::owner::Placement;
use super::table::{Spares, Table, TableCost};
use crate::damage::{DamageRegion, Region};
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
    pub clip: Option<Rect<f64>>,
}

/// Where an entry sits: its boundary's node and its index in that content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    subtree: Bounds,
    /// How far, in device pixels, the filters in the subtree spread past
    /// `subtree` once it is mapped to the surface; folded with it.
    kernel: f64,
}

impl NodeRecord {
    pub(crate) fn new(key: NodeKey, content: Arc<BoundaryContent>) -> Self {
        Self {
            key,
            parent: None,
            depth: 0,
            placement: Placement::ZERO,
            content,
            subtree: Bounds::Finite(Rect::ZERO),
            kernel: 0.0,
        }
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

    pub(crate) fn subtree(&self) -> Bounds {
        self.subtree
    }

    pub(crate) fn kernel(&self) -> f64 {
        self.kernel
    }

    /// What the node and its subtree draw in its own space, as stored.
    pub(crate) fn scope(&self) -> Scope {
        Scope {
            local: Reach::of(self.subtree),
            kernel: self.kernel,
        }
    }

    pub(crate) fn set_subtree(&mut self, subtree: Bounds, kernel: f64) {
        self.subtree = subtree;
        self.kernel = kernel;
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
    /// stores it for footprints and the cull (ADR-0304 §4), and how far, in
    /// device pixels, their filters spread that on the surface.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn subtree_bounds(self) -> (Bounds, f64) {
        (self.record.subtree, self.record.kernel)
    }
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
    pub(crate) fn harvest(self, spares: &mut VersionSpares) {
        let mut record = self.0;
        let Some(inner) = Arc::get_mut(&mut record) else {
            return;
        };
        std::mem::take(&mut inner.nodes).harvest(&mut spares.nodes);
        std::mem::take(&mut inner.links).harvest(&mut spares.links);
        std::mem::take(&mut inner.textures).harvest(&mut spares.textures);
        std::mem::take(&mut inner.filtered).harvest(&mut spares.filtered);
        std::mem::take(&mut inner.tracked).harvest(&mut spares.tracked);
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
        if id.lineage() != self.lineage() {
            return None;
        }
        self.0.record(id.key()).map(|record| SceneNode {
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

    /// The size of the leader publishing `link` that a follower resolves
    /// against, the last attached one, as [`LayerTree::leaders`]' leader
    /// answers over `Self::flatten`'s tree; `None` without one.
    ///
    /// [`LayerTree::leaders`]: crate::LayerTree::leaders
    #[must_use]
    pub fn leader_size(&self, link: LayerLink) -> Option<Size<f64>> {
        let geometry = Geometry::shown(&self.0);
        self.leaders(link)
            .filter(|at| geometry.is_attached(at.node.key()))
            .filter_map(
                |at| match self.node(at.node)?.content().effect_layer(at.entry) {
                    Some(crate::Layer::Leader(leader)) => Some(leader.size()),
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

    /// A reader of which subtrees and chunks can reach `rect`, in surface
    /// pixels: what the raster side asks to skip a boundary or a chunk outside
    /// a partial frame's damage (ADR-0304 §9). See [`SubtreeCull`].
    #[must_use]
    pub fn subtree_cull(&self, rect: Rect<f64>) -> SubtreeCull<'_> {
        SubtreeCull {
            version: self,
            rect,
            rects: SmallVec::new(),
            path: CullPath::Inline(SmallVec::new()),
            scratch: Links::new(),
            tests: 0,
            met: None,
        }
    }

    /// As [`Self::subtree_cull`], of which subtrees and chunks can reach any
    /// rect of `region`: one walk reads what a walk per rect would, and skips
    /// what lies between them.
    #[must_use]
    pub fn region_cull(&self, region: &Region) -> SubtreeCull<'_> {
        let mut cull = self.subtree_cull(region.bounds().to_rect());
        if let [_, _, ..] = region.rects() {
            cull.rects
                .extend(region.rects().iter().map(|rect| rect.to_rect()));
        }
        cull
    }

    /// As [`Self::subtree_cull`], reusing `scratch`'s path buffer across
    /// frames so a scene deeper than eight boundaries allocates nothing on a
    /// warm walk (ADR-0463 §6). Hand the buffer back with
    /// [`SubtreeCull::into_scratch`].
    #[must_use]
    pub fn subtree_cull_with(
        &self,
        rect: Rect<f64>,
        mut scratch: SubtreeCullScratch,
    ) -> SubtreeCull<'_> {
        scratch.path.clear();
        SubtreeCull {
            version: self,
            rect,
            rects: SmallVec::new(),
            path: CullPath::Scratch(scratch.path),
            scratch: Links::new(),
            tests: 0,
            met: None,
        }
    }

    /// `region`, on a surface of `surface` pixels, closed over what this
    /// version's filters and destination-reading chunks read where it
    /// redraws (ADR-0304 §6): what the raster side redraws when the damage it
    /// owes joins more than one publication, each closed under its own
    /// version.
    #[must_use]
    pub fn close_damage(&self, region: DamageRegion, surface: (u32, u32)) -> DamageRegion {
        let mut cost = super::footprint::FootprintCost::default();
        let mut closures = crate::damage::closure::Closures::new();
        super::footprint::close_filtered(
            region,
            &[(Geometry::shown(&self.0), &self.0)],
            surface,
            &mut cost,
            &mut closures,
        )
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
        scratch: &mut TextureDamageScratch,
    ) -> DamageRegion {
        super::footprint::texture_damage(&self.0, textures, surface, scratch)
    }
}

/// Reusable path storage for [`SubtreeCull`] across frames, holding no borrow
/// of any [`SceneVersion`] so a walk deeper than eight boundaries allocates
/// nothing once warmed (ADR-0463 §6).
#[derive(Debug, Default)]
pub struct SubtreeCullScratch {
    path: Vec<Folded>,
}

impl SubtreeCullScratch {
    /// Empty scratch storage with no initial allocation.
    #[must_use]
    pub const fn new() -> Self {
        Self { path: Vec::new() }
    }
}

/// Path storage for [`SubtreeCull`]: inline up to eight boundaries for
/// one-shot culls, or a reusable `Vec` from [`SubtreeCullScratch`].
#[expect(
    clippy::large_enum_variant,
    reason = "one-shot SubtreeCull keeps eight folded nodes inline on the stack without allocating, while reusable culls swap in a Vec"
)]
enum CullPath {
    Inline(SmallVec<[Folded; 8]>),
    Scratch(Vec<Folded>),
}

impl CullPath {
    fn len(&self) -> usize {
        match self {
            Self::Inline(path) => path.len(),
            Self::Scratch(path) => path.len(),
        }
    }

    fn last(&self) -> Option<&Folded> {
        match self {
            Self::Inline(path) => path.last(),
            Self::Scratch(path) => path.last(),
        }
    }

    fn push(&mut self, folded: Folded) {
        match self {
            Self::Inline(path) => path.push(folded),
            Self::Scratch(path) => path.push(folded),
        }
    }

    fn pop(&mut self) -> Option<Folded> {
        match self {
            Self::Inline(path) => path.pop(),
            Self::Scratch(path) => path.pop(),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Inline(path) => path.clear(),
            Self::Scratch(path) => path.clear(),
        }
    }

    fn into_scratch(self) -> SubtreeCullScratch {
        match self {
            Self::Inline(_) => SubtreeCullScratch::new(),
            Self::Scratch(mut path) => {
                path.clear();
                SubtreeCullScratch { path }
            }
        }
    }
}

/// Answers, for each slot and chunk a walk of one version meets, whether
/// what it draws can reach a rect of the surface (ADR-0304 §9).
///
/// It reads each node's stored subtree bounds and filter spread through its
/// chain, as the damage of a patch does, so a subtree a change there can
/// reach is never skipped: an unbounded or non-finite reach meets every
/// rect, a hidden or unattached node or one of another lineage meets none,
/// and edges count as meeting.
///
/// It keeps the chains of the nodes on the walk's current path folded, so a
/// slot or a chunk asked in depth-first paint order costs the effects above
/// it in its node and the clips, filters and extents above that, not the
/// depth of the tree. One asked out of that order rebuilds the path from the
/// root.
pub struct SubtreeCull<'v> {
    version: &'v SceneVersion,
    rect: Rect<f64>,
    /// The rects of a region, whose bounding box `rect` is; empty when `rect`
    /// is all the cull asks about.
    rects: SmallVec<[Rect<f64>; Region::MAX]>,
    /// The folded chain of each node from the root down to the last one
    /// whose subtree met the rect.
    path: CullPath,
    scratch: Links<'v>,
    /// The reaches tested against the rect.
    tests: u64,
    /// The chunk a run of [`Self::chunks_missed`] stopped at, found to meet
    /// the rect: asked about next, it is answered without a test.
    met: Option<EntryAddress>,
}

impl std::fmt::Debug for SubtreeCull<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubtreeCull")
            .field("version", &self.version.id())
            .field("rect", &self.rect)
            .field("depth", &self.path.len())
            .finish_non_exhaustive()
    }
}

impl<'v> SubtreeCull<'v> {
    /// Whether anything `node`'s subtree draws can land in the rect.
    pub fn meets(&mut self, node: SceneNodeId) -> bool {
        if node.lineage() != self.version.lineage() {
            return false;
        }
        let inner = self.version.inner();
        let geometry = Geometry::shown(inner);
        let Some(record) = inner.record(node.key()) else {
            return false;
        };
        let folded = match record.parent() {
            None if node.key() == inner.root => Folded::root(geometry),
            None => return false,
            Some(parent) => {
                if !self.stand_in(geometry, parent) {
                    return false;
                }
                let top = self
                    .path
                    .last()
                    .expect("BUG: standing in a node leaves it on the path");
                let Some(folded) = top.child(geometry, node.key(), &mut self.scratch) else {
                    return false;
                };
                folded
            }
        };
        let meets = self.meets_reach(folded.subtree_reach(geometry));
        if meets {
            // The walk enters it next, and asks for its slots and chunks from
            // there.
            self.path.push(folded);
        }
        meets
    }

    /// How many entries from `at` on a walk that has entered `at`'s node can
    /// skip as chunks that cannot land in the rect: a run of chunks under the
    /// parent of the chunk at `at`, each read through the effects above it in
    /// its node and the node's chain, as [`Self::rects_met_by_chunk`] reads
    /// one. `0` when the chunk at `at` can land there, or `at` names no chunk;
    /// a chunk of a node that is not attached is skipped alone.
    ///
    /// A block of the run's chunks whose union cannot land in the rect is
    /// skipped in one test, and one that can is asked about by the blocks
    /// under it: over a run of `n` chunks under one parent, the boundary
    /// itself or one effect, a walk tests on the order of `log n` reaches per
    /// chunk it enters, not `n` (ADR-0304 §9). Chunks under different effects
    /// share no block and are tested one by one. The chunk a run stops at,
    /// found to meet the rect, is not tested again when the walk asks about
    /// it next.
    pub fn chunks_missed(&mut self, at: EntryAddress) -> usize {
        if self.met.take() == Some(at) {
            return 0;
        }
        if at.node.lineage() != self.version.lineage() {
            return 0;
        }
        let inner = self.version.inner();
        let Some(record) = inner.record(at.node.key()) else {
            return 0;
        };
        let content = record.content();
        let entries = content.entries();
        let start = at.entry.get();
        let Some(&Entry::Chunk { parent, .. }) = entries.get(start) else {
            return 0;
        };
        let geometry = Geometry::shown(inner);
        if !self.stand_in(geometry, at.node.key()) {
            return 1;
        }
        let Self {
            path,
            scratch,
            rect,
            rects,
            tests,
            ..
        } = self;
        let top = path
            .last()
            .expect("BUG: standing in a node leaves it on the path");
        // Every chunk of the run sits under `parent`, so each lands through
        // the chain of the chunk at `at`, built once here; a union of bounds
        // lands inside the union of where each lands.
        let under = match parent {
            None => None,
            Some(_) => top.entry_chain(geometry, at.entry, scratch),
        };
        let chain = under.as_ref().unwrap_or(top);
        let rect = *rect;
        let mut misses = |bounds: Bounds| {
            *tests = tests.saturating_add(1);
            !meets_any(chain.content_reach(geometry, bounds), rect, rects)
        };
        let mut position = start;
        let mut stopped_meeting = false;
        'run: while position < entries.len() {
            // The widest block that starts here and holds only chunks under
            // `parent`, narrowing while one meets the rect.
            for (span, blocks) in content.chunk_levels().rev() {
                if !position.is_multiple_of(span) {
                    continue;
                }
                let Some(block) = blocks.get(position / span) else {
                    continue;
                };
                if block.holds != BlockHolds::ChunksUnder(parent) {
                    continue;
                }
                if misses(block.reach.bounds()) {
                    position = position.saturating_add(span).min(entries.len());
                    continue 'run;
                }
            }
            match entries.get(position) {
                Some(Entry::Chunk {
                    chunk,
                    parent: held,
                }) if *held == parent => {
                    if misses(chunk.bounds()) {
                        position += 1;
                    } else {
                        stopped_meeting = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        if stopped_meeting && position > start {
            self.met = Some(EntryAddress {
                node: at.node,
                entry: EntryIndex::at(position),
            });
        }
        position - start
    }

    /// Returns the reusable path buffer passed to
    /// [`SceneVersion::subtree_cull_with`], cleared with its capacity intact.
    #[must_use]
    pub fn into_scratch(self) -> SubtreeCullScratch {
        self.path.into_scratch()
    }

    /// How many reaches the cull has tested: one for each slot
    /// [`Self::meets`] asked about whose node is attached, one for each block
    /// and each chunk [`Self::chunks_missed`] tested, none for the chunk it
    /// answers from the run before, and one for each address
    /// [`Self::rects_met_by_chunk`] asked about, however many rects. What a
    /// raster walk counts its cull's work by.
    #[must_use]
    pub fn reaches_tested(&self) -> u64 {
        self.tests
    }

    /// How many of `rects` the chunk at `at` can land in, through the effects
    /// above it in its node and the node's chain, edges included: a reach
    /// that is unbounded or not finite meets every rect, and an address that
    /// names no chunk of this version meets none. What a raster planner asks
    /// to count the passes a chunk would be drawn in under one pass per rect
    /// (ADR-0304 §9).
    pub fn rects_met_by_chunk(&mut self, at: EntryAddress, rects: &[Rect<f64>]) -> usize {
        let reach = self.chunk_reach(at);
        self.tests = self.tests.saturating_add(1);
        rects.iter().filter(|&&rect| meets(reach, rect)).count()
    }

    /// Where the chunk at `at` can land, through the effects above it in its
    /// node and the node's chain; [`Reach::Nothing`] for an address that
    /// names no chunk of this version.
    fn chunk_reach(&mut self, at: EntryAddress) -> Reach {
        if at.node.lineage() != self.version.lineage() {
            return Reach::Nothing;
        }
        let inner = self.version.inner();
        let Some(record) = inner.record(at.node.key()) else {
            return Reach::Nothing;
        };
        let Some(Entry::Chunk { chunk, parent }) = record.content().entries().get(at.entry.get())
        else {
            return Reach::Nothing;
        };
        let bounds = chunk.bounds();
        let geometry = Geometry::shown(inner);
        if !self.stand_in(geometry, at.node.key()) {
            return Reach::Nothing;
        }
        let top = self
            .path
            .last()
            .expect("BUG: standing in a node leaves it on the path");
        match parent {
            None => top.content_reach(geometry, bounds),
            Some(_) => top.entry_reach(geometry, at.entry, bounds, &mut self.scratch),
        }
    }

    /// Whether `reach` meets the rect, edges included.
    fn meets_reach(&mut self, reach: Reach) -> bool {
        self.tests = self.tests.saturating_add(1);
        meets_any(reach, self.rect, &self.rects)
    }

    /// Leaves `key` the last node on the path, rebuilding the path from the
    /// root when `key` is not on it; `false` when `key` is not attached.
    fn stand_in(&mut self, geometry: Geometry<'v>, key: NodeKey) -> bool {
        while let Some(top) = self.path.last() {
            if top.key == key {
                return true;
            }
            self.path.pop();
        }
        let mut above: SmallVec<[NodeKey; 16]> = geometry.path_up(key).collect();
        if above.last() != Some(&self.version.inner().root) {
            return false;
        }
        above.pop();
        self.path.push(Folded::root(geometry));
        while let Some(next) = above.pop() {
            let top = self.path.last().expect("BUG: the path holds the root");
            let Some(folded) = top.child(geometry, next, &mut self.scratch) else {
                self.path.clear();
                return false;
            };
            self.path.push(folded);
        }
        true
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

    /// Puts `node`'s entries in `content` into the three indexes.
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
            let layers = content.layers();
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
                    let layer = layers[points.len() - base].as_layer();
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
                        if let Layer::AnnotatedRegion(region) = layers[effect].as_layer()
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
            let inverse = transform.try_inverse()?;
            let (x, y) = inverse.unproject_to_plane(point.x, point.y)?;
            (x.is_finite() && y.is_finite()).then_some(Point::new(x, y))
        }
    }
}

/// Whether `reach` meets `rect` and, unless `rects` is empty, one of them.
fn meets_any(reach: Reach, rect: Rect<f64>, rects: &[Rect<f64>]) -> bool {
    meets(reach, rect) && (rects.is_empty() || rects.iter().any(|&each| meets(reach, each)))
}

/// Whether `reach` meets `rect`, edges included; an unbounded or non-finite
/// reach meets every rect.
fn meets(reach: Reach, rect: Rect<f64>) -> bool {
    match reach {
        Reach::Nothing => false,
        Reach::Rect(reach) => {
            reach.left() <= rect.right()
                && rect.left() <= reach.right()
                && reach.top() <= rect.bottom()
                && rect.top() <= reach.bottom()
        }
        Reach::Unbounded | Reach::NonFinite => true,
    }
}
