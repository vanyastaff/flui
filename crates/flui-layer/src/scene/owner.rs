//! The scene owner: node ids, patches and their all-or-nothing apply
//! (ADR-0304 §3, §7).

use std::num::NonZeroU64;
use std::sync::Arc;

use flui_foundation::IdMint;
use flui_foundation::generation::GenSlots;
use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SurfaceGeneration};
use flui_painting::DisplayList;
use smallvec::SmallVec;

use super::content::{BoundaryContent, Chunk, ContentBuilder, EntryIndex};
use super::footprint::{self, FootprintCost};
use super::id::{ContentVersion, Lineage, NodeKey, SceneNodeId, SceneVersionId};
use super::pending::{Contents, PendingLog};
use super::table::{Table, TableCost};
use super::version::{NodeRecord, SceneVersion, VersionInner, VersionSpares};
use crate::damage::{DamageRegion, FullReason, NonFinite, ResyncReason};
use crate::layer::Effect;

/// A node's offset in its parent's slot space; finite by construction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement(Offset<f64>);

impl Placement {
    /// No offset.
    pub const ZERO: Self = Self(Offset::ZERO);

    /// The placement at `offset`.
    ///
    /// # Errors
    ///
    /// [`NonFinite`] when either coordinate is not finite.
    pub fn try_new(offset: Offset<f64>) -> Result<Self, NonFinite> {
        if offset.is_finite() {
            Ok(Self(offset))
        } else {
            Err(NonFinite)
        }
    }

    /// The offset.
    #[must_use]
    pub fn offset(self) -> Offset<f64> {
        self.0
    }
}

/// One typed change to a scene.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "applying a patch handles every op: a `_` arm would drop a change"
)]
pub enum SceneOp {
    /// Replaces the node's content, or creates the node, unattached until a
    /// parent's slot names it, when the owner minted the id in this patch.
    Publish {
        /// The node.
        node: SceneNodeId,
        /// What it paints now.
        content: Arc<BoundaryContent>,
    },
    /// Moves the node in its parent's slot space without republishing
    /// either content.
    Place {
        /// The node.
        node: SceneNodeId,
        /// Where it stands now.
        placement: Placement,
    },
    /// Frees a node no slot names.
    Retire {
        /// The node.
        node: SceneNodeId,
    },
}

/// Why a patch was refused; the version is as it was before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SceneError {
    /// The id comes from another owner, or from this one before a
    /// [`renew`](SceneOwner::renew).
    #[error("scene node {0:?} belongs to another scene lineage")]
    ForeignNode(SceneNodeId),
    /// The id names no node: minted for the patch, but no `Publish` of it
    /// created the node.
    #[error("scene node {0:?} was never published")]
    UnknownNode(SceneNodeId),
    /// The id's node was retired, or its patch was never applied.
    #[error("scene node {0:?} is stale")]
    StaleNode(SceneNodeId),
    /// A slot still names a retired node, or the patch retires the root.
    #[error("scene node {0:?} is retired while a slot names it")]
    RetiredInUse(SceneNodeId),
    /// Two slots name one node.
    #[error("scene node {0:?} is named by two slots")]
    TwoParents(SceneNodeId),
    /// A slot names the node it sits in or one of its ancestors, or the root.
    #[error("scene node {0:?} would be its own ancestor")]
    OwnAncestor(SceneNodeId),
    /// A node would sit deeper than `u32` counts.
    #[error("scene node {0:?} is nested past u32::MAX")]
    DepthOverflow(SceneNodeId),
    /// The owner's sequence is spent; renew its lineage.
    #[error("the scene owner's version sequence is exhausted")]
    VersionsExhausted,
}

/// The surface a version is applied for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceKey {
    /// Its size in device pixels.
    pub size: (u32, u32),
    /// Its configuration generation.
    pub generation: SurfaceGeneration,
}

/// What the owner hands the raster side: a version, the version the damage is
/// relative to, and the damage.
#[derive(Debug, Clone)]
pub struct ScenePublication {
    /// The version the raster side must hold for `damage` to apply; `None`
    /// means the damage is full.
    pub base: Option<SceneVersionId>,
    /// The version to draw.
    pub scene: SceneVersion,
    /// What changed since `base`.
    pub damage: DamageRegion,
}

/// What the owner stopped holding: the contents acknowledged versions
/// replaced, or a renewed lineage's version and log.
///
/// Its drop runs the destructors of what the contents hold, an annotation's
/// value among them, which is user code: a caller that holds the owner
/// borrowed hands it to an `Outbox` (ADR-0287) so those destructors run after
/// the borrow ends.
///
/// Once that borrow ends, [`Self::reclaim`] runs those destructors and keeps
/// what the owner held alone, emptied, for [`SceneOwner::restock`] to take
/// back (ADR-0304 §7); a plain drop lets everything go.
#[must_use = "dropping it here runs the released contents' destructors while the owner is borrowed"]
#[derive(Debug, Default)]
pub struct ReleasedContents {
    contents: Contents,
    /// Room for every retiring version and the one an apply pushes out.
    versions: SmallVec<[SceneVersion; RETIRING + 1]>,
    /// The owner's empty content, whose stream an emptied content takes.
    empty: Option<Arc<BoundaryContent>>,
    /// The owner's emptied buffer, which reclaiming fills with emptied chunks.
    chunks: Vec<Arc<Chunk>>,
    /// The owner's emptied buffer, which reclaiming fills with emptied
    /// contents.
    spares: Vec<Arc<BoundaryContent>>,
}

impl ReleasedContents {
    /// Runs the destructors of what was released, as a drop does, and keeps
    /// the versions and contents nobody else holds, emptied, for
    /// [`SceneOwner::restock`]: the next applies, repainted boundaries'
    /// builders and composited-layer updates write into them instead of
    /// allocating. Call it with no borrow held.
    #[must_use = "the emptied buffers go back to the owner through `restock`"]
    pub fn reclaim(self) -> Reclaimed {
        let Self {
            contents,
            versions,
            empty,
            chunks,
            spares,
        } = self;
        let mut reclaimed = Reclaimed {
            chunks,
            contents: spares,
            ..Reclaimed::default()
        };
        // Versions first: a content a released version still names is held
        // alone only once that version is taken apart.
        for version in versions {
            version.harvest(&mut reclaimed.versions);
        }
        for mut content in contents {
            let (Some(empty), Some(held)) = (empty.as_deref(), Arc::get_mut(&mut content)) else {
                continue;
            };
            held.harvest_chunks(&mut reclaimed.chunks, SPARE_CHUNKS, KEPT_CHUNK_ROOM);
            held.scrub(empty);
            // One that kept no room saves a builder or a composited-layer
            // update nothing but its `Arc`, and would hold a slot a roomier one
            // needs.
            if held.holds_room() && reclaimed.contents.len() < SPARE_CONTENTS {
                reclaimed.contents.push(content);
            }
        }
        reclaimed
    }
}

