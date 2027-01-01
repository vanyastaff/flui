//! A chunk's IR kept past its frame, so an unchanged chunk drawn again under
//! the same device transform replays it instead of recording its commands
//! again (ADR-0304 §9).
//!
//! A `ChunkRecording` is the slice of the segment one chunk appended: every
//! arena's new elements, with each range, offset and index made relative to
//! where the chunk began, runs that carry no clip chain, and the glyphs the
//! chunk placed, not culled by the scissor it was captured under but by a
//! window around the target, which text that reaches past it is cut by
//! (`CaptureWindow`, ADR-0562). Splicing
//! it (`DrawSegment::splice`) rebases them onto the segment as it stands,
//! applies the state the chunk is entered under (ADR-0306 §2): each region
//! takes the entry scissor, the entry SDF clip fills the instances, the runs
//! take the entry clip chain, and the glyphs wholly outside the entry
//! scissor are left out, as recording the chunk there would leave them out.
//! It re-runs each arena's merge rule on its first element, and on the run
//! and tessellated batch after one the cull emptied. Only a chunk that
//! leaves the segment's draw order and layer depth alone, opens no clip of
//! its own and draws no external texture is kept: every element it appended
//! then sits under the entry's scissor and clip alone.
//!
//! What the IR bakes from outside the chunk is in its key: the device
//! transform (`RasterKey`), the size of the target and whether its text has
//! stripes (`AmbientKey`) and the painter's resources as a whole (`ResourceEpoch`), one for each font
//! source, which a reset of its fonts or a raster panic replaces. A glyph
//! texel or an image's atlas rectangle is valid only while what holds it is
//! the one the recording drew: the recording keeps the [`Generation`] of
//! each tile of glyphs and each image it names, and its splice checks each
//! against the atlas and the texture cache (ADR-0461 §3, ADR-0511 §4), so an
//! eviction leaves every recording that does not name what went.
//! The scissor and clip are not in the key, so one recording serves a chunk
//! scrolled under a fixed clip and a chunk drawn under two clips.
//! A recording that left glyphs out serves only where its window holds the
//! pixels the chunk can change (`CachedRecording`).
//!
//! [`Generation`]: crate::resources::generation::Generation

pub(crate) mod admission;
mod capture;
mod key;
mod named_bases;
mod splice;
mod tail;
mod window;

pub(crate) use self::admission::Admission;
pub(crate) use self::capture::{ArenaBases, ChunkRecording, SegmentMark};
pub(crate) use self::key::{
    AmbientKey, CachePolicy, ChunkOrigin, ChunkSlot, RasterKey, RecordingKey, ResourceEpoch,
};
pub(crate) use self::splice::SpliceAmbient;
pub(crate) use self::splice::outside_scissor;
pub(crate) use self::window::CaptureWindow;

use std::num::NonZeroU64;
use std::sync::{Arc, Weak};

use flui_foundation::{IdMint, MemoryHolderKind};
use flui_layer::{BoundaryContent, ContentVersion, Lineage, SceneNodeId, SceneVersion};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::record::command_ir::ScissorRect;
use crate::record::pixel_shift::PixelOrigin;
use crate::record::tallied_map::TalliedMap;
use crate::resources::glyph_atlas::FontSource;
use crate::resources::memory::{DrawTick, EvictionResult, HolderReport, MemoryClass, MemoryHolder};
use crate::resources::recency::{EntryId, RecencyList};

/// What the cache holds of a chunk drawn at one place ([`RecordingCache::kept`]).
#[derive(Debug)]
pub(crate) enum CachedRecording<'a> {
    /// No recording.
    Nothing,
    /// A recording of all that shows there.
    Here(&'a ChunkRecording),
    /// A recording whose window does not reach all that shows there. `drawn` says whether this
    /// frame drew it already: the chunk then stands at two places, and one recording serves one.
    Elsewhere { drawn: bool },
}

/// The lineage of the scene version each target of a painter last drew.
///
/// A content version compares equal only within its lineage, and a target
/// that draws another lineage's version (a new scene owner, a renewed one)
/// or detaches never draws the old one's content again, so once no target
/// draws a lineage its recordings are dead: [`Self::draws`] names it, and
/// the painter drops them then instead of when the budget evicts them.
#[derive(Debug)]
pub(crate) struct DrawnLineages<T> {
    drawn: FxHashMap<T, Lineage>,
}

impl<T: std::hash::Hash + Eq> DrawnLineages<T> {
    pub(crate) fn new() -> Self {
        Self {
            drawn: FxHashMap::default(),
        }
    }

    /// Notes that `target` draws `scene`, or nothing once it detaches
    /// (`None`), and answers the lineage it drew before when no target draws
    /// that lineage any more.
    pub(crate) fn draws(&mut self, target: T, scene: Option<&SceneVersion>) -> Option<Lineage> {
        let previous = match scene {
            None => self.drawn.remove(&target)?,
            Some(version) => {
                let lineage = version.id().lineage();
                let previous = self.drawn.insert(target, lineage)?;
                if previous == lineage {
                    return None;
                }
                previous
            }
        };
        // A handful of targets: one per window or offscreen slot.
        (!self.drawn.values().any(|&drawn| drawn == previous)).then_some(previous)
    }
}

/// The recordings kept under one content version, and the chunk slot
/// `by_slot` and `by_node` file the version under.
#[derive(Debug, Default)]
struct ContentRecordings {
    places: SmallVec<[EntryId; PER_CONTENT]>,
    /// `None` while every recording of the version was kept with no
    /// scene-node origin.
    slot: Option<ChunkSlot>,
}

/// The content versions kept for one scene node, and the node's content
/// they were last checked against.
#[derive(Debug)]
struct NodeRecordings {
    /// The content [`RecordingCache::sync_node`] last checked the versions
    /// against, or the one the first of them was drawn from. A `Weak` keeps
    /// the content's allocation, so no later content takes its address while
    /// the cache compares against it.
    content: Weak<BoundaryContent>,
    versions: SmallVec<[ContentVersion; 4]>,
}

impl NodeRecordings {
    /// Whether the versions were last checked against `content`: an address
    /// comparison, with no reference count touched.
    fn checked_against(&self, content: &Arc<BoundaryContent>) -> bool {
        std::ptr::eq(self.content.as_ptr(), Arc::as_ptr(content))
    }
}

/// One kept recording, the frame it was last rastered in, and where its
/// place sits in its lineage's list.
#[derive(Debug)]
struct Entry {
    key: RecordingKey,
    recording: ChunkRecording,
    last_rastered: u64,
    lineage_at: usize,
}

/// What a kept recording costs the budget beyond what it holds itself: the
/// rest of its boxed entry, its node in the recency list and one place in
/// each index.
const ENTRY_OVERHEAD: usize = std::mem::size_of::<Entry>() - std::mem::size_of::<ChunkRecording>()
    + RecencyList::<Box<Entry>>::NODE_BYTES
    + 2 * std::mem::size_of::<EntryId>();

/// A chunk keeps at most this many recordings (two transforms or ambients,
/// say a chunk drawn in two places), so one that moves every frame does not
/// fill the budget alone.
const PER_CONTENT: usize = 2;

