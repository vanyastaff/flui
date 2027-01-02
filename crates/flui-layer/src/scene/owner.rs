//! The scene owner: node ids, patches and their all-or-nothing apply
//! (ADR-0304 §3, §7).

mod patch;
mod reclaim;
mod slots;

use std::num::NonZeroU64;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdMint, RenderId, SurfaceGeneration};
use flui_painting::DisplayList;
use smallvec::SmallVec;

use self::patch::{BuiltPatch, Patch, Scratch};
pub use self::reclaim::{AppliedPatch, ReleasedContents, SpareStorage};
use self::reclaim::{KEPT_CHUNK_ROOM, LAYER_SPARES_READ, RETIRING, SPARE_CHUNKS, SPARE_CONTENTS};
use self::slots::{SlotState, Slots};
use super::content::{BoundaryContent, Chunk, ContentBuilder, ContentMark, EntryIndex};
use super::footprint::FootprintCost;
use super::holders::Holders;
use super::id::{ContentVersion, Lineage, SceneNodeId, SceneVersionId};
use super::pending::{Contents, PendingLog};
use super::popups::{Changes, Popups};
use super::table::{Spares, Table, TableCost};
use super::version::{Address, EntryAddress, NodeRecord, SceneVersion, VersionInner};
use crate::damage::{DamageRegion, FullReason, NonFiniteError, ResyncReason};
use crate::layer::EffectLayer;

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
    /// [`NonFiniteError`] when either coordinate is not finite.
    pub fn try_new(offset: Offset<f64>) -> Result<Self, NonFiniteError> {
        if offset.is_finite() {
            Ok(Self(offset))
        } else {
            Err(NonFiniteError)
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

impl SceneOp {
    /// The content a publish holds; no other op has one.
    fn into_content(self) -> Option<Arc<BoundaryContent>> {
        match self {
            Self::Publish { content, .. } => Some(content),
            Self::Place { .. } | Self::Retire { .. } => None,
        }
    }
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
#[non_exhaustive]
pub struct SurfaceKey {
    /// Its size in device pixels.
    pub size: (u32, u32),
    /// Its configuration generation.
    pub generation: SurfaceGeneration,
}

impl SurfaceKey {
    /// A surface of `size` device pixels, as its configuration `generation` made it.
    #[must_use]
    pub const fn new(size: (u32, u32), generation: SurfaceGeneration) -> Self {
        Self { size, generation }
    }
}

/// What the owner hands the raster side: a version, the version the damage is
/// relative to, and the damage.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ScenePublication {
    /// The version the raster side must hold for `damage` to apply; `None`
    /// means the damage is full.
    pub base: Option<SceneVersionId>,
    /// The version to draw.
    pub scene: SceneVersion,
    /// What changed since `base`.
    pub damage: DamageRegion,
    /// The times the raster side samples the version's tracks at (ADR-0439 §3): stated by the
    /// presentation that publishes the frame, from the frame's time and its display's refresh
    /// interval, and carried onto the frame's [`SceneSnapshot`](crate::SceneSnapshot). `None`,
    /// as [`SceneOwner::publication`] leaves it, draws every track at rest.
    pub cadence: Option<crate::TrackCadence>,
}

/// What every apply so far cost, for the owner's tests and counters.
#[derive(Debug, Default, Clone, Copy)]
struct ApplyCost {
    table: TableCost,
    depth_updates: u64,
    slot_reads: u64,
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
    /// The background the buffered patch gives its version, when it differs
    /// from the current version's ([`SceneWriter::set_background`]).
    background: Option<super::SceneBackground>,
    /// Contents a painter gave up through [`SceneWriter::discard`], held until the
    /// owner hands back what it releases or, with no patch applied, the next one opens.
    discarded: Vec<Arc<BoundaryContent>>,
    scratch: Scratch,
    /// The surface the last patch was applied for.
    surface: Option<SurfaceKey>,
    /// The last applied patch's damage against the version before it.
    patch_damage: DamageRegion,
    /// The version the last patch was applied to; `None` before the first, and after one
    /// that was refused.
    patched: Option<SceneVersionId>,
    /// The operation whose footprint the next apply drops: a planted defect
    /// for the property test.
    #[cfg(feature = "testing")]
    planted: Option<usize>,
    /// Whether the next apply loses what it publishes over nodes its version holds: a planted
    /// defect ([`SceneOwner::plant_stale_nodes`]).
    #[cfg(feature = "testing")]
    stale: bool,
    /// Whether damage reads each version's own chains: an effect update by
    /// each version's own scope and chain, never by the inside and chain the
    /// versions share, and a republished content entry by entry, never
    /// through the node's chain folded once; and every follower resolved, the
    /// ones the patch cannot have moved included. The path the shared reads
    /// must equal, for the equivalence tests.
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
        let current = Self::root_version(
            lineage,
            &mint,
            &mut slots,
            super::SceneBackground::default(),
        );
        Self {
            lineage,
            mint,
            current,
            slots,
            ops: Vec::new(),
            background: None,
            discarded: Vec::new(),
            scratch: Scratch::default(),
            surface: None,
            patch_damage: DamageRegion::Full(FullReason::FirstFrame),
            patched: None,
            #[cfg(feature = "testing")]
            planted: None,
            #[cfg(feature = "testing")]
            stale: false,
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
        background: super::SceneBackground,
    ) -> SceneVersion {
        let root = slots.mint();
        slots.state[root.slot() as usize] = SlotState::Live;
        slots.minted.clear();
        let seq = mint
            .next()
            .expect("BUG: a fresh sequence issues the root version's id");
        let mut spares = Spares::default();
        let mut nodes = Table::default();
        nodes.insert(
            root.table_key(),
            NodeRecord::new(root, Arc::new(BoundaryContent::default())),
            &mut spares,
        );
        SceneVersion::from_inner(VersionInner {
            id: SceneVersionId::new(lineage, seq),
            root,
            nodes,
            links: Table::default(),
            textures: Table::default(),
            holders: Holders::default(),
            popups: Popups::default(),
            retired_total: 0,
            background,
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

    /// The followers the last applied patch moved, for a reader that holds where they stood in
    /// the version before it.
    #[must_use]
    pub fn moved_followers(&self) -> MovedFollowers<'_> {
        MovedFollowers {
            since: self.patched,
            lineage: self.lineage,
            moved: (self.patched).map_or(&[], |_| self.scratch.damage.moved_followers()),
        }
    }

    /// Opens a patch: clears the operation buffer, spends the ids minted for
    /// a patch that was never applied, and drops what its painter discarded.
    ///
    /// The contents dropped here hold values whose `Drop` is user code, an
    /// annotation's among them: call it while holding no borrow that code may
    /// need, as a frame driver does before it lends the writer to a pipeline.
    pub fn writer(&mut self) -> SceneWriter<'_> {
        self.slots.release_unused();
        // A patch buffered and never applied drops after the ledger settles.
        // Each content is let go of alone, so one whose destructor panics keeps
        // no other from its own: the first failure goes on once all are gone.
        let mut failed = FirstPanic::new();
        for op in self.ops.drain(..) {
            failed.retire(op);
        }
        for content in self.discarded.drain(..) {
            failed.retire(content);
        }
        self.background = None;
        failed.resume();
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
            cadence: None,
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
    /// any more and what painters discarded.
    fn released(&mut self, mut contents: Contents) -> ReleasedContents {
        contents.extend(self.discarded.drain(..));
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
    pub fn restock(&mut self, mut spare_storage: SpareStorage) {
        self.scratch.spares.absorb(&mut spare_storage.versions);
        let mut contents = spare_storage.contents;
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
        let mut chunks = spare_storage.chunks;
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

    /// The stream room of each emptied content the owner holds that kept a
    /// stream of its own, in the order it took them back.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn spare_stream_rooms(&self) -> Vec<usize> {
        self.spare_streams
            .iter()
            .map(|spare| spare.stream_room())
            .collect()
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
        self.background = None;
        self.lineage = fresh_lineage();
        // The sequence runs on, so a version number, which inspection handles
        // name a scene by, is never issued twice by one owner; only a spent
        // sequence starts over, the new lineage telling its numbers apart.
        if self.mint.is_exhausted() {
            self.mint = IdMint::new();
        }
        // The lineage tells the old ids apart, so the slots start empty.
        self.slots = Slots::default();
        #[cfg(feature = "testing")]
        {
            self.stale = false;
        }
        // The renewed version keeps the background: it is the window's, not
        // the lineage's, and a frame that publishes the renewal clears to it.
        let background = self.current.background();
        self.patched = None;
        let replaced = std::mem::replace(
            &mut self.current,
            Self::root_version(self.lineage, &self.mint, &mut self.slots, background),
        );
        self.full = FullReason::Resync(reason);
        self.surface = None;
        self.patch_damage = DamageRegion::Full(FullReason::Resync(reason));
        self.acked = None;
        let mut contents = self.pending.clear();
        contents.extend(ops.into_iter().filter_map(SceneOp::into_content));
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

    /// Slots every apply so far read to attach and detach the children of
    /// republished contents: each such content's own, old and new, and none of
    /// a content whose effects alone changed.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn slot_reads(&self) -> u64 {
        self.cost.slot_reads
    }

    /// Effects and slots every apply so far read to bring the stored bounds up
    /// to date: those of each content folded whole, and the slots beside a
    /// child whose change its parent took alone.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn bounds_reads(&self) -> u64 {
        self.cost.footprint.bounds_reads
    }

    /// Chains to the surface every apply so far read for the boundaries it
    /// placed: for a run of them in one parent one in either version, or one for both where the
    /// patch left the way to it.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn placed_chains(&self) -> u64 {
        self.cost.footprint.placed_chains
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

    /// Makes the next apply leave each node its version holds with the content it had, though the
    /// patch publishes another: the stale scene node a comparison with a scene painted whole must
    /// name (ADR-0406 §3). The patch's other operations stand, so it is planted under a repaint
    /// that adds and removes no boundary.
    #[cfg(feature = "testing")]
    pub fn plant_stale_nodes(&mut self) {
        self.stale = true;
    }

    /// Takes the publishes [`plant_stale_nodes`](Self::plant_stale_nodes) asked for out of `ops`.
    #[cfg(feature = "testing")]
    fn lose_publishes(&mut self, ops: &mut Vec<SceneOp>) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let held = &self.slots.state;
        let lost = ops.extract_if(.., |op| {
            matches!(op, SceneOp::Publish { node, .. }
                if held.get(node.key().slot() as usize) == Some(&SlotState::Live))
        });
        self.discarded
            .extend(lost.filter_map(SceneOp::into_content));
    }

    /// Makes every later apply read each version's own chains: an effect
    /// update damaged by each version's own scope and chain, as if the
    /// versions shared neither the effect's inside nor the chain above it,
    /// and each entry of a republished content landed through its own chain
    /// rather than the node's chain folded once. Every follower is resolved,
    /// the ones the patch cannot have moved included. The path the shared reads
    /// must equal, which the tests run beside them.
    #[cfg(feature = "testing")]
    pub fn force_unshared_damage(&mut self) {
        self.unshared = true;
    }

    /// Applies the operations the writer buffered, all or nothing, and
    /// returns the new version's id with what the owner let go of: the
    /// version it replaced, the contents a fold of the pending log released
    /// and those of the patch that no version holds (published, then retired
    /// or published over). A caller holding the owner borrowed hands those to
    /// an `Outbox`, so no destructor runs under the borrow.
    ///
    /// # Errors
    ///
    /// A [`SceneError`] naming the first operation the patch cannot apply;
    /// the version is unchanged, and the ids and content versions minted for
    /// the patch stay spent. What the refused operations published goes with
    /// what the owner releases next.
    pub fn apply(&mut self, surface: SurfaceKey) -> Result<AppliedPatch, SceneError> {
        #[cfg(feature = "testing")]
        let planted = self.planted.take();
        #[cfg(not(feature = "testing"))]
        let planted = None;
        #[cfg(feature = "testing")]
        let share = !self.unshared;
        #[cfg(not(feature = "testing"))]
        let share = true;
        // A patch refused, or unwound, halfway leaves the scratch of neither version.
        self.patched = None;
        let mut ops = std::mem::take(&mut self.ops);
        #[cfg(feature = "testing")]
        self.lose_publishes(&mut ops);
        let built_patch = Patch::build(
            &self.current,
            &self.slots,
            &mut self.scratch,
            &ops,
            surface.size,
            planted,
            share,
        )
        .and_then(|built_patch| {
            let seq = self
                .mint
                .next()
                .map_err(|_| SceneError::VersionsExhausted)?;
            Ok((built_patch, seq))
        });
        let (built_patch, seq) = match built_patch {
            Ok(built_patch) => built_patch,
            Err(error) => {
                self.background = None;
                self.slots.release_unused();
                // The refused contents hold a caller's values, whose `Drop` is
                // user code: they go with what the owner releases next, not
                // here, where the caller holds the owner borrowed.
                self.discarded
                    .extend(ops.drain(..).filter_map(SceneOp::into_content));
                self.ops = ops;
                return Err(error);
            }
        };
        let BuiltPatch {
            mut next,
            cost,
            depth_updates,
            slot_reads,
            damage,
            footprint,
            replaced: replaced_contents,
        } = built_patch;
        let id = SceneVersionId::new(self.lineage, seq);
        next.id = id;
        self.scratch.damage.applied(id);
        // The retained image holds the old background under every pixel the
        // content leaves uncovered, so a new one owes the whole frame.
        let background = self.background.take();
        if let Some(background) = background {
            next.background = background;
        }
        Popups::follow(
            self.current.inner(),
            &mut next,
            &Changes {
                touched: self.scratch.touched.as_slice(),
                placed: self.scratch.placed.as_slice(),
                followers: self.scratch.damage.moved_followers(),
                background: background.is_some(),
            },
        );
        let retired = self.scratch.retired.as_slice();
        // The count alone tells a raster cache that nodes retired; it finds
        // which ones among the nodes it keeps that the version no longer
        // holds, so a retiring patch allocates nothing for it.
        next.retired_total = next.retired_total.saturating_add(retired.len() as u64);
        for key in retired {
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
        self.cost.table.add(cost);
        self.cost.depth_updates += depth_updates;
        self.cost.slot_reads += slot_reads;
        self.cost.footprint.add(footprint);
        // A patch applied for another surface than the last one: its pixels
        // are not the ones the damage is relative to.
        self.patch_damage = match self.surface {
            Some(last) if last != surface => DamageRegion::Full(FullReason::SurfaceChanged),
            _ if background.is_some() => DamageRegion::Full(FullReason::BackgroundChanged),
            _ => damage,
        };
        self.surface = Some(surface);
        let folded = self.pending.push(id, self.patch_damage, replaced_contents);
        let next = self.scratch.spares.version(next);
        let replaced = std::mem::replace(&mut self.current, next);
        self.patched = Some(replaced.id());
        // The contents this patch replaced live on in the log until a
        // completion releases them. The version before waits among the
        // retiring ones until no other holder reads it, so its nodes can be
        // reclaimed; the oldest goes when there is no room. Those, and the
        // contents a fold of the log let go, are handed back, to drop once
        // the owner is free.
        let evicted = (self.retiring.len() == RETIRING).then(|| self.retiring.remove(0));
        self.retiring.push(replaced);
        // A content the patch published and then replaced or retired is in no
        // version: the buffer alone holds it, and it goes with the rest.
        self.discarded.extend(
            ops.drain(..)
                .filter_map(SceneOp::into_content)
                .filter(|content| Arc::strong_count(content) == 1),
        );
        self.ops = ops;
        let mut released = self.released(folded);
        released.versions.extend(evicted);
        Ok(AppliedPatch { id, released })
    }
}

/// The followers of an owner's current version that stand elsewhere than in the version its last
/// patch was applied to, or are shown in one of the two alone ([`SceneOwner::moved_followers`]).
///
/// It speaks of the version [`Self::since`] names and of no other, so a reader compares that with
/// the one it read before it takes a follower not named for one that stands still. A follower is
/// compared with the one of its rank on its link in the same boundary: one that has none there
/// before the patch is left out, and so may be followers of one boundary that exchange links.
#[derive(Debug, Clone, Copy)]
pub struct MovedFollowers<'o> {
    since: Option<SceneVersionId>,
    lineage: Lineage,
    /// Ascending by the entry after the patch.
    moved: &'o [(Address, Address)],
}

impl MovedFollowers<'_> {
    /// The version the patch was applied to, `None` when no patch was, or the last was refused.
    #[must_use]
    pub fn since(&self) -> Option<SceneVersionId> {
        self.since
    }

    /// Whether the patch moved none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.moved.is_empty()
    }

    /// Whether the follower at `at`, in the current version, is one of them.
    #[must_use]
    pub fn holds(&self, at: EntryAddress) -> bool {
        at.node.lineage() == self.lineage
            && self
                .moved
                .binary_search_by_key(
                    &place(Address {
                        node: at.node.key(),
                        entry: at.entry,
                    }),
                    |(_, after)| place(*after),
                )
                .is_ok()
    }
}

/// Where `at` stands among the followers of one version, as [`MovedFollowers`] orders them.
fn place(at: Address) -> (u64, EntryIndex) {
    (at.node.table_key(), at.entry)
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
        self.owner.ops.is_empty() && self.owner.background.is_none()
    }

    /// Gives the patch's version `background` (ADR-0469 §1). A background the
    /// current version already has buffers nothing; another one makes the
    /// patch non-empty and its damage full
    /// ([`FullReason::BackgroundChanged`]).
    pub fn set_background(&mut self, background: super::SceneBackground) {
        self.owner.background =
            (background != self.owner.current.background()).then_some(background);
    }

    /// Buffers `op`. Its ids are checked against the owner's lineage when the
    /// patch is applied.
    pub fn push(&mut self, op: SceneOp) {
        self.owner.ops.push(op);
    }

    /// `content`'s stream with the effects at the given entries replaced by
    /// new layers, the stream shared: how a composited-layer update
    /// republishes a boundary without repainting it. It copies the
    /// block of sixteen layers it writes into and reads the few siblings beside an
    /// effect that now draws otherwise, not the content's chunks, and its other effects
    /// only where a version looks a replaced one up otherwise (a leader made a clip). It
    /// is written into a content the owner reclaimed when it holds
    /// one ([`SceneOwner::restock`]).
    ///
    /// # Errors
    ///
    /// The first index that names no effect, or names one a second time;
    /// nothing is published. The owner keeps the layers it was handed, as it does
    /// what [`Self::discard`] hands it: an annotation's `Drop` is user code.
    pub fn with_effects(
        &mut self,
        content: &BoundaryContent,
        replaced: impl IntoIterator<Item = (EntryIndex, EffectLayer)>,
    ) -> Result<Arc<BoundaryContent>, EntryIndex> {
        let mut fresh = self.spare_over(content);
        let target =
            Arc::get_mut(&mut fresh).expect("BUG: a spare content is held by its pool alone");
        match content.effects_into(target, replaced) {
            Ok(()) => Ok(fresh),
            // The layers it was handed are user values: they drop with the
            // painter's other discarded contents.
            Err(index) => {
                self.owner.discarded.push(fresh);
                Err(index)
            }
        }
    }

    /// `content` with the chunks at the given entries replaced: how a repaint that changed a few
    /// render objects and moved nothing republishes a boundary. A fresh chunk is of the render
    /// object and the ordinal of the one it replaces. It costs the chunks replaced, and every other
    /// entry, layer and index is shared; one that reaches elsewhere costs the entries of the
    /// boundary.
    ///
    /// # Errors
    ///
    /// The first index that names no chunk of `content`.
    pub fn with_chunks(
        &mut self,
        content: &BoundaryContent,
        replaced: impl IntoIterator<Item = (EntryIndex, Arc<Chunk>)>,
    ) -> Result<Arc<BoundaryContent>, EntryIndex> {
        let mut fresh = self.spare_over(content);
        let target =
            Arc::get_mut(&mut fresh).expect("BUG: a spare content is held by its pool alone");
        match content.chunks_into(target, replaced) {
            Ok(()) => Ok(fresh),
            Err(index) => {
                self.owner.discarded.push(fresh);
                Err(index)
            }
        }
    }

    /// An emptied content to write an update of `content` into.
    ///
    /// A spare that kept only layer room, so the copy reuses its vectors and no stream a repaint's
    /// builder would write into is let go: of the newest few, the tightest that fits, so a small
    /// boundary leaves a large one the room it needs next; else the newest, whose vectors grow. Only
    /// when none is held, one that kept a stream.
    fn spare_over(&mut self, content: &BoundaryContent) -> Arc<BoundaryContent> {
        let owner = &mut *self.owner;
        let held = owner.spare_layers.len();
        let fitting = (held.saturating_sub(LAYER_SPARES_READ)..held)
            .rev()
            .filter_map(|at| Some((at, owner.spare_layers[at].room_beyond(content)?)))
            .min_by_key(|&(_, left)| left)
            .map(|(at, _)| at);
        let spare = match fitting.or_else(|| held.checked_sub(1)) {
            Some(at) => Some(owner.spare_layers.swap_remove(at)),
            None => owner.spare_streams.pop(),
        };
        spare.unwrap_or_else(|| Arc::new(content.blank()))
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
    /// the commands taken out of `commands` ([`DisplayList::refill`]): [`Chunk::new`] written
    /// into a chunk the owner reclaimed when it holds one ([`SceneOwner::restock`]).
    /// `commands` is left empty with room for the next recording
    /// ([`Canvas::record_into`](flui_painting::Canvas::record_into)).
    pub fn chunk(
        &mut self,
        owner: RenderId,
        ordinal: u32,
        version: ContentVersion,
        commands: &mut DisplayList,
    ) -> Arc<Chunk> {
        if let Some(mut spare) = self.owner.spare_chunks.pop()
            && let Some(held) = Arc::get_mut(&mut spare)
        {
            held.refill(owner, ordinal, version, commands);
            return spare;
        }
        let mut held = DisplayList::new();
        held.refill(commands);
        Arc::new(Chunk::new(owner, ordinal, version, held))
    }

    /// Drops what `builder` took since `mark` ([`ContentBuilder::truncate`]):
    /// the paint of a subtree a clip hides all of (ADR-0490). Each chunk it
    /// drops that nothing else holds is emptied and kept for the next runs
    /// ([`Self::chunk`]), as a released content's are, so a paint that learns
    /// its subtree is hidden records the next one into the same buffers. One
    /// whose drop can run a caller's code ([`DisplayList::holds_callers_value`])
    /// is discarded ([`Self::discard`]).
    pub fn truncate(&mut self, builder: &mut ContentBuilder, mark: ContentMark) {
        let SceneOwner {
            spare_chunks: spare,
            discarded,
            ..
        } = &mut *self.owner;
        let mut deferred: Option<ContentBuilder> = None;
        builder.truncate_handing(mark, |item| match item {
            super::content::Truncated::Chunk(mut chunk) => {
                let Some(held) = Arc::get_mut(&mut chunk) else {
                    return;
                };
                if held.commands().holds_callers_value() {
                    deferred
                        .get_or_insert_with(BoundaryContent::builder)
                        .chunk(chunk);
                } else if spare.len() < SPARE_CHUNKS && held.room() <= KEPT_CHUNK_ROOM {
                    held.empty();
                    spare.push(chunk);
                }
            }
            super::content::Truncated::Effect(effect) => {
                if effect.as_layer().holds_callers_value() {
                    let content = deferred.get_or_insert_with(BoundaryContent::builder);
                    content.push_effect(effect, RenderId::new(1), 0);
                    content.pop_effect();
                }
            }
        });
        if let Some(content) = deferred {
            discarded.push(content.finish_shared());
        }
    }

    /// Hands the owner a content the painter recorded and gives up: one of a
    /// patch that was never applied, or what a walk of a hidden subtree read.
    /// Its annotations and its recordings are user values whose `Drop` is user
    /// code, so the owner drops it outside the painter's borrows: with what the
    /// next apply or completion releases ([`ReleasedContents`]), and where no
    /// patch is applied, when the next one opens ([`SceneOwner::writer`]).
    pub fn discard(&mut self, content: Arc<BoundaryContent>) {
        self.owner.discarded.push(content);
    }

    /// The version the patch applies to.
    #[must_use]
    pub fn current(&self) -> &SceneVersion {
        &self.owner.current
    }
}