/// The most versions an owner keeps after replacing them, waiting for every
/// other holder to let go so their nodes can be reclaimed.
const RETIRING: usize = 2;

/// The most emptied contents an owner keeps for the next repaint's boundaries
/// and composited-layer updates: a repaint of a few hundred boundaries writes
/// into none it allocates. Each holds at most `KEPT_STREAM_ROOM` stream and
/// `KEPT_LAYER_ROOM` layer elements of room (`content.rs`), so the pool's
/// room is bounded by this times their sum.
const SPARE_CONTENTS: usize = 512;

/// How many of the newest spare contents that kept only layer room a
/// composited-layer update reads for one with room for its layers: the cost of
/// finding one stays flat however many the owner holds.
const LAYER_SPARES_READ: usize = 16;

/// The most emptied chunks an owner keeps for the next repaint's runs: a
/// repaint of a few thousand leaves writes into none it allocates.
const SPARE_CHUNKS: usize = 4096;

/// The most commands a kept chunk holds room for: a chunk that recorded more
/// lets its buffer go, so one heavy frame does not pin its memory.
const KEPT_CHUNK_ROOM: usize = 256;

/// What [`ReleasedContents::reclaim`] kept: emptied version records, table
/// nodes, contents and chunks that hold no value of the scene, so dropping
/// them runs no other code.
#[derive(Debug, Default)]
pub struct Reclaimed {
    versions: VersionSpares,
    contents: Vec<Arc<BoundaryContent>>,
    chunks: Vec<Arc<Chunk>>,
}

/// An applied patch: the new version's id and what the owner let go of.
#[derive(Debug)]
pub struct Applied {
    /// The version the patch made current.
    pub id: SceneVersionId,
    /// The version it replaced and the contents a fold of the pending log
    /// released, to drop once the owner is free.
    pub released: ReleasedContents,
}

/// Where a slot's generation stands in the owner's ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    /// No live id: in the free list, or closed for good.
    Free,
    /// Issued by the open writer; the node exists once a `Publish` of the
    /// patch creates it.
    Minted,
    /// Held by the current version.
    Live,
}

/// Owner-side bookkeeping of node slots, for one lineage.
#[derive(Debug, Default)]
struct Slots {
    generations: GenSlots,
    state: Vec<SlotState>,
    /// Released slots with a next generation, taken before a fresh one.
    free: Vec<u32>,
    /// The slots the open writer minted.
    minted: Vec<u32>,
}

impl Slots {
    fn mint(&mut self) -> NodeKey {
        while let Some(slot) = self.free.pop() {
            // A slot whose generation space is spent closes and stays Free.
            if let Some(release) = self.generations.peek(slot) {
                self.generations.commit(release);
                return self.issue(slot);
            }
        }
        let slot = u32::try_from(self.generations.slot_count())
            .expect("BUG: a scene holds at most 2^32 node slots");
        self.generations.mint_fresh();
        self.state.push(SlotState::Free);
        self.issue(slot)
    }

    fn issue(&mut self, slot: u32) -> NodeKey {
        self.state[slot as usize] = SlotState::Minted;
        self.minted.push(slot);
        NodeKey::new(
            slot,
            self.generations
                .generation(slot)
                .expect("BUG: an issued slot is carried"),
        )
    }

    /// Whether `id`, already of this lineage, is the live generation of its
    /// slot, and in which state.
    fn resolve(&self, id: SceneNodeId) -> Result<SlotState, SceneError> {
        let key = id.key();
        let live = self
            .generations
            .generation(key.slot())
            .ok_or(SceneError::UnknownNode(id))?;
        if key.generation() > live {
            return Err(SceneError::UnknownNode(id));
        }
        if key.generation() < live {
            return Err(SceneError::StaleNode(id));
        }
        match self.state[key.slot() as usize] {
            SlotState::Free => Err(SceneError::StaleNode(id)),
            state => Ok(state),
        }
    }

    /// Returns every slot the writer minted and no version holds: those ids
    /// are spent, and the slot's next id takes the next generation.
    fn release_unused(&mut self) {
        for slot in self.minted.drain(..) {
            let state = &mut self.state[slot as usize];
            if *state == SlotState::Minted {
                *state = SlotState::Free;
                self.free.push(slot);
            }
        }
    }
}

/// A set of slots cleared in O(1): a slot is in the set when its stamp is
/// the current epoch.
#[derive(Debug)]
pub(crate) struct SlotMarks {
    stamps: Vec<u32>,
    epoch: u32,
}

impl Default for SlotMarks {
    fn default() -> Self {
        // Stamps start at 0, so epoch 0 would hold every slot.
        Self {
            stamps: Vec::new(),
            epoch: 1,
        }
    }
}

impl SlotMarks {
    fn clear(&mut self) {
        if let Some(epoch) = self.epoch.checked_add(1) {
            self.epoch = epoch;
        } else {
            self.stamps.fill(0);
            self.epoch = 1;
        }
    }

    /// Adds `slot`; false when it was already in the set.
    fn insert(&mut self, slot: u32) -> bool {
        let index = slot as usize;
        if index >= self.stamps.len() {
            self.stamps.resize(index + 1, 0);
        }
        let added = self.stamps[index] != self.epoch;
        self.stamps[index] = self.epoch;
        added
    }

    pub(crate) fn contains(&self, slot: u32) -> bool {
        self.stamps.get(slot as usize) == Some(&self.epoch)
    }
}

/// The working sets of one apply, kept by the owner so a patch allocates only
/// when the scene outgrows them.
#[derive(Debug, Default)]
struct Scratch {
    /// Nodes the patch published or retired.
    touched: SlotMarks,
    /// Nodes the patch retired.
    retired: SlotMarks,
    /// Children a slot of a changed content names in this patch.
    claimed: SlotMarks,
    /// The children one parent's other content names, cleared per parent.
    named: SlotMarks,
    /// The touched nodes in first-touch order, so the build is deterministic.
    order: Vec<NodeKey>,
    retired_keys: Vec<NodeKey>,
    /// Nodes whose parent the patch changed.
    reparented: Vec<NodeKey>,
    tops: Vec<NodeKey>,
    pending: Vec<(NodeKey, u32)>,
    /// Nodes whose old index entries the patch takes out.
    unindexed: SlotMarks,
    /// The link and texture buckets those entries sat in.
    bucket_links: Vec<u64>,
    bucket_textures: Vec<u64>,
    /// Nodes the patch placed, each once.
    placed_marks: SlotMarks,
    placed: Vec<NodeKey>,
    /// Nodes whose new content enters the indexes; drained by every patch.
    added: Vec<(NodeKey, Arc<BoundaryContent>)>,
    /// The damage pass's working vectors.
    damage: footprint::DamageScratch,
    /// Emptied version records and table nodes a patch writes into before
    /// allocating, from versions nobody reads any more (ADR-0304 §7).
    /// Boxed, once per owner: its inline stocks are 600 bytes an owner held by
    /// value would otherwise carry.
    spares: Box<VersionSpares>,
}