/// The recordings a painter keeps, keyed by [`RecordingKey`]: a cache-class
/// holder of the memory ledger (ADR-0461), whose one order evicts the least
/// recently rastered first.
///
/// Each recording sits boxed in a [`RecencyList`] in the order it was last
/// rastered, so an eviction takes the oldest without looking at the others
/// and a free node of the list holds a few words. Four [`TalliedMap`]s find
/// its place: by content version, by lineage, by logical chunk slot (so a
/// repainted chunk evicts its replaced content version on admission), and by
/// scene node (so an unmounted node or removed chunk slot evicts its stale
/// recordings without waiting for the ledger's budget). Every recording
/// leaves through [`Self::evict`], which keeps the four, the bytes and the
/// eviction count together. Every step through the list and the maps counts
/// what it touches in a test build (`take_visits`). Once the cache is empty
/// it lets the room of all maps go.
#[derive(Debug)]
pub(crate) struct RecordingCache {
    by_content: TalliedMap<ContentVersion, ContentRecordings>,
    by_lineage: TalliedMap<Lineage, Vec<EntryId>>,
    by_slot: TalliedMap<ChunkSlot, ContentVersion>,
    by_node: TalliedMap<SceneNodeId, NodeRecordings>,
    retired_seen: FxHashMap<Lineage, u64>,
    /// The retired nodes [`Self::evict_retired_nodes`] found, empty between
    /// calls; kept for its room.
    retired_scan: Vec<SceneNodeId>,
    recency: RecencyList<Box<Entry>>,
    /// What the kept recordings hold, each with [`ENTRY_OVERHEAD`].
    bytes: usize,
    /// The ledger's draw tick now being drawn.
    frame: u64,
    mint: IdMint<NonZeroU64>,
    /// The epoch of each font source's recordings, `None` once the mint is
    /// spent: nothing is kept after that.
    epochs: [Option<ResourceEpoch>; FontSource::COUNT],
    /// The font source of the scenes recorded now.
    source: FontSource,
    /// Recordings dropped since [`Self::take_evictions`] last reported.
    evictions: u64,
    /// The keys drawn but not kept yet, which a recording is captured under
    /// only once they are drawn on enough frames, at most
    /// [`admission::CANDIDATES`] of them.
    candidates: admission::Candidates<RecordingKey>,
}

impl RecordingCache {
    pub(crate) fn new() -> Self {
        let mint = IdMint::new();
        let epochs = Self::fresh_epochs(&mint);
        Self {
            by_content: TalliedMap::new(),
            by_lineage: TalliedMap::new(),
            by_slot: TalliedMap::new(),
            by_node: TalliedMap::new(),
            retired_seen: FxHashMap::default(),
            retired_scan: Vec::new(),
            recency: RecencyList::new(),
            bytes: 0,
            frame: 0,
            mint,
            epochs,
            source: FontSource::Ordinary,
            evictions: 0,
            candidates: admission::Candidates::new(),
        }
    }

    fn fresh_epochs(mint: &IdMint<NonZeroU64>) -> [Option<ResourceEpoch>; FontSource::COUNT] {
        std::array::from_fn(|_| mint.next().ok().map(ResourceEpoch))
    }

    /// The epoch a recording made now is keyed by; `None` when nothing is
    /// kept.
    pub(crate) fn epoch(&self) -> Option<ResourceEpoch> {
        self.epochs[self.source as usize]
    }

    /// Records the scenes of `source` from now on. The recordings of each
    /// source stay while another is selected; `forget` drops those `source`
    /// has, whose glyphs came from faces that went.
    pub(crate) fn select_source(&mut self, source: FontSource, forget: bool) {
        self.source = source;
        if !forget {
            return;
        }
        let passed = std::mem::replace(
            &mut self.epochs[source as usize],
            self.mint.next().ok().map(ResourceEpoch),
        );
        let dropped: Vec<EntryId> = self
            .by_lineage
            .values()
            .flatten()
            .copied()
            .filter(|&place| {
                self.recency
                    .peek(place)
                    .is_some_and(|entry| Some(entry.key.epoch) == passed)
            })
            .collect();
        for place in dropped {
            self.evict(place);
        }
        self.release_if_empty();
    }

    /// The painter's resources changed under every kept recording: they are
    /// dropped, with the candidates keyed by the same epochs and the room
    /// that held them, and later ones are keyed by new epochs.
    pub(crate) fn advance_epoch(&mut self) {
        while let Some(oldest) = self.recency.oldest() {
            self.evict(oldest);
        }
        self.release();
        self.candidates.release();
        self.epochs = Self::fresh_epochs(&self.mint);
    }

    /// Lets the room of the list and the maps go, and what the retired-node
    /// check has seen. Called only once every recording has been evicted.
    fn release(&mut self) {
        self.by_content.release();
        self.by_lineage.release();
        self.by_slot.release();
        self.by_node.release();
        self.retired_seen = FxHashMap::default();
        self.recency.release();
    }

    fn release_if_empty(&mut self) {
        if self.recency.len() == 0 {
            self.release();
        }
    }

    /// The place of the recording `key` names.
    fn place(&mut self, key: &RecordingKey) -> Option<EntryId> {
        let Self {
            by_content,
            recency,
            ..
        } = self;
        by_content
            .get(&key.content)?
            .places
            .iter()
            .copied()
            .find(|&place| recency.get(place).key == *key)
    }