impl Scratch {
    fn reset(&mut self) {
        self.touched.clear();
        self.retired.clear();
        self.claimed.clear();
        self.order.clear();
        self.retired_keys.clear();
        self.reparented.clear();
        self.tops.clear();
        self.pending.clear();
        self.placed_marks.clear();
        self.placed.clear();
    }
}

/// What every apply so far cost, for the owner's tests and counters.
#[derive(Debug, Default, Clone, Copy)]
struct ApplyCost {
    table: TableCost,
    depth_updates: u64,
    footprint: FootprintCost,
}

/// Owns one presentation's retained scene: mints its ids and applies its
/// patches.
#[derive(Debug)]
pub struct SceneOwner {
    lineage: Lineage,
    mint: IdMint<NonZeroU64>,
    current: SceneVersion,
    slots: Slots,
    ops: Vec<SceneOp>,
    /// Contents a painter gave up through [`SceneWriter::discard`], held
    /// until the next patch opens.
    discarded: Vec<Arc<BoundaryContent>>,
    scratch: Scratch,
    /// The surface the last patch was applied for.
    surface: Option<SurfaceKey>,
    /// The last applied patch's damage against the version before it.
    patch_damage: DamageRegion,
    /// The operation whose footprint the next apply drops: a planted defect
    /// for the property test.
    #[cfg(feature = "testing")]
    planted: Option<usize>,
    /// Whether damage reads each version's own chains: an effect update by
    /// each version's own scope and chain, never by the inside and chain the
    /// versions share, and a republished content entry by entry, never
    /// through the node's chain folded once. The path the shared reads must
    /// equal, for the equivalence tests.
    #[cfg(feature = "testing")]
    unshared: bool,
    /// Why a publication without a base is full.
    full: FullReason,
    /// The newest version the raster side reported holding.
    acked: Option<SceneVersionId>,
    /// The versions applied after `acked`.
    pending: PendingLog,
    cost: ApplyCost,
    /// Versions the owner replaced that another holder still read, kept
    /// until it holds them alone or newer ones push them out.
    retiring: SmallVec<[SceneVersion; RETIRING]>,
    /// Emptied contents that kept a stream of their own, which the next
    /// repaint's builders write into.
    spare_streams: Vec<Arc<BoundaryContent>>,
    /// Emptied contents that kept only layer room, which the next
    /// composited-layer updates write into.
    spare_layers: Vec<Arc<BoundaryContent>>,
    /// Emptied chunks the next repaint's runs are written into.
    spare_chunks: Vec<Arc<Chunk>>,
    /// The emptied buffer the next released set collects its chunks into.
    chunk_bag: Vec<Arc<Chunk>>,
    /// The emptied buffer the next released set collects its contents into.
    content_bag: Vec<Arc<BoundaryContent>>,
    /// The empty content whose stream an emptied content takes.
    empty: Arc<BoundaryContent>,
}

impl Default for SceneOwner {
    fn default() -> Self {
        Self::new()
    }
}

/// A lineage for a new owner or a renewal.
fn fresh_lineage() -> Lineage {
    Lineage::fresh().expect("BUG: a process creates and renews fewer than 2^64 scene owners")
}

impl SceneOwner {
    /// An owner of a new lineage holding a version of one empty root.
    #[must_use]
    pub fn new() -> Self {
        Self::with_mint(IdMint::new())
    }

    /// An owner whose sequence continues after `last`, so a test reaches its
    /// exhaustion without applying 2^64 versions. The root version takes the
    /// first value.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn with_sequence_after(last: u64) -> Self {
        Self::with_mint(IdMint::starting_after(last))
    }

    fn with_mint(mint: IdMint<NonZeroU64>) -> Self {
        let lineage = fresh_lineage();
        let mut slots = Slots::default();
        let current = Self::root_version(lineage, &mint, &mut slots);
        Self {
            lineage,
            mint,
            current,
            slots,
            ops: Vec::new(),
            discarded: Vec::new(),
            scratch: Scratch::default(),
            surface: None,
            patch_damage: DamageRegion::Full(FullReason::FirstFrame),
            #[cfg(feature = "testing")]
            planted: None,
            #[cfg(feature = "testing")]
            unshared: false,
            full: FullReason::FirstFrame,
            acked: None,
            pending: PendingLog::default(),
            cost: ApplyCost::default(),
            retiring: SmallVec::new(),
            spare_streams: Vec::new(),
            spare_layers: Vec::new(),
            spare_chunks: Vec::new(),
            chunk_bag: Vec::new(),
            content_bag: Vec::new(),
            empty: Arc::new(BoundaryContent::default()),
        }
    }

    fn root_version(
        lineage: Lineage,
        mint: &IdMint<NonZeroU64>,
        slots: &mut Slots,
    ) -> SceneVersion {
        let root = slots.mint();
        slots.state[root.slot() as usize] = SlotState::Live;
        slots.minted.clear();
        let seq = mint
            .next()
            .expect("BUG: a fresh sequence issues the root version's id");
        let mut cost = TableCost::default();
        let mut nodes = Table::default();
        nodes.insert(
            root.table_key(),
            NodeRecord::new(root, Arc::new(BoundaryContent::default())),
            &mut cost,
        );
        SceneVersion::from_inner(VersionInner {
            id: SceneVersionId::new(lineage, seq),
            root,
            nodes,
            links: Table::default(),
            textures: Table::default(),
            filtered: Table::default(),
        })
    }

    /// The owner's lineage.
    #[must_use]
    pub fn lineage(&self) -> Lineage {
        self.lineage
    }

    /// The last applied version.
    #[must_use]
    pub fn current(&self) -> &SceneVersion {
        &self.current
    }

    /// Opens a patch: clears the operation buffer, spends the ids minted for
    /// a patch that was never applied, and drops what the last painter
    /// discarded.
    ///
    /// The contents dropped here hold annotations, whose `Drop` is user code:
    /// call it while holding no borrow that code may need, as a frame driver
    /// does before it lends the writer to a pipeline.
    pub fn writer(&mut self) -> SceneWriter<'_> {
        self.slots.release_unused();
        // A patch buffered and never applied drops after the ledger settles.
        self.ops.clear();
        self.discarded.clear();
        SceneWriter { owner: self }
    }

    /// What the raster side draws next: the current version, the version the
    /// raster side last reported holding as its base, and every change since
    /// that base, the union of the pending log.
    ///
    /// Without a base the damage is full: `FirstFrame` for a new owner,
    /// `Resync(reason)` after [`Self::renew`]. A log that spans two surface
    /// keys is `Full(SurfaceChanged)`, since the version applied for the new
    /// surface carries that damage. Calling it again before an apply or a
    /// completion publishes the same version and damage, which is how a
    /// frame that was not shown is retried.
    #[must_use]
    pub fn publication(&self) -> ScenePublication {
        ScenePublication {
            base: self.acked,
            scene: self.current.clone(),
            damage: match self.acked {
                Some(_) => self.pending.damage(),
                None => DamageRegion::Full(self.full),
            },
        }
    }

    /// The raster side reports the version whose image it holds.
    ///
    /// The acknowledged version moves forward only: `None` (it holds
    /// nothing), an id of another lineage, one at or below the acknowledged
    /// version, or one the owner never applied changes nothing, and the next
    /// publication's damage still starts at the old base. Otherwise the log
    /// drops the entries at or below `rastered` and hands back, after the
    /// owner's state is committed, the contents they replaced.
    pub fn completed(&mut self, rastered: Option<SceneVersionId>) -> ReleasedContents {
        let current = self.current.id();
        let contents = rastered
            .filter(|rastered| {
                let forward = self.acked.is_none_or(|acked| rastered.seq() > acked.seq());
                rastered.lineage() == self.lineage && rastered.seq() <= current.seq() && forward
            })
            .map_or_default(|rastered| {
                self.acked = Some(rastered);
                self.pending.acknowledge(rastered)
            });
        self.released(contents)
    }

    /// Hands back `contents` with the retiring versions no other holder reads
    /// any more.
    fn released(&mut self, contents: Contents) -> ReleasedContents {
        let mut versions = SmallVec::new();
        let mut at = 0;
        while at < self.retiring.len() {
            if self.retiring[at].held_alone() {
                versions.push(self.retiring.remove(at));
            } else {
                at += 1;
            }
        }
        ReleasedContents {
            contents,
            versions,
            empty: Some(Arc::clone(&self.empty)),
            chunks: std::mem::take(&mut self.chunk_bag),
            spares: std::mem::take(&mut self.content_bag),
        }
    }

    /// Takes back what [`ReleasedContents::reclaim`] kept, up to the owner's
    /// caps; the rest is freed. Nothing it takes holds a value of the scene.
    pub fn restock(&mut self, mut reclaimed: Reclaimed) {
        self.scratch.spares.absorb(&mut reclaimed.versions);
        let mut contents = reclaimed.contents;
        let room = SPARE_CONTENTS
            .saturating_sub(self.spare_streams.len() + self.spare_layers.len())
            .min(contents.len());
        // Sorted by what they kept, so a builder and an update each find
        // theirs whatever order a frame released them in; past the cap they
        // drop here, emptied.
        for spare in contents.drain(..).take(room) {
            if spare.holds_stream() {
                self.spare_streams.push(spare);
            } else {
                self.spare_layers.push(spare);
            }
        }
        // The emptied buffer collects the next released set's contents.
        if self.content_bag.capacity() < contents.capacity() {
            self.content_bag = contents;
        }
        let mut chunks = reclaimed.chunks;
        if self.spare_chunks.is_empty() {
            std::mem::swap(&mut self.spare_chunks, &mut chunks);
        } else {
            let room = SPARE_CHUNKS.saturating_sub(self.spare_chunks.len());
            let taken = chunks.len().min(room);
            self.spare_chunks.extend(chunks.drain(..taken));
            chunks.clear();
        }
        // The emptied buffer collects the next released set's chunks.
        if self.chunk_bag.capacity() < chunks.capacity() {
            self.chunk_bag = chunks;
        }
    }

    /// Emptied buffers the owner holds for its next applies, of every kind.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn spares_len(&self) -> usize {
        self.scratch.spares.len()
            + self.spare_streams.len()
            + self.spare_layers.len()
            + self.spare_chunks.len()
    }

    /// The layer room the owner's emptied contents hold, summed.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn spare_layer_room(&self) -> usize {
        self.spare_streams
            .iter()
            .chain(&self.spare_layers)
            .map(|spare| spare.layer_room())
            .sum()
    }

    /// Starts over under a new lineage: the version holds an empty root, the
    /// slots and the pending log restart, every id of the old lineage is
    /// refused as [`SceneError::ForeignNode`], and the next publication is
    /// `Full(Resync(reason))` with no base. The version sequence runs on
    /// unless it is spent, which a renewal is the remedy for.
    ///
    /// Hands back the old lineage's version, its log's contents and the
    /// buffered patch's, to be dropped once the owner is released.
    pub fn renew(&mut self, reason: ResyncReason) -> ReleasedContents {
        let ops = std::mem::take(&mut self.ops);
        self.lineage = fresh_lineage();
        // The sequence runs on, so a version number, which inspection handles
        // name a scene by, is never issued twice by one owner; only a spent
        // sequence starts over, the new lineage telling its numbers apart.
        if self.mint.is_exhausted() {
            self.mint = IdMint::new();
        }
        // The lineage tells the old ids apart, so the slots start empty.
        self.slots = Slots::default();
        let replaced = std::mem::replace(
            &mut self.current,
            Self::root_version(self.lineage, &self.mint, &mut self.slots),
        );
        self.full = FullReason::Resync(reason);
        self.surface = None;
        self.patch_damage = DamageRegion::Full(FullReason::Resync(reason));
        self.acked = None;
        let mut contents = self.pending.clear();
        contents.extend(ops.into_iter().filter_map(|op| match op {
            SceneOp::Publish { content, .. } => Some(content),
            SceneOp::Place { .. } | SceneOp::Retire { .. } => None,
        }));
        contents.extend(self.discarded.drain(..));
        let mut versions: SmallVec<[SceneVersion; RETIRING + 1]> =
            self.retiring.drain(..).collect();
        versions.push(replaced);
        ReleasedContents {
            contents,
            versions,
            empty: Some(Arc::clone(&self.empty)),
            chunks: std::mem::take(&mut self.chunk_bag),
            spares: std::mem::take(&mut self.content_bag),
        }
    }

    /// Versions applied and not yet acknowledged, after folding.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Times the pending log folded its two oldest entries (ADR-0304's
    /// `pending_log_folds`).
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn pending_log_folds(&self) -> u64 {
        self.pending.folds()
    }

    /// Table nodes every apply so far copied out of a shared version.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn table_copies(&self) -> u64 {
        self.cost.table.copies
    }

    /// Table nodes every apply so far allocated new.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn table_nodes_created(&self) -> u64 {
        self.cost.table.created
    }

    /// Nodes whose depth every apply so far rewrote (ADR-0304's
    /// `scene_depth_updates`).
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn depth_updates(&self) -> u64 {
        self.cost.depth_updates
    }

    /// Follower resolutions every apply so far ran, in the version before a
    /// patch and after it, the nested ones a chain resolves included
    /// (ADR-0304's `followers_resolved`).
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn followers_resolved(&self) -> u64 {
        self.cost.footprint.followers_resolved
    }

    /// Follower link entries every apply so far read to pair the followers
    /// of a republished boundary with the ones before the patch: each such
    /// boundary's links once on either side, none for a boundary it kept.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn follower_pairing_reads(&self) -> u64 {
        self.cost.footprint.pairing_reads
    }

    /// Entries applies have read to close damage over what filters take in:
    /// each filtered node's closure entries (never its other chunks), and
    /// one fold of its content once the damage meets its footprint.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn filter_input_reads(&self) -> u64 {
        self.cost.footprint.filter_input_reads
    }

    /// The last applied patch's damage against the version before it: the
    /// footprint of its operations, closed over what filters read
    /// (ADR-0304 §4). The pending log folds it into a publication.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn patch_damage(&self) -> DamageRegion {
        self.patch_damage
    }

    /// Makes the next apply drop the footprint of its `op`th operation: the
    /// defect the property test against the full diff must catch.
    #[cfg(feature = "testing")]
    pub fn plant_lost_footprint(&mut self, op: usize) {
        self.planted = Some(op);
    }

    /// Makes every later apply read each version's own chains: an effect
    /// update damaged by each version's own scope and chain, as if the
    /// versions shared neither the effect's inside nor the chain above it,
    /// and each entry of a republished content landed through its own chain
    /// rather than the node's chain folded once. The path the shared reads
    /// must equal, which the tests run beside them.
    #[cfg(feature = "testing")]
    pub fn force_unshared_damage(&mut self) {
        self.unshared = true;
    }

    /// Applies the operations the writer buffered, all or nothing, and
    /// returns the new version's id with what the owner let go of: the
    /// version it replaced and the contents a fold of the pending log
    /// released. A caller holding the owner borrowed hands those to an
    /// `Outbox`, so no destructor runs under the borrow.
    ///
    /// # Errors
    ///
    /// A [`SceneError`] naming the first operation the patch cannot apply;
    /// the version is unchanged, and the ids and content versions minted for
    /// the patch stay spent.
    pub fn apply(&mut self, surface: SurfaceKey) -> Result<Applied, SceneError> {
        #[cfg(feature = "testing")]
        let planted = self.planted.take();
        #[cfg(not(feature = "testing"))]
        let planted = None;
        #[cfg(feature = "testing")]
        let share = !self.unshared;
        #[cfg(not(feature = "testing"))]
        let share = true;
        let mut ops = std::mem::take(&mut self.ops);
        let built = Patch::build(
            &self.current,
            &self.slots,
            &mut self.scratch,
            &ops,
            surface.size,
            planted,
            share,
        )
        .and_then(|built| {
            let seq = self
                .mint
                .next()
                .map_err(|_| SceneError::VersionsExhausted)?;
            Ok((built, seq))
        });
        let (built, seq) = match built {
            Ok(built) => built,
            Err(error) => {
                self.slots.release_unused();
                // The refused contents drop (an annotation's `Drop` is user
                // code) once the owner's state is settled; the buffer keeps
                // its allocation for the next patch.
                ops.clear();
                self.ops = ops;
                return Err(error);
            }
        };
        let Built {
            mut next,
            cost,
            depth_updates,
            damage,
            footprint,
            replaced: replaced_contents,
        } = built;
        let id = SceneVersionId::new(self.lineage, seq);
        next.id = id;
        for key in &self.scratch.retired_keys {
            self.slots.state[key.slot() as usize] = SlotState::Free;
            self.slots.free.push(key.slot());
        }
        let Slots {
            state: states,
            free,
            minted,
            ..
        } = &mut self.slots;
        for slot in minted.drain(..) {
            let state = &mut states[slot as usize];
            if next.nodes.get(u64::from(slot)).is_some() {
                *state = SlotState::Live;
            } else if *state == SlotState::Minted {
                *state = SlotState::Free;
                free.push(slot);
            }
        }
        self.cost.table.copies += cost.copies;
        self.cost.table.created += cost.created;
        self.cost.depth_updates += depth_updates;
        self.cost.footprint.add(footprint);
        // A patch applied for another surface than the last one: its pixels
        // are not the ones the damage is relative to.
        self.patch_damage = match self.surface {
            Some(last) if last != surface => DamageRegion::Full(FullReason::SurfaceChanged),
            _ => damage,
        };
        self.surface = Some(surface);
        let folded = self.pending.push(id, self.patch_damage, replaced_contents);
        next.return_spares(&mut self.scratch.spares);
        let next = self.scratch.spares.version(next);
        let replaced = std::mem::replace(&mut self.current, next);
        // The contents this patch replaced live on in the log until a
        // completion releases them. The version before waits among the
        // retiring ones until no other holder reads it, so its nodes can be
        // reclaimed; the oldest goes when there is no room. Those, and the
        // contents a fold of the log let go, are handed back, to drop once
        // the owner is free.
        let evicted = (self.retiring.len() == RETIRING).then(|| self.retiring.remove(0));
        self.retiring.push(replaced);
        ops.clear();
        self.ops = ops;
        let mut released = self.released(folded);
        released.versions.extend(evicted);
        Ok(Applied { id, released })
    }
}