    /// The recording `key` names for a chunk at `origin` that can change `shown`. One that shows
    /// there is stamped as rastered this frame.
    pub(crate) fn kept(
        &mut self,
        key: &RecordingKey,
        shown: ScissorRect,
        origin: PixelOrigin,
    ) -> CachedRecording<'_> {
        let Some(place) = self.place(key) else {
            return CachedRecording::Nothing;
        };
        let frame = self.frame;
        let entry = self.recency.get(place);
        if !entry.recording.shows(shown, origin) {
            return CachedRecording::Elsewhere {
                drawn: entry.last_rastered == frame,
            };
        }
        let entry = self.recency.touch(place);
        entry.last_rastered = frame;
        CachedRecording::Here(&entry.recording)
    }

    /// The recording `key` names, stamped as rastered this frame.
    #[cfg(test)]
    pub(crate) fn get(&mut self, key: &RecordingKey) -> Option<&ChunkRecording> {
        let place = self.place(key)?;
        let entry = self.recency.touch(place);
        entry.last_rastered = self.frame;
        Some(&entry.recording)
    }

    /// Takes the recording at `place` out of the list and every index, and
    /// counts it evicted: the only way a recording leaves the cache. Its
    /// content version leaves `by_content`, and its slot in `by_slot` and
    /// `by_node`, with its last recording. Touches only the entries that
    /// name the recording.
    fn evict(&mut self, place: EntryId) {
        let entry = self.recency.remove(place);
        let content = entry.key.content;
        let lineage = content.lineage();
        if let Some(places) = self.by_lineage.get_mut(&lineage) {
            places.swap_remove(entry.lineage_at);
            let moved = places.get(entry.lineage_at).copied();
            let emptied = places.is_empty();
            if let Some(moved) = moved {
                self.recency.get(moved).lineage_at = entry.lineage_at;
            }
            if emptied {
                self.by_lineage.remove(&lineage);
            }
        }
        // `Some` once the version's last recording left, with its slot.
        let mut emptied_version = None;
        if let Some(kept) = self.by_content.get_mut(&content) {
            kept.places.retain(|listed| *listed != place);
            if kept.places.is_empty() {
                emptied_version = Some(kept.slot);
            }
        }
        if let Some(slot) = emptied_version {
            self.by_content.remove(&content);
            if let Some(slot) = slot {
                self.unlink_slot(content, slot);
            }
        }
        self.bytes = self
            .bytes
            .saturating_sub(entry.recording.bytes + ENTRY_OVERHEAD);
        self.evictions = self.evictions.saturating_add(1);
    }

    /// Takes `content` out of `slot`'s place in `by_slot`, when it still
    /// holds it, and out of its node's versions, the node with its last.
    fn unlink_slot(&mut self, content: ContentVersion, slot: ChunkSlot) {
        if self.by_slot.get(&slot) == Some(&content) {
            self.by_slot.remove(&slot);
        }
        if let Some(node) = self.by_node.get_mut(&slot.node) {
            node.versions.retain(|version| *version != content);
            if node.versions.is_empty() {
                self.by_node.remove(&slot.node);
            }
        }
    }

    /// Files `content`, which holds a kept recording, under `origin`'s slot
    /// and node, and out of another slot it was filed under before. A node
    /// filed for the first time is checked against the content `origin`
    /// names, which drew it.
    fn link_slot(&mut self, content: ContentVersion, origin: ChunkOrigin<'_>) {
        let Some(kept) = self.by_content.get_mut(&content) else {
            return;
        };
        let previous = kept.slot.replace(origin.slot);
        if let Some(previous) = previous
            && previous != origin.slot
        {
            self.unlink_slot(content, previous);
        }
        self.by_slot.insert(origin.slot, content);
        let node = self
            .by_node
            .get_or_insert_with(origin.slot.node, || NodeRecordings {
                content: Arc::downgrade(origin.content),
                versions: SmallVec::new(),
            });
        if !node.versions.contains(&content) {
            node.versions.push(content);
        }
    }

    /// Evicts every recording kept under `content`.
    fn evict_content(&mut self, content: ContentVersion) {
        let Some(kept) = self.by_content.get(&content) else {
            return;
        };
        let places = kept.places.clone();
        for place in places {
            self.evict(place);
        }
    }

    /// Notes a draw under `key`, which the cache does not hold, and answers
    /// whether to capture the recording it makes: only once `key` has been
    /// drawn on [`admission::DRAWS_TO_ADMIT`] frames, so a chunk
    /// drawn once is recorded and never captured (ADR-0304 §9).
    pub(crate) fn admission(&mut self, key: RecordingKey) -> Admission {
        self.candidates.draw(key, self.frame)
    }

    /// Drops the recording `key` names.
    pub(crate) fn remove(&mut self, key: &RecordingKey) {
        if let Some(place) = self.place(key) {
            self.evict(place);
        }
    }

    /// Drops every recording kept under `node`.
    pub(crate) fn drop_node(&mut self, node: SceneNodeId) {
        let Some(kept) = self.by_node.get(&node) else {
            return;
        };
        let versions = kept.versions.clone();
        for content in versions {
            self.evict_content(content);
        }
        self.release_if_empty();
    }

    /// Evicts cached recordings of scene nodes retired on `scene`'s lineage
    /// since the last check: once the lineage's retirement count grew, every
    /// node this cache keeps for the lineage that `scene` no longer holds.
    /// Costs one integer read when no node retired, and otherwise one lookup
    /// per node kept, a number the byte budget bounds. The nodes found go
    /// through a buffer the cache keeps, so a retiring frame allocates only
    /// when it finds more than any frame before it.
    pub(crate) fn evict_retired_nodes(&mut self, scene: &SceneVersion) {
        let total = scene.retired_count();
        if total == 0 {
            return;
        }
        let lineage = scene.id().lineage();
        let seen = self.retired_seen.get(&lineage).copied().unwrap_or(0);
        if total <= seen {
            return;
        }
        self.retired_seen.insert(lineage, total);
        let mut gone = std::mem::take(&mut self.retired_scan);
        gone.extend(
            self.by_node
                .keys()
                .copied()
                .filter(|node| node.lineage() == lineage && scene.node(*node).is_none()),
        );
        for node in gone.drain(..) {
            self.drop_node(node);
        }
        self.retired_scan = gone;
    }

    /// Synchronises `node`'s cached chunk slots with a republished `content`,
    /// evicting slots that disappeared or became uncacheable. Costs one hash
    /// lookup when `node`'s versions were last checked against `content`.
    pub(crate) fn sync_node(&mut self, node: SceneNodeId, content: &Arc<BoundaryContent>) {
        let Some(kept) = self.by_node.get_mut(&node) else {
            return;
        };
        if kept.checked_against(content) {
            return;
        }
        kept.content = Arc::downgrade(content);
        let versions = kept.versions.clone();
        let entries = content.entries();
        for version in versions {
            let Some(slot) = self.by_content.get(&version).and_then(|kept| kept.slot) else {
                continue;
            };
            let still_cacheable_slot = entries.iter().any(|entry| {
                matches!(
                    entry,
                    flui_layer::Entry::Chunk { chunk, .. }
                        if chunk.owner() == slot.owner
                            && chunk.ordinal() == slot.ordinal
                            && chunk.textures().is_empty()
                )
            });
            if !still_cacheable_slot {
                self.evict_content(version);
            }
        }
        self.release_if_empty();
    }

    /// Keeps `recording` under `key` with no scene-node slot provenance.
    #[cfg(test)]
    pub(crate) fn insert(&mut self, key: RecordingKey, recording: ChunkRecording) {
        self.insert_at(key, None, recording);
    }

    /// Keeps `recording` under `key` and optional scene-node `origin`; one
    /// keyed by an epoch that has passed is dropped.
    ///
    /// A slot names one chunk of its node's content (a chunk's ordinal counts
    /// its owner's runs in its boundary), so another content version filed
    /// under `origin`'s slot is one this chunk replaced: it is evicted first.
    pub(crate) fn insert_at(
        &mut self,
        key: RecordingKey,
        origin: Option<ChunkOrigin<'_>>,
        recording: ChunkRecording,
    ) {
        if self.epoch() != Some(key.epoch) {
            return;
        }
        if let Some(origin) = origin
            && let Some(&replaced) = self.by_slot.get(&origin.slot)
            && replaced != key.content
        {
            self.evict_content(replaced);
        }
        let siblings: SmallVec<[EntryId; PER_CONTENT]> = self
            .by_content
            .get(&key.content)
            .map_or_default(|kept| kept.places.clone());
        // The recording it replaces, or else the sibling it pushes out.
        let replaced = siblings
            .iter()
            .copied()
            .find(|&place| self.recency.get(place).key == key)
            .or_else(|| {
                (siblings.len() >= PER_CONTENT)
                    .then(|| {
                        siblings
                            .iter()
                            .copied()
                            .min_by_key(|&place| self.recency.get(place).last_rastered)
                    })
                    .flatten()
            });
        if let Some(replaced) = replaced {
            self.evict(replaced);
        }
        self.bytes = self.bytes.saturating_add(recording.bytes + ENTRY_OVERHEAD);
        let lineage = key.content.lineage();
        let lineage_at = self.by_lineage.get(&lineage).map_or(0, Vec::len);
        let place = self.recency.push_newest(Box::new(Entry {
            key,
            recording,
            last_rastered: self.frame,
            lineage_at,
        }));
        self.by_lineage.get_or_default(lineage).push(place);
        self.by_content
            .get_or_default(key.content)
            .places
            .push(place);
        if let Some(origin) = origin {
            self.link_slot(key.content, origin);
        }
    }

    /// Drops every recording of a content version of `lineage`, at the cost
    /// of the ones dropped: no target draws its scenes any more, and no other
    /// lineage's content compares equal to one of them.
    pub(crate) fn drop_lineage(&mut self, lineage: Lineage) {
        self.retired_seen.remove(&lineage);
        while let Some(place) = self
            .by_lineage
            .get(&lineage)
            .and_then(|places| places.last().copied())
        {
            self.evict(place);
        }
        self.release_if_empty();
    }

    /// How many recordings left the cache since this was last asked, which
    /// starts the count again, and the bytes it holds now.
    #[cfg(test)]
    pub(crate) fn take_counts(&mut self) -> (u64, u64) {
        let evictions = std::mem::take(&mut self.evictions);
        (evictions, u64::try_from(self.bytes).unwrap_or(u64::MAX))
    }

    /// How many recordings left the cache since this was last asked, which
    /// starts the count again: gathered by the context's `PainterReports`
    /// before a report and before the painter is torn down.
    pub(crate) fn take_evictions(&mut self) -> u64 {
        std::mem::take(&mut self.evictions)
    }

    /// How many recordings the cache holds.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.recency.len()
    }

    /// The room of the recency list, of the content and lineage indexes and
    /// of the candidates' list and index, in nodes and entries.
    #[cfg(test)]
    fn capacity(&self) -> [usize; 5] {
        let [candidates, candidate_places] = self.candidates.capacity();
        [
            self.recency.capacity(),
            self.by_content.capacity(),
            self.by_lineage.capacity(),
            candidates,
            candidate_places,
        ]
    }

    /// The nodes and map entries every step since this was last asked
    /// touched, lookups, insertions, evictions and drops alike, which starts
    /// the count again.
    #[cfg(test)]
    pub(crate) fn take_visits(&mut self) -> u64 {
        self.recency.take_visits()
            + self.by_content.take_visits()
            + self.by_lineage.take_visits()
            + self.by_slot.take_visits()
            + self.by_node.take_visits()
            + self.candidates.take_visits()
    }

    /// Every index holds every kept recording's place consistently: each
    /// recording is listed once under its content version and once in its
    /// lineage's list at the position it knows, no list is empty, and the
    /// versions filed under a slot are exactly the ones `by_slot` and
    /// `by_node` name, each under that slot and its node.
    #[cfg(test)]
    pub(crate) fn check_indexes(&mut self) {
        let held = self.recency.len();
        let contents: Vec<(ContentVersion, Vec<EntryId>, Option<ChunkSlot>)> = self
            .by_content
            .iter()
            .map(|(&version, kept)| (version, kept.places.to_vec(), kept.slot))
            .collect();
        let lists: Vec<Vec<EntryId>> = self.by_lineage.values().cloned().collect();
        assert_eq!(
            contents
                .iter()
                .map(|(_, places, _)| places.len())
                .sum::<usize>(),
            held,
            "places by content"
        );
        for (version, places, _) in &contents {
            assert!(!places.is_empty(), "{version:?} lists no recording");
            for &place in places {
                assert_eq!(self.recency.get(place).key.content, *version);
            }
        }
        assert_eq!(
            lists.iter().map(Vec::len).sum::<usize>(),
            held,
            "places by lineage"
        );
        for list in lists {
            assert!(!list.is_empty(), "an empty lineage list");
            for (at, place) in list.into_iter().enumerate() {
                assert_eq!(self.recency.get(place).lineage_at, at);
            }
        }
        let slot_of = |version: ContentVersion| {
            contents
                .iter()
                .find(|(listed, _, _)| *listed == version)
                .and_then(|(_, _, slot)| *slot)
        };
        let filed = contents
            .iter()
            .filter(|(_, _, slot)| slot.is_some())
            .count();
        let slots: Vec<(ChunkSlot, ContentVersion)> = self
            .by_slot
            .iter()
            .map(|(&slot, &version)| (slot, version))
            .collect();
        assert_eq!(slots.len(), filed, "by_slot names every filed version once");
        for (slot, version) in slots {
            assert_eq!(slot_of(version), Some(slot), "by_slot names {version:?}");
        }
        let nodes: Vec<(SceneNodeId, Vec<ContentVersion>)> = self
            .by_node
            .iter()
            .map(|(&node, kept)| (node, kept.versions.to_vec()))
            .collect();
        assert_eq!(
            nodes
                .iter()
                .map(|(_, versions)| versions.len())
                .sum::<usize>(),
            filed,
            "by_node names every filed version once"
        );
        for (node, versions) in nodes {
            assert!(!versions.is_empty(), "{node:?} lists no version");
            for version in versions {
                assert_eq!(
                    slot_of(version).map(|slot| slot.node),
                    Some(node),
                    "by_node names {version:?}"
                );
            }
        }
    }
}