/// Buffers one patch against the owner's current version.
#[derive(Debug)]
pub struct SceneWriter<'a> {
    owner: &'a mut SceneOwner,
}

impl SceneWriter<'_> {
    /// A new node id, valid until this patch is applied or refused. Its
    /// slot's generation advances now, so the id never names anything if the
    /// patch is not applied.
    ///
    /// # Panics
    ///
    /// When all 2^32 node slots are live or closed.
    pub fn mint_node(&mut self) -> SceneNodeId {
        SceneNodeId::new(self.owner.lineage, self.owner.slots.mint())
    }

    /// The next recording's content version.
    ///
    /// # Errors
    ///
    /// [`SceneError::VersionsExhausted`] once the owner's sequence is spent.
    pub fn next_content_version(&mut self) -> Result<ContentVersion, SceneError> {
        let seq = self
            .owner
            .mint
            .next()
            .map_err(|_| SceneError::VersionsExhausted)?;
        Ok(ContentVersion::new(self.owner.lineage, seq))
    }

    /// Whether the patch buffers no op: applying it would publish a version
    /// that changes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.owner.ops.is_empty()
    }

    /// Buffers `op`. Its ids are checked against the owner's lineage when the
    /// patch is applied.
    pub fn push(&mut self, op: SceneOp) {
        self.owner.ops.push(op);
    }

    /// `content`'s stream with the effects at the given entries replaced by
    /// new layers, the stream shared: how a composited-layer update
    /// republishes a boundary without repainting it. It costs the content's
    /// effects, not its chunks, and is written into a content the owner
    /// reclaimed when it holds one ([`SceneOwner::restock`]).
    ///
    /// # Errors
    ///
    /// The first index that names no effect, or names one a second time;
    /// nothing is published. The owner keeps the layers it was handed and
    /// drops them when the next patch opens, as it does what
    /// [`Self::discard`] hands it: an annotation's `Drop` is user code.
    pub fn with_effects(
        &mut self,
        content: &BoundaryContent,
        replaced: impl IntoIterator<Item = (EntryIndex, Effect)>,
    ) -> Result<Arc<BoundaryContent>, EntryIndex> {
        let owner = &mut *self.owner;
        // A spare that kept only layer room, so the copy reuses its vector
        // and no stream a repaint's builder would write into is let go: of
        // the newest few, one with room for the layers, else the newest,
        // whose vector grows. Only when none is held, one that kept a stream.
        let held = owner.spare_layers.len();
        let roomy = (held.saturating_sub(LAYER_SPARES_READ)..held)
            .rev()
            .find(|&at| owner.spare_layers[at].layer_room() >= content.layer_count());
        let spare = match roomy.or_else(|| held.checked_sub(1)) {
            Some(at) => Some(owner.spare_layers.swap_remove(at)),
            None => owner.spare_streams.pop(),
        };
        let mut fresh = spare.unwrap_or_else(|| Arc::new(content.blank()));
        let target =
            Arc::get_mut(&mut fresh).expect("BUG: a spare content is held by its pool alone");
        match content.effects_into(target, replaced) {
            Ok(()) => Ok(fresh),
            // The layers it was handed are user values: they drop with the
            // painter's other discarded contents, when the next patch opens.
            Err(index) => {
                owner.discarded.push(fresh);
                Err(index)
            }
        }
    }

    /// A builder for a boundary's new content, started over a content the
    /// owner reclaimed when it holds one ([`SceneOwner::restock`]), so
    /// [`ContentBuilder::finish_shared`] reuses its vectors and `Arc`s: one
    /// that kept a stream of its own, else one that kept only layer room.
    pub fn content_builder(&mut self) -> ContentBuilder {
        let owner = &mut *self.owner;
        match owner
            .spare_streams
            .pop()
            .or_else(|| owner.spare_layers.pop())
        {
            Some(spare) => ContentBuilder::over_spare(spare),
            None => BoundaryContent::builder(),
        }
    }

    /// The `ordinal`th run `owner` painted, recorded as `version`, holding
    /// the commands taken out of `commands`: [`Chunk::new`] written into a
    /// chunk the owner reclaimed when it holds one ([`SceneOwner::restock`]).
    /// `commands` is left holding that chunk's emptied buffer, room for the
    /// next recording ([`Canvas::record_into`](flui_painting::Canvas::record_into)),
    /// or empty.
    pub fn chunk(
        &mut self,
        owner: RenderId,
        ordinal: u32,
        version: ContentVersion,
        commands: &mut DisplayList,
    ) -> Arc<Chunk> {
        if let Some(mut spare) = self.owner.spare_chunks.pop() {
            let refilled = Arc::get_mut(&mut spare)
                .and_then(|held| held.refill(owner, ordinal, version, commands));
            if refilled.is_some() {
                return spare;
            }
        }
        Arc::new(Chunk::new(
            owner,
            ordinal,
            version,
            std::mem::take(commands),
        ))
    }

    /// Hands the owner a content the painter recorded for a patch that was
    /// never applied and now gives up. The owner drops it when the next
    /// patch opens ([`SceneOwner::writer`]) or the owner renews, outside the
    /// painter's borrows: its annotations are user values whose `Drop` is
    /// user code.
    pub fn discard(&mut self, content: Arc<BoundaryContent>) {
        self.owner.discarded.push(content);
    }

    /// The version the patch applies to.
    #[must_use]
    pub fn current(&self) -> &SceneVersion {
        &self.owner.current
    }
}