impl MemoryHolder for RecordingCache {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = u64::try_from(self.bytes).unwrap_or(u64::MAX);
        report.held(MemoryHolderKind::Recordings, MemoryClass::Cache, bytes);
    }

    /// Ages the candidates the last draw did not draw, and starts `now`.
    fn begin_draw(&mut self, now: DrawTick) {
        if now.count() != self.frame {
            self.candidates.end_frame(self.frame);
            self.frame = now.count();
        }
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        let oldest = DrawTick::from_count(self.recency.peek_oldest()?.last_rastered);
        (oldest < now).then_some(oldest)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Cache {
            return EvictionResult::default();
        }
        let held = self.bytes;
        while u64::try_from(held - self.bytes).unwrap_or(u64::MAX) < need
            && let Some(entry) = self.recency.peek_oldest()
            && entry.last_rastered < before.count()
        {
            let oldest = self
                .recency
                .oldest()
                .expect("BUG: the list peeked an oldest entry");
            self.evict(oldest);
        }
        self.release_if_empty();
        EvictionResult {
            bytes: u64::try_from(held - self.bytes).unwrap_or(u64::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_foundation::{RenderId, SurfaceGeneration};
    use flui_layer::{
        BoundaryContent, Chunk, ContentVersion, SceneNodeId, SceneOp, SceneOwner, SurfaceKey,
    };
    use flui_painting::DisplayList;

    use super::{
        AmbientKey, ChunkOrigin, ChunkRecording, ChunkSlot, RasterKey, RecordingCache, RecordingKey,
    };
    use crate::record::clip_slot::ClipSlot;
    use crate::record::pixel_shift::PixelOrigin;
    use crate::resources::glyph_atlas::{FontSource, GlyphPlacements};
    use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder, MemoryLedger, evict_to};

    fn translated(x: f64, y: f64) -> Matrix4 {
        Matrix4::translation(x, y, 0.0)
    }

    /// `matrix` as the transform a chunk is entered under, at rest.
    fn at_rest(matrix: Matrix4) -> crate::record::ctm::Ctm {
        let mut ctm = crate::record::ctm::Ctm::IDENTITY;
        ctm.concat(
            &glam::DMat4::from_cols_array(&matrix.m),
            flui_layer::TransformMotion::AtRest,
        );
        ctm
    }

    /// `rect`, whole pixels already, through the grid of the identity.
    fn fitted(rect: Rect<f64>) -> crate::record::state_stack::GridRect {
        crate::record::state_stack::GpuStateStack::new()
            .fit_edges(rect)
            .expect("a rect of whole pixels fits under the identity")
    }

    /// A translation carried in whole pixels changes no bit of the key: the
    /// bits are the rest frame's, and the carry moves the origin (ADR-0425
    /// §3). The same translation at rest keys by its own fraction.
    #[test]
    fn a_carried_translation_keeps_the_key_of_its_rest_frame() {
        let carried = |x: f64| {
            let mut ctm = at_rest(translated(0.25, 0.5));
            ctm.concat(
                &glam::DMat4::from_cols_array(&translated(x, 0.0).m),
                flui_layer::TransformMotion::Moving,
            );
            RasterKey::from_ctm(&ctm).expect("in range")
        };
        let (key, origin) = carried(3.4);
        let (other, moved) = carried(1_000.6);
        assert_eq!(key, other, "a carried translation keys by the rest frame");
        assert_eq!(
            origin.pixels(),
            (3, 0),
            "0.25 + fit(3.4) has 3 whole pixels"
        );
        assert_eq!(moved.pixels(), (1_001, 0), "0.25 + fit(1000.6) has 1001");
        let resting = RasterKey::from_ctm(&at_rest(translated(3.65, 0.5)))
            .expect("in range")
            .0;
        assert_ne!(
            key, resting,
            "at rest, the translation's own fraction keys it"
        );
    }

    fn versions(count: usize) -> Vec<ContentVersion> {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        (0..count)
            .map(|_| writer.next_content_version().expect("a content version"))
            .collect()
    }

    /// A recording that draws nothing and charges the cache `bytes`, its
    /// entry's overhead among them.
    fn recording(bytes: usize) -> ChunkRecording {
        ChunkRecording {
            rects: Vec::new(),
            elliptical_rects: Vec::new(),
            arcs: Vec::new(),
            shadows: Vec::new(),
            linear_gradients: Vec::new(),
            radial_gradients: Vec::new(),
            sweep_gradients: Vec::new(),
            glyphs: Vec::new(),
            placed_glyphs: Vec::new(),
            stops: Vec::new(),
            mesh_vertices: Vec::new(),
            mesh_indices: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
            shader_fills: Vec::new(),
            textured_mesh_vertices: Vec::new(),
            textured_mesh_indices: Vec::new(),
            tess_batches: Vec::new(),
            grown_batch: None,
            resident_mesh_instances: Vec::new(),
            resident_mesh_batches: Vec::new(),
            grown_resident_batch: None,
            glyph_scissors: Vec::new(),
            placed_glyph_scissors: Vec::new(),
            rect_scissors: Vec::new(),
            elliptical_rect_scissors: Vec::new(),
            arc_scissors: Vec::new(),
            shadow_scissors: Vec::new(),
            linear_gradient_runs: Vec::new(),
            radial_gradient_runs: Vec::new(),
            sweep_gradient_runs: Vec::new(),
            cached_images: Vec::new(),
            runs: Vec::new(),
            clip: ClipSlot::NONE,
            cut: None,
            origin: PixelOrigin::from_bounded(0.0, 0.0),
            window: None,
            farthest: 0.0,
            glyph_placements: GlyphPlacements::default(),
            glyph_extent: None,
            bytes: bytes
                .checked_sub(super::ENTRY_OVERHEAD)
                .expect("BUG: a test recording charges at least an entry's overhead"),
        }
    }

    /// The key of `content` drawn at `x` under `cache`'s epoch.
    fn key(cache: &RecordingCache, content: ContentVersion, x: f64) -> RecordingKey {
        let ctm = translated(x, 0.0);
        RecordingKey {
            content,
            raster: RasterKey::from_ctm(&at_rest(ctm))
                .expect("a translation is kept")
                .0,
            ambient: AmbientKey::new((64, 64), false),
            epoch: cache.epoch().expect("a fresh cache has an epoch"),
        }
    }

    /// A transform is kept when it is a finite planar affine one whose
    /// translation stays below 2^23 pixels.
    #[test]
    fn a_raster_key_holds_planar_affine_transforms_in_range() {
        let mut projective = Matrix4::IDENTITY;
        projective.m[3] = 0.001;
        let mut depth = Matrix4::IDENTITY;
        depth.m[14] = 1.0;
        let mut infinite = Matrix4::IDENTITY;
        infinite.m[0] = f64::INFINITY;
        let mut sheared = Matrix4::IDENTITY;
        sheared.m[4] = 0.5;
        for (row, ctm, kept) in [
            ("identity", Matrix4::IDENTITY, true),
            ("a fractional translation", translated(3.25, -7.5), true),
            ("a shear", sheared, true),
            ("a projective row", projective, false),
            ("a depth translation", depth, false),
            ("a non-finite scale", infinite, false),
            (
                "a translation at the limit",
                translated(8_388_608.0, 0.0),
                false,
            ),
            (
                "a translation below the limit",
                translated(8_388_607.0, 0.0),
                true,
            ),
        ] {
            assert_eq!(RasterKey::from_ctm(&at_rest(ctm)).is_some(), kept, "{row}");
        }
    }

    /// A move by whole device pixels keeps the key of a settled transform at a ratio with no
    /// finite binary form, on the grid and, sheared, off it, where the last bits of the composed
    /// translation differ from place to place.
    #[test]
    fn a_whole_move_at_a_fractional_ratio_keeps_the_key() {
        for sheared in [false, true] {
            let key = |device: u32| {
                let mut ctm = at_rest(Matrix4::scaling(1.1, 1.1, 1.0));
                if sheared {
                    let mut shear = Matrix4::IDENTITY;
                    shear.m[4] = 0.5;
                    ctm.concat(
                        &glam::DMat4::from_cols_array(&shear.m),
                        flui_layer::TransformMotion::AtRest,
                    );
                }
                for y in [100.3, -f64::from(device) / 1.1, 7.0 * 16.0] {
                    ctm.concat(
                        &glam::DMat4::from_translation(glam::dvec3(0.0, y, 0.0)),
                        flui_layer::TransformMotion::AtRest,
                    );
                }
                (
                    ctm.draw().w_axis.y.rem_euclid(1.0),
                    RasterKey::from_ctm(&ctm),
                )
            };
            let (first, settled) = key(0);
            let mut composed_differ = false;
            for device in 1..200 {
                // Sheared, a move along y moves x as well, by half of it.
                let (composed, moved) = key(2 * device);
                composed_differ |= composed.to_bits() != first.to_bits();
                assert_eq!(
                    moved.map(|key| key.0),
                    settled.map(|key| key.0),
                    "sheared {sheared}: moved by {} pixels",
                    2 * device
                );
            }
            assert!(composed_differ, "sheared {sheared}: precondition");
        }
    }

    /// The key holds the fraction of the translation and the origin its
    /// whole pixels, so a whole-pixel move keeps the key and moves the
    /// origin, and a fractional one changes the key.
    #[test]
    fn a_raster_key_holds_the_fraction_and_the_origin_the_whole_pixels() {
        let split =
            |x: f64, y: f64| RasterKey::from_ctm(&at_rest(translated(x, y))).expect("in range");
        let mut scaled = translated(3.0, 4.0);
        scaled.m[0] = 2.0;
        let scaled_moved = {
            let mut ctm = translated(-6.0, 9.0);
            ctm.m[0] = 2.0;
            ctm
        };
        for (row, (key, _), (other, _), same) in [
            ("a whole move", split(1.0, 2.0), split(4.0, -3.0), true),
            (
                "a whole move of a fraction",
                split(-0.5, 2.25),
                split(2.5, 7.25),
                true,
            ),
            ("a signed zero", split(-0.0, 0.0), split(0.0, -0.0), true),
            (
                "a move across most of the range",
                split(-8_388_606.5, 0.75),
                split(8_388_606.5, 0.75),
                true,
            ),
            (
                "a fractional move",
                split(1.25, 2.0),
                split(1.5, 2.0),
                false,
            ),
            (
                "a whole move under a scale",
                RasterKey::from_ctm(&at_rest(scaled)).expect("in range"),
                RasterKey::from_ctm(&at_rest(scaled_moved)).expect("in range"),
                true,
            ),
            (
                "another scale",
                split(3.0, 4.0),
                RasterKey::from_ctm(&at_rest(scaled)).expect("in range"),
                false,
            ),
        ] {
            assert_eq!(key == other, same, "{row}");
        }
        let origin = |x, y| split(x, y).1.pixels();
        assert_eq!(origin(1.0, 2.0), (1, 2));
        assert_eq!(origin(-0.5, 2.25), (-1, 2));
        assert_eq!(origin(-0.0, 7.999), (0, 7));
        assert_eq!(origin(-8_388_606.5, 8_388_607.0), (-8_388_607, 8_388_607));
        // What a sum of rounded numbers leaves below a whole pixel is that pixel.
        for tiny in [
            -(2.0_f64.powi(-60)),
            -(2.0_f64.powi(-54)),
            -f64::MIN_POSITIVE,
        ] {
            assert_eq!(split(tiny, 0.0), split(0.0, 0.0), "{tiny}");
        }
    }

    /// The move between two origins is their difference in whole pixels,
    /// exact at the ends of the range, and none between equal ones; a rect
    /// moved by it lands where one recorded at the second origin does.
    #[test]
    fn a_move_between_origins_is_their_difference_in_whole_pixels() {
        use crate::record::instancing::RectInstance;
        use crate::record::pixel_shift::Shift;
        use flui_painting::styling::Color;
        let origin = |x, y| PixelOrigin::from_bounded(x, y);
        assert_eq!(origin(3.5, 4.0).shift_to(origin(3.25, 4.75)), None);
        let rect = |x: f64, y: f64| {
            RectInstance::rect(&fitted(Rect::from_xywh(x, y, 2.0, 2.0)), Color::RED).bounds
        };
        for (from, to) in [
            ((0.5, 0.0), (3.5, -2.0)),
            ((-8_388_607.0, 8_388_607.0), (8_388_607.0, -8_388_607.0)),
        ] {
            let by = origin(from.0, from.1)
                .shift_to(origin(to.0, to.1))
                .expect("the origins differ");
            let moved = RectInstance::rect(
                &fitted(Rect::from_xywh(from.0.floor(), from.1.floor(), 2.0, 2.0)),
                Color::RED,
            )
            .shifted(by);
            assert_eq!(
                moved.bounds,
                rect(to.0.floor(), to.1.floor()),
                "{from:?} to {to:?}"
            );
        }
    }

    /// The ambient key holds the target's size, whether its text has stripes
    /// (ADR-0528 §2), and nothing else: the splice applies the entry's scissor and clip (ADR-0306 §2), and a layer's
    /// composite its opacity.
    #[test]
    fn an_ambient_key_holds_the_target_size_and_its_stripes() {
        assert_eq!(
            AmbientKey::new((64, 64), false),
            AmbientKey::new((64, 64), false)
        );
        assert_ne!(
            AmbientKey::new((64, 64), false),
            AmbientKey::new((32, 64), false),
            "size"
        );
        assert_ne!(
            AmbientKey::new((64, 64), false),
            AmbientKey::new((64, 64), true),
            "stripes"
        );
    }

    /// The ledger a test's cache is charged to, and its draws.
    struct Draws(MemoryLedger);

    impl Draws {
        fn new() -> Self {
            Self(MemoryLedger::default())
        }

        /// Ends the draw and begins the next.
        fn next(&mut self, cache: &mut RecordingCache) {
            self.0.advance_tick();
            cache.begin_draw(self.0.tick());
        }

        /// Holds the ledger's one order to `budget` bytes.
        fn hold(&mut self, cache: &mut RecordingCache, budget: u64) {
            let _ = evict_to(&mut self.0, &mut [cache], budget);
        }
    }

    /// Over the ledger's budget the cache evicts the least recently
    /// rastered recordings first, and its counts report each eviction once
    /// with the bytes it holds.
    #[test]
    fn the_cache_evicts_the_least_recently_rastered_over_its_budget() {
        let mut draws = Draws::new();
        let mut cache = RecordingCache::new();
        let [a, b, c] = versions(3)[..] else {
            unreachable!("BUG: three versions were minted")
        };
        let (a, b, c) = (
            key(&cache, a, 0.0),
            key(&cache, b, 0.0),
            key(&cache, c, 0.0),
        );
        cache.insert(a, recording(1_000));
        cache.insert(b, recording(1_000));
        draws.next(&mut cache);
        assert!(cache.get(&a).is_some(), "a is rastered in the next frame");
        cache.insert(c, recording(1_000));
        assert_eq!(
            cache.take_counts(),
            (0, 3_000),
            "over budget until it settles"
        );
        draws.hold(&mut cache, 2_500);
        assert!(cache.get(&b).is_none(), "b was rastered least recently");
        assert!(cache.get(&a).is_some() && cache.get(&c).is_some());
        assert_eq!(cache.take_counts(), (1, 2_000));
        assert_eq!(
            cache.take_counts(),
            (0, 2_000),
            "an eviction is reported once"
        );
    }

    /// A chunk keeps two recordings: a third gives up its least recently
    /// rastered one.
    #[test]
    fn a_chunk_keeps_two_recordings() {
        let mut draws = Draws::new();
        let mut cache = RecordingCache::new();
        let content = versions(1)[0];
        let [first, second, third] = [0.0, 0.25, 0.5].map(|x| key(&cache, content, x));
        cache.insert(first, recording(1_000));
        cache.insert(second, recording(1_000));
        draws.next(&mut cache);
        assert!(cache.get(&first).is_some(), "first is rastered again");
        cache.insert(third, recording(1_000));
        assert!(
            cache.get(&second).is_none(),
            "second was rastered least recently"
        );
        assert!(cache.get(&first).is_some() && cache.get(&third).is_some());
        assert_eq!(cache.take_counts(), (1, 2_000));
    }

    /// A new epoch drops every recording and counts each, and a recording
    /// keyed by the old epoch is not kept.
    #[test]
    fn a_new_epoch_drops_every_recording() {
        let mut cache = RecordingCache::new();
        let [a, b] = versions(2)[..] else {
            unreachable!("BUG: two versions were minted")
        };
        let (a, b) = (key(&cache, a, 0.0), key(&cache, b, 0.0));
        cache.insert(a, recording(1_000));
        cache.insert(b, recording(1_000));
        cache.advance_epoch();
        assert_eq!(cache.take_counts(), (2, 0));
        cache.insert(a, recording(1_000));
        assert!(cache.get(&a).is_none(), "a stale epoch's recording");
        let fresh = key(&cache, a.content, 0.0);
        cache.insert(fresh, recording(1_000));
        assert!(cache.get(&fresh).is_some());
    }

    /// Selecting a source keeps the recordings of both; forgetting one's
    /// drops its own and keys its next by a new epoch.
    ///
    /// Red-check: key the recordings of both sources by one epoch, and the
    /// ordinary one answers for the plugin's content.
    /// ```diff
    /// src/record/cache.rs
    /// -        self.epochs[self.source as usize]
    /// +        self.epochs[0]
    /// ```
    #[test]
    fn each_font_source_keeps_its_recordings() {
        let mut cache = RecordingCache::new();
        let content = versions(1)[0];
        let ordinary = key(&cache, content, 0.0);
        cache.insert(ordinary, recording(1_000));
        cache.select_source(FontSource::Plugin, false);
        let plugin = key(&cache, content, 0.0);
        assert!(cache.get(&plugin).is_none(), "the other source's recording");
        cache.insert(plugin, recording(1_000));

        cache.select_source(FontSource::Ordinary, false);
        assert_eq!(key(&cache, content, 0.0), ordinary);
        assert!(cache.get(&ordinary).is_some());
        assert_eq!(cache.take_counts(), (0, 2_000));

        cache.select_source(FontSource::Plugin, true);
        assert_eq!(cache.take_counts(), (1, 1_000), "the plugin's went");
        assert_ne!(key(&cache, content, 0.0), plugin);
        cache.select_source(FontSource::Ordinary, false);
        assert!(cache.get(&ordinary).is_some());
    }

    /// The bytes each test recording charges the cache.
    const UNIT: usize = 1_000;

    /// Over its budget, a cache evicts its least recently rastered recording
    /// and touches the same few entries whatever it holds.
    #[test]
    fn an_eviction_looks_only_at_the_recordings_it_evicts() {
        let mut work = Vec::new();
        for kept in [1_000, 10_000] {
            let mut draws = Draws::new();
            let budget = (kept * UNIT) as u64;
            let mut cache = RecordingCache::new();
            let keys: Vec<RecordingKey> = versions(kept + 3)
                .into_iter()
                .map(|content| key(&cache, content, 0.0))
                .collect();
            for &key in &keys[..kept] {
                cache.insert(key, recording(UNIT));
                draws.hold(&mut cache, budget);
                draws.next(&mut cache);
            }
            assert_eq!(cache.take_counts(), (0, (kept * UNIT) as u64), "at {kept}");
            let frames: Vec<u64> = keys[kept..]
                .iter()
                .enumerate()
                .map(|(frame, &fresh)| {
                    let _ = cache.take_visits();
                    assert!(cache.get(&keys[kept - 1]).is_some());
                    cache.insert(fresh, recording(UNIT));
                    draws.hold(&mut cache, budget);
                    draws.next(&mut cache);
                    let visits = cache.take_visits();
                    assert_eq!(
                        (cache.take_counts(), cache.len()),
                        ((1, (kept * UNIT) as u64), kept),
                        "frame {frame} at {kept}"
                    );
                    assert!(
                        cache.get(&keys[frame]).is_none(),
                        "frame {frame} at {kept}: the least recently rastered left"
                    );
                    visits
                })
                .collect();
            assert!(cache.get(&keys[kept - 1]).is_some(), "rastered each frame");
            cache.check_indexes();
            work.push(frames);
        }
        assert_eq!(work[0], work[1], "the work is the same at both sizes");
        assert!(work[0].iter().all(|&visits| visits < 32), "{work:?}");
    }

    /// A lineage no target draws any more is named once: when the last
    /// target that drew it draws another or detaches, not while another
    /// target still draws it. Dropping it takes its recordings and leaves
    /// another lineage's.
    #[test]
    fn a_lineage_no_target_draws_drops_its_recordings() {
        let (old, new) = (SceneOwner::new(), SceneOwner::new());
        let (old_version, new_version) = (old.current(), new.current());
        let lineage = old_version.id().lineage();
        let mut drawn = super::DrawnLineages::new();
        for (row, target, scene, dead) in [
            ("a first draw", 1, Some(old_version), None),
            ("a second target", 2, Some(old_version), None),
            ("one target moves on", 1, Some(new_version), None),
            ("a detach that leaves none", 2, None, Some(lineage)),
            ("a detach of no lineage", 2, None, None),
        ] {
            assert_eq!(drawn.draws(target, scene), dead, "{row}");
        }

        let mut work = Vec::new();
        for others in [10, 1_000] {
            let mut cache = RecordingCache::new();
            let old_keys: Vec<RecordingKey> = versions(3)
                .into_iter()
                .map(|content| key(&cache, content, 0.0))
                .collect();
            let other_keys: Vec<RecordingKey> = versions(others)
                .into_iter()
                .map(|content| key(&cache, content, 0.0))
                .collect();
            for &key in other_keys.iter().chain(&old_keys) {
                cache.insert(key, recording(UNIT));
            }
            let _ = (cache.take_counts(), cache.take_visits());
            cache.drop_lineage(old_keys[0].content.lineage());
            work.push(cache.take_visits());
            assert_eq!(
                (cache.take_counts(), cache.len()),
                ((3, (others * UNIT) as u64), others)
            );
            cache.check_indexes();
            assert!(other_keys.iter().all(|key| cache.get(key).is_some()));
            assert!(old_keys.iter().all(|key| cache.get(key).is_none()));
            cache.drop_lineage(other_keys[0].content.lineage());
            assert_eq!((cache.take_counts(), cache.len()), ((others as u64, 0), 0));
        }
        assert_eq!(work[0], work[1], "a drop costs what it drops: {work:?}");
    }

    /// Whatever empties the cache lets go of the room of the recency list and
    /// of the indexes, so memory the budget no longer counts is not kept.
    #[test]
    fn a_cache_emptied_lets_its_room_go() {
        type Empty = fn(&mut RecordingCache, flui_layer::Lineage);
        let rows: [(&str, Empty, bool); 3] = [
            ("an epoch", |cache, _| cache.advance_epoch(), true),
            (
                "a lineage drop",
                |cache, lineage| {
                    cache.drop_lineage(lineage);
                },
                false,
            ),
            (
                "an eviction",
                |cache, _| {
                    let _ = cache.evict_oldest(
                        MemoryClass::Cache,
                        DrawTick::from_count(u64::MAX),
                        u64::MAX,
                    );
                },
                false,
            ),
        ];
        for (row, empty, candidates_go) in rows {
            let mut cache = RecordingCache::new();
            let keys: Vec<RecordingKey> = versions(100)
                .into_iter()
                .map(|content| key(&cache, content, 0.0))
                .collect();
            for &key in &keys {
                let _ = cache.admission(key);
                cache.insert(key, recording(UNIT));
            }
            assert!(
                cache.capacity().iter().all(|&room| room > 0),
                "{row}: filled {:?}",
                cache.capacity()
            );
            empty(&mut cache, keys[0].content.lineage());
            let room = cache.capacity();
            assert_eq!((cache.len(), &room[..3]), (0, &[0; 3][..]), "{row}");
            assert_eq!(
                room[3..].iter().all(|&room| room == 0),
                candidates_go,
                "{row}: the candidates' room {room:?}"
            );
        }
    }

    /// Within one scene owner, admitting a repainted chunk evicts its replaced
    /// content version, removing a chunk slot evicts it on sync, and retiring
    /// a scene node evicts all of its recordings while leaving sibling nodes
    /// untouched.
    #[test]
    fn repainted_chunks_removed_slots_and_retired_nodes_evict_within_one_lineage() {
        let surface = SurfaceKey::new((64, 64), SurfaceGeneration::ZERO);
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        let (kept_node, gone_node): (SceneNodeId, SceneNodeId);
        let (cv_kept, cv_gone_a0, cv_gone_b0, kept_content, gone_content);
        {
            let mut writer = owner.writer();
            kept_node = writer.mint_node();
            gone_node = writer.mint_node();
            cv_kept = writer.next_content_version().expect("version");
            cv_gone_a0 = writer.next_content_version().expect("version");
            cv_gone_b0 = writer.next_content_version().expect("version");

            let mut kept_builder = BoundaryContent::builder();
            kept_builder.chunk(Arc::new(Chunk::new(
                RenderId::new(10),
                0,
                cv_kept,
                DisplayList::new(),
            )));
            kept_content = Arc::new(kept_builder.finish());

            let mut gone_builder = BoundaryContent::builder();
            gone_builder.chunk(Arc::new(Chunk::new(
                RenderId::new(20),
                0,
                cv_gone_a0,
                DisplayList::new(),
            )));
            gone_builder.chunk(Arc::new(Chunk::new(
                RenderId::new(21),
                0,
                cv_gone_b0,
                DisplayList::new(),
            )));
            gone_content = Arc::new(gone_builder.finish());

            let mut root_builder = BoundaryContent::builder();
            root_builder.slot(kept_node);
            root_builder.slot(gone_node);
            writer.push(SceneOp::Publish {
                node: kept_node,
                content: Arc::clone(&kept_content),
            });
            writer.push(SceneOp::Publish {
                node: gone_node,
                content: Arc::clone(&gone_content),
            });
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(root_builder.finish()),
            });
        }
        let _ = owner.apply(surface).expect("initial scene applies");

        let mut cache = RecordingCache::new();
        let k_kept = key(&cache, cv_kept, 0.0);
        let k_a0 = key(&cache, cv_gone_a0, 0.0);
        let k_b0 = key(&cache, cv_gone_b0, 0.0);
        cache.insert_at(
            k_kept,
            Some(ChunkOrigin {
                slot: ChunkSlot {
                    node: kept_node,
                    owner: RenderId::new(10),
                    ordinal: 0,
                },
                content: &kept_content,
            }),
            recording(UNIT),
        );
        cache.insert_at(
            k_a0,
            Some(ChunkOrigin {
                slot: ChunkSlot {
                    node: gone_node,
                    owner: RenderId::new(20),
                    ordinal: 0,
                },
                content: &gone_content,
            }),
            recording(UNIT),
        );
        cache.insert_at(
            k_b0,
            Some(ChunkOrigin {
                slot: ChunkSlot {
                    node: gone_node,
                    owner: RenderId::new(21),
                    ordinal: 0,
                },
                content: &gone_content,
            }),
            recording(UNIT),
        );
        assert_eq!(cache.len(), 3);
        cache.check_indexes();

        // Repaint `gone_node`: chunk 20 repaints to `cv_gone_a1` and chunk 21
        // disappears from the boundary.
        let (cv_gone_a1, gone_content_1);
        {
            let mut writer = owner.writer();
            cv_gone_a1 = writer.next_content_version().expect("version");
            let mut builder = BoundaryContent::builder();
            builder.chunk(Arc::new(Chunk::new(
                RenderId::new(20),
                0,
                cv_gone_a1,
                DisplayList::new(),
            )));
            gone_content_1 = Arc::new(builder.finish());
            writer.push(SceneOp::Publish {
                node: gone_node,
                content: Arc::clone(&gone_content_1),
            });
        }
        let _ = owner.apply(surface).expect("repaint applies");

        // Syncing `gone_node` drops removed slot 21 (`cv_gone_b0`) and keeps
        // slot 20's old recording until `cv_gone_a1` is admitted.
        cache.sync_node(gone_node, &gone_content_1);
        assert!(cache.get(&k_b0).is_none(), "removed chunk slot evicted");
        assert!(cache.get(&k_a0).is_some(), "repainted slot waits for admit");
        assert_eq!(cache.len(), 2);

        // Admitting `cv_gone_a1` evicts `cv_gone_a0` immediately.
        let k_a1 = key(&cache, cv_gone_a1, 0.0);
        cache.insert_at(
            k_a1,
            Some(ChunkOrigin {
                slot: ChunkSlot {
                    node: gone_node,
                    owner: RenderId::new(20),
                    ordinal: 0,
                },
                content: &gone_content_1,
            }),
            recording(UNIT),
        );
        assert!(cache.get(&k_a0).is_none(), "replaced chunk version evicted");
        assert!(cache.get(&k_a1).is_some());
        assert!(cache.get(&k_kept).is_some());
        assert_eq!(cache.len(), 2);
        cache.check_indexes();

        // Unmount `gone_node` while `kept_node` stays attached.
        {
            let mut writer = owner.writer();
            let mut root_builder = BoundaryContent::builder();
            root_builder.slot(kept_node);
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(root_builder.finish()),
            });
            writer.push(SceneOp::Retire { node: gone_node });
        }
        let _ = owner.apply(surface).expect("unmount applies");

        cache.evict_retired_nodes(owner.current());
        assert!(cache.get(&k_a1).is_none(), "retired node evicted");
        assert!(cache.get(&k_kept).is_some(), "live sibling node preserved");
        assert_eq!(cache.len(), 1);
        cache.check_indexes();
    }

    /// A node republished with a new content after its old content was
    /// freed is checked against the new one, which evicts the slot it lacks,
    /// and the next insert at a repainted slot evicts the version it
    /// replaced. The new content is placed at the freed content's address
    /// when the allocator hands that block out again, so the cache cannot
    /// tell the two apart by address alone.
    #[test]
    fn a_node_republished_after_its_old_content_was_freed_evicts_what_it_replaced() {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let node = writer.mint_node();
        let [a0, b0, a1] =
            [(); 3].map(|()| writer.next_content_version().expect("a content version"));
        let content = |chunks: &[(usize, ContentVersion)]| {
            let mut builder = BoundaryContent::builder();
            for &(owner, version) in chunks {
                builder.chunk(Arc::new(Chunk::new(
                    RenderId::new(owner),
                    0,
                    version,
                    DisplayList::new(),
                )));
            }
            builder.finish()
        };
        let slot = |owner| ChunkSlot {
            node,
            owner: RenderId::new(owner),
            ordinal: 0,
        };

        let mut cache = RecordingCache::new();
        let [k_a0, k_b0, k_a1] = [a0, b0, a1].map(|version| key(&cache, version, 0.0));
        let old = Arc::new(content(&[(20, a0), (21, b0)]));
        for (key, owner) in [(k_a0, 20), (k_b0, 21)] {
            cache.insert_at(
                key,
                Some(ChunkOrigin {
                    slot: slot(owner),
                    content: &old,
                }),
                recording(UNIT),
            );
        }
        cache.sync_node(node, &old);

        // Built while the old content lives, so that each allocation after
        // it is freed is a content's own block.
        let mut unplaced: Vec<BoundaryContent> = (0..1_024).map(|_| content(&[(20, a1)])).collect();
        let freed = Arc::as_ptr(&old);
        drop(old);
        #[expect(
            clippy::collection_is_never_read,
            reason = "a candidate held here keeps its block, so the next one takes another"
        )]
        let mut placed = Vec::with_capacity(unplaced.len());
        let republished = loop {
            let candidate = Arc::new(unplaced.pop().expect("BUG: a candidate is left"));
            if std::ptr::eq(Arc::as_ptr(&candidate), freed) || unplaced.is_empty() {
                break candidate;
            }
            placed.push(candidate);
        };

        cache.sync_node(node, &republished);
        assert!(cache.get(&k_b0).is_none(), "a removed slot is evicted");
        assert!(
            cache.get(&k_a0).is_some(),
            "a repainted slot waits for admission"
        );
        cache.insert_at(
            k_a1,
            Some(ChunkOrigin {
                slot: slot(20),
                content: &republished,
            }),
            recording(UNIT),
        );
        assert!(
            cache.get(&k_a0).is_none(),
            "the replaced version is evicted"
        );
        assert!(cache.get(&k_a1).is_some());
        assert_eq!(cache.len(), 1);
        cache.check_indexes();
    }

    /// Every node retired since the cache last looked loses its recordings,
    /// one retired by the last patch or an earlier one, and however many
    /// nodes retired beside it.
    #[test]
    fn retirements_since_the_last_check_evict_every_retired_node() {
        const LEAVES: usize = 600;
        let surface = SurfaceKey::new((64, 64), SurfaceGeneration::ZERO);
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        let (nodes, leaves, versions, contents) = {
            let mut writer = owner.writer();
            let nodes: [SceneNodeId; 3] = std::array::from_fn(|_| writer.mint_node());
            let leaves: Vec<SceneNodeId> = (0..LEAVES).map(|_| writer.mint_node()).collect();
            let versions: [ContentVersion; 3] =
                std::array::from_fn(|_| writer.next_content_version().expect("version"));
            let contents: [Arc<BoundaryContent>; 3] = std::array::from_fn(|index| {
                let mut builder = BoundaryContent::builder();
                builder.chunk(Arc::new(Chunk::new(
                    RenderId::new(10 + index),
                    0,
                    versions[index],
                    DisplayList::new(),
                )));
                Arc::new(builder.finish())
            });
            for (node, content) in nodes.iter().zip(&contents) {
                writer.push(SceneOp::Publish {
                    node: *node,
                    content: Arc::clone(content),
                });
            }
            for leaf in &leaves {
                writer.push(SceneOp::Publish {
                    node: *leaf,
                    content: Arc::new(BoundaryContent::default()),
                });
            }
            let mut root_builder = BoundaryContent::builder();
            for child in nodes.iter().chain(&leaves) {
                root_builder.slot(*child);
            }
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(root_builder.finish()),
            });
            (nodes, leaves, versions, contents)
        };
        let _ = owner.apply(surface).expect("the first version applies");
        let all: Vec<SceneNodeId> = nodes.iter().chain(&leaves).copied().collect();
        // Publishes the root over `children` and retires `retired`, in order.
        let patch = |owner: &mut SceneOwner, children: &[SceneNodeId], retired: &[SceneNodeId]| {
            let mut writer = owner.writer();
            let mut root_builder = BoundaryContent::builder();
            for child in children {
                root_builder.slot(*child);
            }
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(root_builder.finish()),
            });
            for node in retired {
                writer.push(SceneOp::Retire { node: *node });
            }
            let _ = owner.apply(surface).expect("the patch applies");
        };

        let mut cache = RecordingCache::new();
        let keys: [RecordingKey; 3] = std::array::from_fn(|index| {
            let key = key(&cache, versions[index], 0.0);
            cache.insert_at(
                key,
                Some(ChunkOrigin {
                    slot: ChunkSlot {
                        node: nodes[index],
                        owner: RenderId::new(10 + index),
                        ordinal: 0,
                    },
                    content: &contents[index],
                }),
                recording(UNIT),
            );
            key
        });
        cache.evict_retired_nodes(owner.current());
        assert_eq!(cache.len(), 3, "nothing retired yet");

        // Two patches before the next look: the earlier one's node is not the
        // last retired.
        let live: Vec<SceneNodeId> = all
            .iter()
            .copied()
            .filter(|node| *node != nodes[1] && *node != leaves[0])
            .collect();
        let without_early: Vec<SceneNodeId> = all
            .iter()
            .copied()
            .filter(|node| *node != nodes[1])
            .collect();
        patch(&mut owner, &without_early, &[nodes[1]]);
        patch(&mut owner, &live, &[leaves[0]]);
        cache.evict_retired_nodes(owner.current());
        assert!(
            cache.get(&keys[1]).is_none(),
            "a node an earlier patch retired"
        );
        assert!(cache.get(&keys[0]).is_some() && cache.get(&keys[2]).is_some());

        // A patch that retires nothing leaves the kept recordings alone.
        patch(&mut owner, &live, &[]);
        cache.evict_retired_nodes(owner.current());
        assert_eq!(cache.len(), 2, "no retirement, no eviction");

        // Hundreds of retirements in one patch, the recorded node first.
        let retired: Vec<SceneNodeId> = std::iter::once(nodes[2])
            .chain(leaves[1..].iter().copied())
            .collect();
        patch(&mut owner, &[nodes[0]], &retired);
        cache.evict_retired_nodes(owner.current());
        assert!(cache.get(&keys[2]).is_none(), "a node among many retired");
        assert!(
            cache.get(&keys[0]).is_some(),
            "the live node keeps its recording"
        );
        assert_eq!(cache.len(), 1);
        cache.check_indexes();
    }
}