/// A validated patch, built on a copy of the version.
struct Built {
    next: VersionInner,
    cost: TableCost,
    depth_updates: u64,
    damage: DamageRegion,
    footprint: FootprintCost,
    replaced: Contents,
}

/// One patch's application to a copy of the current version; dropped
/// whole when the patch is refused.
struct Patch<'a> {
    lineage: Lineage,
    base: &'a VersionInner,
    slots: &'a Slots,
    scratch: &'a mut Scratch,
    next: VersionInner,
    cost: TableCost,
    depth_updates: u64,
}

impl<'a> Patch<'a> {
    fn build(
        current: &'a SceneVersion,
        slots: &'a Slots,
        scratch: &'a mut Scratch,
        ops: &[SceneOp],
        surface: (u32, u32),
        planted: Option<usize>,
        share: bool,
    ) -> Result<Built, SceneError> {
        scratch.reset();
        let base = current.inner();
        // A refused patch drops `next` with the spares it took: they are
        // empty nodes, freed and nothing more.
        let mut next = base.clone();
        next.lend_spares(&mut scratch.spares);
        let mut patch = Patch {
            lineage: base.id.lineage(),
            base,
            slots,
            scratch,
            next,
            cost: TableCost::default(),
            depth_updates: 0,
        };
        for op in ops {
            patch.op(op)?;
        }
        // The walks below read the touch order while they write the scratch
        // sets, so it is lent out and put back on every exit.
        let order = std::mem::take(&mut patch.scratch.order);
        let checked = patch.check(&order);
        let skip = planted.and_then(|index| ops.get(index)).map(|op| match op {
            SceneOp::Publish { node, .. }
            | SceneOp::Place { node, .. }
            | SceneOp::Retire { node } => node.key(),
        });
        let footprint = checked.map(|()| {
            footprint::patch_damage(
                patch.base,
                &mut patch.next,
                &footprint::PatchFacts {
                    touched: &order,
                    placed: &patch.scratch.placed,
                    touched_marks: &patch.scratch.touched,
                    placed_marks: &patch.scratch.placed_marks,
                    skip,
                    share,
                },
                surface,
                &mut patch.cost,
                &mut patch.scratch.damage,
            )
        });
        let footprint = footprint.map(|footprint| {
            // A republished or retired node's old content: the pending log
            // keeps it until the raster side acknowledges a version past it.
            let replaced = order
                .iter()
                .filter_map(|&key| patch.changed(key).and_then(|change| change.before))
                .collect::<Contents>();
            (footprint, replaced)
        });
        patch.scratch.order = order;
        let ((damage, footprint_cost), replaced) = footprint?;
        Ok(Built {
            next: patch.next,
            cost: patch.cost,
            depth_updates: patch.depth_updates,
            damage,
            footprint: footprint_cost,
            replaced,
        })
    }

    fn check(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        self.relink(order)?;
        self.check_retired()?;
        self.check_ancestry()?;
        self.depths(order)?;
        self.reindex(order);
        Ok(())
    }

    fn public(&self, key: NodeKey) -> SceneNodeId {
        SceneNodeId::new(self.lineage, key)
    }

    /// The key of an id of this lineage that is its slot's live generation.
    fn own(&self, id: SceneNodeId) -> Result<NodeKey, SceneError> {
        // Before the generation: another lineage's keys overlap this one's.
        if id.lineage() != self.lineage {
            return Err(SceneError::ForeignNode(id));
        }
        self.slots.resolve(id)?;
        Ok(id.key())
    }

    /// A node the patch may name now: live in the base and not retired, or
    /// created by an earlier `Publish` of the patch.
    fn existing(&self, id: SceneNodeId) -> Result<NodeKey, SceneError> {
        let key = self.own(id)?;
        if self.scratch.retired.contains(key.slot()) {
            return Err(SceneError::StaleNode(id));
        }
        if self.next.record(key).is_none() {
            // Minted, but no Publish created it.
            return Err(SceneError::UnknownNode(id));
        }
        Ok(key)
    }

    fn touch(&mut self, key: NodeKey) {
        if self.scratch.touched.insert(key.slot()) {
            self.scratch.order.push(key);
        }
    }

    fn op(&mut self, op: &SceneOp) -> Result<(), SceneError> {
        match op {
            SceneOp::Publish { node, content } => {
                let key = self.own(*node)?;
                if self.scratch.retired.contains(key.slot()) {
                    return Err(SceneError::StaleNode(*node));
                }
                self.touch(key);
                match self.next.nodes.get_mut(key.table_key(), &mut self.cost) {
                    Some(existing) => existing.set_content(Arc::clone(content)),
                    None => {
                        self.next.nodes.insert(
                            key.table_key(),
                            NodeRecord::new(key, Arc::clone(content)),
                            &mut self.cost,
                        );
                    }
                }
            }
            SceneOp::Place { node, placement } => {
                let key = self.existing(*node)?;
                if self.scratch.placed_marks.insert(key.slot()) {
                    self.scratch.placed.push(key);
                }
                self.next
                    .nodes
                    .get_mut(key.table_key(), &mut self.cost)
                    .expect("BUG: an existing node is in the table")
                    .set_placement(*placement);
            }
            SceneOp::Retire { node } => {
                let key = self.existing(*node)?;
                if key == self.base.root {
                    return Err(SceneError::RetiredInUse(*node));
                }
                self.touch(key);
                self.next.nodes.remove(key.table_key(), &mut self.cost);
                self.scratch.retired.insert(key.slot());
                self.scratch.retired_keys.push(key);
            }
        }
        Ok(())
    }

    /// The touched node's content in the base and in the patch, `None` where
    /// it was unchanged.
    fn changed(&self, key: NodeKey) -> Option<ContentChange> {
        let before = self.base.record(key).map(|node| Arc::clone(node.content()));
        let after = self.next.record(key).map(|node| Arc::clone(node.content()));
        match (&before, &after) {
            (Some(before), Some(after)) if Arc::ptr_eq(before, after) => None,
            _ => Some(ContentChange { before, after }),
        }
    }

    /// Detaches the children a changed content no longer names, attaches the
    /// ones it names for the first time, and records every node whose parent
    /// changed. A child named before and after keeps its parent untouched, so
    /// the cost is the change in the slots, not their number.
    fn relink(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        // Release first, so a child moving between two republished parents is
        // attached once whatever order they were published in.
        for &parent in order {
            let Some(ContentChange {
                before: Some(before),
                after,
            }) = self.changed(parent)
            else {
                continue;
            };
            self.scratch.named.clear();
            for child in after.iter().flat_map(|after| after.slots()) {
                self.scratch.named.insert(child.key().slot());
            }
            for child in before.slots() {
                // The base's own content: every slot is of this lineage.
                let key = child.key();
                if self.scratch.named.contains(key.slot()) {
                    continue;
                }
                let detached = self
                    .next
                    .record(key)
                    .is_some_and(|node| node.parent() == Some(parent));
                if detached {
                    self.next
                        .nodes
                        .get_mut(key.table_key(), &mut self.cost)
                        .expect("BUG: a detached child is in the table")
                        .set_parent(None);
                    self.scratch.reparented.push(key);
                }
            }
        }
        for &parent in order {
            let Some(ContentChange {
                before,
                after: Some(after),
            }) = self.changed(parent)
            else {
                // Unchanged, or retired.
                continue;
            };
            self.scratch.named.clear();
            for child in before.iter().flat_map(|before| before.slots()) {
                self.scratch.named.insert(child.key().slot());
            }
            for child in after.slots() {
                self.claim(parent, child)?;
            }
        }
        let (base, next) = (self.base, &self.next);
        self.scratch.reparented.retain(|child| {
            let now = next.record(*child).map(NodeRecord::parent);
            now.is_some() && now != base.record(*child).map(NodeRecord::parent)
        });
        self.scratch
            .reparented
            .sort_unstable_by_key(|child| child.slot());
        self.scratch.reparented.dedup();
        Ok(())
    }

    /// Attaches `child`, named by a slot of `parent`'s new content, unless
    /// the old content named it too.
    fn claim(&mut self, parent: NodeKey, child: SceneNodeId) -> Result<(), SceneError> {
        if child.lineage() != self.lineage {
            return Err(SceneError::ForeignNode(child));
        }
        let key = child.key();
        if key == self.base.root || key == parent {
            return Err(SceneError::OwnAncestor(child));
        }
        self.slots.resolve(child)?;
        if self.scratch.retired.contains(key.slot()) {
            return Err(SceneError::RetiredInUse(child));
        }
        let Some(node) = self.next.record(key) else {
            return Err(SceneError::UnknownNode(child));
        };
        if !self.scratch.claimed.insert(key.slot()) {
            return Err(SceneError::TwoParents(child));
        }
        if self.scratch.named.contains(key.slot()) && node.parent() == Some(parent) {
            return Ok(());
        }
        if node.parent().is_some() {
            return Err(SceneError::TwoParents(child));
        }
        self.next
            .nodes
            .get_mut(key.table_key(), &mut self.cost)
            .expect("BUG: a claimed child is in the table")
            .set_parent(Some(parent));
        self.scratch.reparented.push(key);
        Ok(())
    }

    /// A retired node must not be named by a parent whose content the patch
    /// left as it was.
    fn check_retired(&self) -> Result<(), SceneError> {
        for &retired in &self.scratch.retired_keys {
            let parent = self.base.record(retired).and_then(NodeRecord::parent);
            let still_named = parent.is_some_and(|parent| {
                let before = self.base.record(parent).map(NodeRecord::content);
                let after = self.next.record(parent).map(NodeRecord::content);
                matches!((before, after), (Some(before), Some(after)) if Arc::ptr_eq(before, after))
            });
            if still_named {
                return Err(SceneError::RetiredInUse(self.public(retired)));
            }
        }
        Ok(())
    }

    /// No reparented node may sit under itself.
    fn check_ancestry(&self) -> Result<(), SceneError> {
        let limit = self.next.nodes.len();
        for &child in &self.scratch.reparented {
            let mut above = self.next.record(child).and_then(NodeRecord::parent);
            let mut steps = 0usize;
            while let Some(ancestor) = above {
                if ancestor == child || steps > limit {
                    return Err(SceneError::OwnAncestor(self.public(child)));
                }
                steps += 1;
                above = self.next.record(ancestor).and_then(NodeRecord::parent);
            }
        }
        Ok(())
    }

    /// Recomputes the depth of every reparented or created node and of the
    /// subtrees under them.
    fn depths(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        let mut tops = std::mem::take(&mut self.scratch.tops);
        let mut pending = std::mem::take(&mut self.scratch.pending);
        tops.extend_from_slice(&self.scratch.reparented);
        tops.extend(
            order
                .iter()
                .copied()
                .filter(|key| self.base.record(*key).is_none() && self.next.record(*key).is_some()),
        );
        let walked = self.walk_depths(&tops, &mut pending);
        self.scratch.tops = tops;
        self.scratch.pending = pending;
        walked
    }

    fn walk_depths(
        &mut self,
        tops: &[NodeKey],
        pending: &mut Vec<(NodeKey, u32)>,
    ) -> Result<(), SceneError> {
        for &top in tops {
            let mut depth = 0u32;
            let mut above = self.next.record(top).and_then(NodeRecord::parent);
            while let Some(ancestor) = above {
                depth = depth
                    .checked_add(1)
                    .ok_or_else(|| SceneError::DepthOverflow(self.public(top)))?;
                above = self.next.record(ancestor).and_then(NodeRecord::parent);
            }
            pending.push((top, depth));
            while let Some((key, depth)) = pending.pop() {
                let unchanged = self
                    .next
                    .record(key)
                    .is_none_or(|node| node.depth() == depth);
                if unchanged {
                    // The subtree below follows from this depth and is right.
                    continue;
                }
                let node = self
                    .next
                    .nodes
                    .get_mut(key.table_key(), &mut self.cost)
                    .expect("BUG: a node whose depth is recomputed is in the table");
                node.set_depth(depth);
                self.depth_updates += 1;
                let content = Arc::clone(node.content());
                let below = depth.checked_add(1);
                for child in content.slots() {
                    let child = child.key();
                    let attached = self
                        .next
                        .record(child)
                        .is_some_and(|node| node.parent() == Some(key));
                    if attached {
                        let depth =
                            below.ok_or_else(|| SceneError::DepthOverflow(self.public(child)))?;
                        pending.push((child, depth));
                    }
                }
            }
        }
        Ok(())
    }

    /// Moves every touched node's entries in the three indexes from its old
    /// content to its new one, skipping a content whose link, texture and
    /// filter entries are the old ones. Removals are batched: each bucket a
    /// removed entry sat in is filtered once per patch.
    fn reindex(&mut self, order: &[NodeKey]) {
        let mut links = std::mem::take(&mut self.scratch.bucket_links);
        let mut textures = std::mem::take(&mut self.scratch.bucket_textures);
        let mut added = std::mem::take(&mut self.scratch.added);
        links.clear();
        textures.clear();
        added.clear();
        self.scratch.unindexed.clear();
        for &key in order {
            let Some(ContentChange { before, after }) = self.changed(key) else {
                continue;
            };
            if let (Some(before), Some(after)) = (&before, &after)
                && before.same_indexes(after)
            {
                continue;
            }
            if let Some(before) = before {
                self.scratch.unindexed.insert(key.slot());
                links.extend(before.links().iter().map(|(link, _, _)| link.id()));
                textures.extend(before.textures().map(|(texture, _)| texture.get()));
                if before.is_filtered() {
                    self.next.filtered.remove(key.table_key(), &mut self.cost);
                }
            }
            if let Some(after) = after {
                added.push((key, after));
            }
        }
        links.sort_unstable();
        links.dedup();
        textures.sort_unstable();
        textures.dedup();
        let unindexed = &self.scratch.unindexed;
        self.next.unindex(
            &links,
            &textures,
            |node| unindexed.contains(node.slot()),
            &mut self.cost,
        );
        for (key, after) in added.drain(..) {
            self.next.index(key, &after, &mut self.cost);
        }
        self.scratch.bucket_links = links;
        self.scratch.bucket_textures = textures;
        self.scratch.added = added;
        #[cfg(debug_assertions)]
        for &key in order {
            let Some(node) = self.next.record(key) else {
                continue;
            };
            for (link, _, _) in node.content().links() {
                let geometry = super::geometry::Geometry::new(&self.next);
                let leaders = self.next.links.get(link.id()).map_or(0, |users| {
                    users
                        .leaders
                        .iter()
                        .filter(|leader| geometry.is_attached(leader.node))
                        .count()
                });
                debug_assert!(
                    leaders <= 1,
                    "BUG: two attached LeaderLayers share {link:?} in one scene"
                );
            }
        }
    }
}

/// A touched node's content before and after the patch; `None` where the
/// node is absent.
struct ContentChange {
    before: Option<Arc<BoundaryContent>>,
    after: Option<Arc<BoundaryContent>>,
}
