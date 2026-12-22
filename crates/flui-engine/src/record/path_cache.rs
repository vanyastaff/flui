//! GPU path cache for tessellated geometry.
//!
//! Caches pre-tessellated vertex positions and indices to avoid redundant
//! lyon tessellation of identical paths across frames. Color is applied at
//! draw time so a single cached entry can be reused even when paint color
//! changes: the key covers only what shapes the geometry. `PathCache` is
//! re-exported under the `testing` feature for the `render_throughput` bench
//! alone.
//!
//! # Keys
//!
//! An entry is keyed by the path itself, the paint's geometry parameters and
//! dash pattern, and the world scale's bucket (`TessellationKey`), compared
//! bit for bit on every hit. The 64-bit hash
//! only picks the bucket: two paths that hash alike are two entries, never
//! one path drawn with the other's triangles. Paths come from the
//! application and its content (an SVG), so the hash is std's SipHash under a
//! per-cache random seed.
//!
//! # Eviction
//!
//! The cache is a cache-class holder of the memory ledger (ADR-0461): its
//! geometry bytes are charged, the ledger's one order evicts the least
//! recently used entries, and an entry no draw used for 120 draws goes. An
//! insert at the entry count evicts the least recently used entry; bytes
//! refuse no insert.

use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use flui_foundation::MemoryHolderKind;
use flui_painting::paint::{
    DashPattern, Paint, PaintStyle, Path, PathCommand, StrokeCap, StrokeJoin,
};
use hashbrown::HashTable;

use crate::resources::generation::{Generation, GenerationMint};
use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
};

/// The draws an entry may go unused before the memory pass evicts it.
const EVICTION_THRESHOLD: u64 = 120;

/// Maximum recycled `(vertices, indices)` buffer pairs kept for reuse across
/// LRU evictions in dynamic-path workloads.
const MAX_RECYCLED_BUFFERS: usize = 64;

/// Maximum vertex buffer capacity retained in `recycled_buffers` so one-off
/// huge paths still release their heap allocation on eviction.
const MAX_RECYCLED_VERTICES: usize = 2048;

/// Maximum index buffer capacity retained in `recycled_buffers`.
const MAX_RECYCLED_INDICES: usize = 6144;

/// Minimum vertex count for a cached path mesh to live on the GPU once hit on
/// two consecutive draw ticks (ADR-0466 §3).
pub(crate) const RESIDENT_MESH_VERTICES: usize = 256;

/// The GPU half of a [`CachedPath`] whose vertex count reached
/// [`RESIDENT_MESH_VERTICES`] and was hit on two consecutive draw ticks
/// (ADR-0466 §1).
pub(crate) struct ResidentMesh {
    /// Untransformed local positions (`[f32; 2]` per vertex, 8 bytes).
    pub(crate) positions: wgpu::Buffer,
    /// Triangle indices (`u32`, 4 bytes each).
    pub(crate) indices: wgpu::Buffer,
    /// The local box of the positions, `[left, top, right, bottom]`.
    pub(crate) bounds: [f32; 4],
    /// Number of indices in [`Self::indices`].
    pub(crate) index_count: u32,
    /// Placement generation checked on splice and at replay (ADR-0461 §3).
    pub(crate) generation: Generation,
}

impl ResidentMesh {
    /// Bytes held on the GPU by the position and index buffers together.
    #[inline]
    pub(crate) fn bytes(&self) -> usize {
        usize::try_from(self.positions.size().saturating_add(self.indices.size()))
            .unwrap_or(usize::MAX)
    }
}

/// Outcome of looking up a solid-colour path in [`PathCache::get_for_solid`].
pub(crate) enum SolidPathHit<'a> {
    /// Draw baked into the segment's CPU vertex/index arenas.
    Baked(&'a [[f32; 2]], &'a [u32]),
    /// Draw as a 40-byte per-instance [`ResidentMeshDraw`] referencing `slot`
    /// at `generation`.
    ///
    /// [`ResidentMeshDraw`]: crate::record::command_ir::ResidentMeshDraw
    Resident { slot: u32, generation: Generation },
}

#[inline]
fn entry_bytes(vertices: &[[f32; 2]], indices: &[u32], dash: Option<&DashPattern>) -> usize {
    let dash_bytes = dash.map_or(0, |pattern| {
        pattern
            .intervals
            .len()
            .saturating_mul(std::mem::size_of::<f64>())
    });
    vertices
        .len()
        .saturating_mul(std::mem::size_of::<[f32; 2]>())
        .saturating_add(indices.len().saturating_mul(std::mem::size_of::<u32>()))
        .saturating_add(dash_bytes)
}

/// Cached tessellated path geometry.
///
/// Stores pre-tessellated vertex positions and triangle indices so that
/// identical paths do not need to be re-tessellated by lyon every frame.
///
/// `S` builds the bucket hasher; the default seeds SipHash at random.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
    )
)]
pub struct PathCache<S = RandomState> {
    /// Hash table mapping key hash to slot index in [`Self::slots`].
    entries: HashTable<u32>,
    /// Slot arena of live cached tessellations linked into an `O(1)` doubly
    /// linked recency queue (`lru_head` oldest .. `lru_tail` newest).
    slots: Vec<Option<CacheNode>>,
    free_slots: Vec<u32>,
    lru_head: Option<u32>,
    lru_tail: Option<u32>,
    /// Fast O(1) index from process-minted `(commands_ptr, fill_type, params)`
    /// to precomputed SipHash. Sound because every live `CachedPath` owns a
    /// clone of its `Path` (keeping the COW command buffer alive at that
    /// address until the entry is evicted).
    ptr_index: rustc_hash::FxHashMap<(usize, u8, GeometryParams), u64>,
    hasher: S,
    max_entries: usize,
    bytes: usize,
    /// The ledger's draw tick now being drawn.
    current_frame: u64,
    /// Monotonic generation mint for cached path placements (ADR-0461 §3).
    generations: GenerationMint,
    /// Slots marked `wanted` during recording whose GPU buffers have not been
    /// uploaded yet; drained by [`Self::prepare_resident_meshes`].
    pending_resident: Vec<u32>,
    /// GPU bytes of resident meshes dropped since the last ledger report,
    /// retired until in-flight submissions complete (ADR-0461 §1).
    dropped: DroppedBytes,
    /// Recycled `(vertices, indices)` allocations from evicted slots, reused by
    /// [`Self::insert_slices`] so steady-state dynamic paths avoid per-miss
    /// heap churn.
    recycled_buffers: Vec<(Vec<[f32; 2]>, Vec<u32>)>,
}

impl<S> std::fmt::Debug for PathCache<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PathCache")
            .field("len", &self.entries.len())
            .field("max_entries", &self.max_entries)
            .field("bytes", &self.bytes)
            .field("current_frame", &self.current_frame)
            .finish_non_exhaustive()
    }
}

/// What a tessellation depends on: a path, the paint parameters that shape
/// its triangles, and the world-scale bucket its curves are flattened for.
///
/// Made by [`PathCache::key`], which hashes it once for the lookup and the
/// insert that may follow.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
    )
)]
pub struct TessellationKey<'a> {
    path: &'a Path,
    params: GeometryParams,
    /// A stroke's dash pattern, compared bit for bit with an entry's.
    dash: Option<&'a DashPattern>,
    hash: u64,
}

impl std::fmt::Debug for TessellationKey<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TessellationKey")
            .field("hash", &self.hash)
            .finish_non_exhaustive()
    }
}

/// The paint parameters a tessellation's triangles depend on, with the scale
/// bucket. A fill's width and dash are left out, since its triangles do not
/// depend on them; its caps, joins and miter limit are kept, as comparing them
/// is cheaper than branching on the style.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GeometryParams {
    style: PaintStyle,
    /// The `f32` bits of the width lyon strokes at: a hairline's is one
    /// device pixel at the exact scale, not at its bucket.
    stroke_width_bits: u32,
    stroke_cap: StrokeCap,
    stroke_join: StrokeJoin,
    /// The stroke miter limit's `f32` bits, the precision the tessellator reads.
    stroke_miter_limit_bits: u32,
    /// A stroke's dash pattern hashed by the cache's hasher: it picks the
    /// bucket, and the pattern itself is compared on a hit.
    dash: Option<u64>,
    scale_bucket: i32,
}

struct CacheNode {
    entry: CachedPath,
    prev: Option<u32>,
    next: Option<u32>,
}

enum InsertAction {
    Reject,
    ReplaceInPlace(u32, usize),
    InsertFresh,
}

/// A single cached tessellation result and the key it answers.
struct CachedPath {
    /// A clone of the drawn path: it shares the drawn path's curves, so the
    /// entry copies no geometry.
    path: Path,
    params: GeometryParams,
    /// The dash pattern the stroke was cut with.
    dash: Option<DashPattern>,
    hash: u64,
    /// Position-only vertex data (color applied at draw time).
    vertices: Vec<[f32; 2]>,
    /// Triangle indices into `vertices`.
    indices: Vec<u32>,
    /// Frame number when this entry was last accessed.
    last_used_frame: u64,
    /// Placement generation minted on insert or in-place replacement; `None`
    /// only if the mint is exhausted.
    generation: Option<Generation>,
    /// Draw tick of the last solid-path recording hit (or initial insert),
    /// used to detect two consecutive ticks (ADR-0466 §1).
    last_hit_tick: Option<u64>,
    /// Count of consecutive draw ticks on which this entry was recorded.
    consecutive_hits: u8,
    /// Whether recording promoted this entry to live on the GPU.
    wanted: bool,
    /// GPU-resident position and index buffers once prepared (ADR-0466 §1).
    gpu: Option<ResidentMesh>,
}

impl CachedPath {
    #[inline]
    fn gpu_bytes(&self) -> usize {
        self.gpu.as_ref().map_or(0, ResidentMesh::bytes)
    }

    fn answers(&self, key: &TessellationKey<'_>) -> bool {
        self.hash == key.hash
            && self.params == key.params
            && same_dash(self.dash.as_ref(), key.dash)
            && same_geometry(&self.path, key.path)
    }
}

impl PathCache {
    /// Create a new path cache of at most `max_entries` entries; its bytes
    /// are bounded by the engine's memory ledger, not by the cache.
    ///
    /// A reasonable default for most UIs is 4096.
    #[must_use]
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    pub fn new(max_entries: usize) -> Self {
        Self::with_hasher(max_entries, RandomState::new())
    }
}

impl<S: BuildHasher> PathCache<S> {
    /// Create a cache of at most `max_entries` whose buckets hash with
    /// `hasher`.
    #[must_use]
    pub(crate) fn with_hasher(max_entries: usize, hasher: S) -> Self {
        let initial = max_entries.min(512);
        Self {
            entries: HashTable::with_capacity(initial),
            slots: Vec::with_capacity(initial),
            free_slots: Vec::new(),
            lru_head: None,
            lru_tail: None,
            ptr_index: rustc_hash::FxHashMap::default(),
            hasher,
            max_entries,
            bytes: 0,
            current_frame: 0,
            generations: GenerationMint::default(),
            pending_resident: Vec::new(),
            dropped: DroppedBytes::default(),
            recycled_buffers: Vec::new(),
        }
    }

    /// Total geometry bytes currently cached.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Number of cached tessellation entries currently held.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The key of `path` drawn with `paint` at world scale `max_scale`.
    ///
    /// The style, a stroke's width, caps, joins and dash pattern shape the
    /// triangles, and so does the scale: cached local geometry carries the
    /// chord density tuned for the scale it was flattened at, so an entry made
    /// at scale 1 is never reused at scale 8, where it would facet, and a
    /// hairline is one device pixel wide at the scale it was stroked at.
    #[must_use]
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    pub fn key<'a>(&self, path: &'a Path, paint: &'a Paint, max_scale: f32) -> TessellationKey<'a> {
        let scale = crate::record::tessellator::clamp_tessellation_scale(max_scale);
        let stroke = paint.style != PaintStyle::Fill;
        let dash = paint.dash_pattern.as_ref().filter(|_| stroke);
        let params = GeometryParams {
            style: paint.style,
            stroke_width_bits: if stroke {
                crate::record::tessellator::stroke_line_width(paint.stroke_width, scale).to_bits()
            } else {
                0
            },
            stroke_cap: paint.stroke_cap,
            stroke_join: paint.stroke_join,
            stroke_miter_limit_bits: (paint.stroke_miter_limit as f32).to_bits(),
            dash: dash.map(|pattern| {
                let mut hasher = self.hasher.build_hasher();
                hash_dash(pattern, &mut hasher);
                hasher.finish()
            }),
            scale_bucket: quantize_scale(scale),
        };
        if let Some(ptr) = path.commands_ptr()
            && let Some(&hash) = self.ptr_index.get(&(ptr, path.fill_type() as u8, params))
        {
            return TessellationKey {
                path,
                params,
                dash,
                hash,
            };
        }
        let mut hasher = self.hasher.build_hasher();
        params.hash(&mut hasher);
        path.fill_type().hash(&mut hasher);
        for command in path.commands() {
            hash_command(command, &mut hasher);
        }
        TessellationKey {
            path,
            params,
            dash,
            hash: hasher.finish(),
        }
    }

    /// Look up cached tessellation data for `key`.
    ///
    /// Returns `Some((positions, indices))` on a cache hit and updates the
    /// last-used frame counter. Returns `None` on a cache miss.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    pub fn get(&mut self, key: &TessellationKey<'_>) -> Option<(&[[f32; 2]], &[u32])> {
        let slot = *self.entries.find(key.hash, |&slot| {
            self.slots
                .get(slot as usize)
                .and_then(Option::as_ref)
                .is_some_and(|node| node.entry.answers(key))
        })?;
        self.touch_slot(slot);
        let node = self.slots.get(slot as usize)?.as_ref()?;
        Some((&node.entry.vertices, &node.entry.indices))
    }

    /// Look up cached tessellation data for a solid-colour path draw,
    /// promoting the entry to a GPU-resident mesh when it reaches
    /// [`RESIDENT_MESH_VERTICES`] and is hit on two consecutive draw ticks
    /// (ADR-0466 §1).
    pub(crate) fn get_for_solid(&mut self, key: &TessellationKey<'_>) -> Option<SolidPathHit<'_>> {
        let slot = *self.entries.find(key.hash, |&slot| {
            self.slots
                .get(slot as usize)
                .and_then(Option::as_ref)
                .is_some_and(|node| node.entry.answers(key))
        })?;
        self.touch_slot(slot);
        let now = self.current_frame;
        let promote = {
            let node = self.slots.get_mut(slot as usize)?.as_mut()?;
            let entry = &mut node.entry;
            match entry.last_hit_tick {
                Some(prev) if prev == now => {}
                Some(prev) if prev.checked_add(1) == Some(now) => {
                    entry.consecutive_hits = entry.consecutive_hits.saturating_add(1);
                    entry.last_hit_tick = Some(now);
                }
                _ => {
                    entry.consecutive_hits = 1;
                    entry.last_hit_tick = Some(now);
                }
            }
            if !entry.wanted
                && entry.generation.is_some()
                && entry.vertices.len() >= RESIDENT_MESH_VERTICES
                && !entry.indices.is_empty()
                && entry.consecutive_hits >= 2
            {
                entry.wanted = true;
                true
            } else {
                false
            }
        };
        if promote {
            self.pending_resident.push(slot);
        }
        let node = self.slots.get(slot as usize)?.as_ref()?;
        if node.entry.wanted
            && let Some(generation) = node.entry.generation
        {
            return Some(SolidPathHit::Resident { slot, generation });
        }
        Some(SolidPathHit::Baked(
            &node.entry.vertices,
            &node.entry.indices,
        ))
    }

    /// Creates and uploads GPU position and index buffers for every entry
    /// promoted during recording whose buffers are not yet resident, returning
    /// the bytes written (ADR-0466 §1, §3).
    ///
    /// If the ledger's hard limit refuses an entry's GPU bytes, that entry
    /// keeps `gpu: None` and replay falls back to its CPU vertices.
    pub(crate) fn prepare_resident_meshes(
        &mut self,
        device: &wgpu::Device,
        ledger: &mut MemoryLedger,
    ) -> u64 {
        use wgpu::util::DeviceExt as _;
        if self.pending_resident.is_empty() {
            return 0;
        }
        let mut uploaded = 0_u64;
        for slot in self.pending_resident.drain(..) {
            let Some(Some(node)) = self.slots.get_mut(slot as usize) else {
                continue;
            };
            let entry = &mut node.entry;
            if !entry.wanted || entry.gpu.is_some() {
                continue;
            }
            let Some(generation) = entry.generation else {
                continue;
            };
            if entry.vertices.is_empty() || entry.indices.is_empty() {
                continue;
            }
            let Ok(index_count) = u32::try_from(entry.indices.len()) else {
                continue;
            };
            let bounds = entry.vertices.iter().fold(
                [
                    f32::INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                ],
                |[left, top, right, bottom], &[x, y]| {
                    [left.min(x), top.min(y), right.max(x), bottom.max(y)]
                },
            );
            let pos_bytes: &[u8] = bytemuck::cast_slice(&entry.vertices);
            let idx_bytes: &[u8] = bytemuck::cast_slice(&entry.indices);
            let gpu_bytes = pos_bytes.len().saturating_add(idx_bytes.len());
            if ledger
                .admit("resident path mesh bytes", gpu_bytes as u64)
                .is_err()
            {
                // Reset `wanted` so the current frame falls back to baked CPU
                // vertices and a later consecutive hit retries promotion once
                // memory pressure clears.
                entry.wanted = false;
                continue;
            }
            let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Resident Path Positions"),
                contents: pos_bytes,
                usage: wgpu::BufferUsages::VERTEX,
            });
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Resident Path Indices"),
                contents: idx_bytes,
                usage: wgpu::BufferUsages::INDEX,
            });
            let mesh = ResidentMesh {
                positions,
                indices,
                bounds,
                index_count,
                generation,
            };
            let actual_bytes = mesh.bytes();
            entry.gpu = Some(mesh);
            self.bytes = self.bytes.saturating_add(actual_bytes);
            uploaded = uploaded.saturating_add(gpu_bytes as u64);
        }
        uploaded
    }

    /// Returns the GPU-resident mesh for `(slot, generation)` if the slot still
    /// holds that generation and its GPU buffers are prepared.
    pub(crate) fn resident_mesh(&self, slot: u32, generation: Generation) -> Option<&ResidentMesh> {
        let node = self.slots.get(slot as usize)?.as_ref()?;
        let mesh = node.entry.gpu.as_ref()?;
        (mesh.generation == generation).then_some(mesh)
    }

    /// Returns the CPU positions and indices for `(slot, generation)` when the
    /// slot still holds that generation, used as the baked fallback when GPU
    /// buffers are absent at flush time (ADR-0466).
    pub(crate) fn cpu_mesh(
        &self,
        slot: u32,
        generation: Generation,
    ) -> Option<(&[[f32; 2]], &[u32])> {
        let node = self.slots.get(slot as usize)?.as_ref()?;
        (node.entry.generation == Some(generation))
            .then_some((&node.entry.vertices, &node.entry.indices))
    }

    /// Checks that every `(slot, generation)` named by a cached chunk recording
    /// is still live in this cache (ADR-0461 §3, ADR-0466 §2). When all match,
    /// marks each used at the current draw tick and returns `true`; otherwise
    /// returns `false` so the caller re-records the chunk.
    pub(crate) fn retain(&mut self, refs: impl Iterator<Item = (u32, Generation)> + Clone) -> bool {
        let all_live = refs.clone().all(|(slot, generation)| {
            self.slots
                .get(slot as usize)
                .and_then(Option::as_ref)
                .is_some_and(|node| node.entry.wanted && node.entry.generation == Some(generation))
        });
        if !all_live {
            return false;
        }
        for (slot, _) in refs {
            self.touch_slot(slot);
        }
        true
    }

    /// Drops the GPU half of every resident entry while keeping the CPU
    /// geometry intact, so tests can exercise the baked fallback path at flush.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn drop_gpu_meshes_for_test(&mut self) {
        self.pending_resident.clear();
        for node in self.slots.iter_mut().flatten() {
            if let Some(mesh) = node.entry.gpu.take() {
                let bytes = mesh.bytes();
                self.bytes = self.bytes.saturating_sub(bytes);
                self.dropped.add(MemoryClass::Cache, bytes as u64);
            }
        }
    }

    /// Count of entries that currently hold a GPU-resident mesh.
    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn resident_count(&self) -> usize {
        self.slots
            .iter()
            .flatten()
            .filter(|node| node.entry.gpu.is_some())
            .count()
    }

    fn link_tail(&mut self, slot: u32) {
        let prev = self.lru_tail;
        if let Some(tail) = prev {
            if let Some(Some(tail_node)) = self.slots.get_mut(tail as usize) {
                tail_node.next = Some(slot);
            }
        } else {
            self.lru_head = Some(slot);
        }
        if let Some(Some(node)) = self.slots.get_mut(slot as usize) {
            node.prev = prev;
            node.next = None;
        }
        self.lru_tail = Some(slot);
    }

    fn unlink_slot(&mut self, slot: u32) {
        let Some(Some(node)) = self.slots.get_mut(slot as usize) else {
            return;
        };
        let (prev, next) = (node.prev, node.next);
        node.prev = None;
        node.next = None;
        if let Some(p) = prev {
            if let Some(Some(prev_node)) = self.slots.get_mut(p as usize) {
                prev_node.next = next;
            }
        } else {
            self.lru_head = next;
        }
        if let Some(n) = next {
            if let Some(Some(next_node)) = self.slots.get_mut(n as usize) {
                next_node.prev = prev;
            }
        } else {
            self.lru_tail = prev;
        }
    }

    fn touch_slot(&mut self, slot: u32) {
        let frame = self.current_frame;
        if let Some(Some(node)) = self.slots.get_mut(slot as usize) {
            node.entry.last_used_frame = frame;
        }
        if self.lru_tail != Some(slot) {
            self.unlink_slot(slot);
            self.link_tail(slot);
        }
    }

    fn retire_slot(&mut self, slot: u32, recycle: bool) {
        self.unlink_slot(slot);
        let Some(removed_node) = self.slots.get_mut(slot as usize).and_then(Option::take) else {
            return;
        };
        let mut removed = removed_node.entry;
        self.free_slots.push(slot);
        let gpu_bytes = removed.gpu_bytes();
        self.bytes = self.bytes.saturating_sub(
            entry_bytes(&removed.vertices, &removed.indices, removed.dash.as_ref())
                .saturating_add(gpu_bytes),
        );
        if gpu_bytes > 0 {
            self.dropped.add(MemoryClass::Cache, gpu_bytes as u64);
        }
        if let Some(ptr) = removed.path.commands_ptr() {
            self.ptr_index
                .remove(&(ptr, removed.path.fill_type() as u8, removed.params));
        }
        if recycle
            && self.recycled_buffers.len() < MAX_RECYCLED_BUFFERS
            && removed.vertices.capacity() > 0
            && removed.vertices.capacity() <= MAX_RECYCLED_VERTICES
            && removed.indices.capacity() > 0
            && removed.indices.capacity() <= MAX_RECYCLED_INDICES
        {
            removed.vertices.clear();
            removed.indices.clear();
            self.recycled_buffers
                .push((removed.vertices, removed.indices));
        }
    }

    /// Insert tessellated geometry for `key`, replacing an entry it already has.
    ///
    /// If the cache is at capacity the least recently used entry is evicted
    /// to make room.
    #[cfg(any(test, feature = "testing"))]
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, while unit tests call it without `testing`"
        )
    )]
    pub fn insert(
        &mut self,
        key: &TessellationKey<'_>,
        vertices: Vec<[f32; 2]>,
        indices: Vec<u32>,
    ) {
        let incoming_bytes = entry_bytes(&vertices, &indices, key.dash);
        match self.prepare_insert(key, incoming_bytes) {
            InsertAction::Reject => {}
            InsertAction::ReplaceInPlace(slot, new_bytes) => {
                let next_gen = self.generations.next().ok();
                let now = self.current_frame;
                if let Some(Some(node)) = self.slots.get_mut(slot as usize) {
                    if let Some(mesh) = node.entry.gpu.take() {
                        self.dropped.add(MemoryClass::Cache, mesh.bytes() as u64);
                    }
                    node.entry.vertices = vertices;
                    node.entry.indices = indices;
                    node.entry.generation = next_gen;
                    node.entry.last_hit_tick = Some(now);
                    node.entry.consecutive_hits = 1;
                    node.entry.wanted = false;
                }
                self.bytes = new_bytes;
                self.touch_slot(slot);
            }
            InsertAction::InsertFresh => {
                self.insert_fresh(key, incoming_bytes, vertices, indices);
            }
        }
    }

    /// Insert borrowed tessellated slices for `key`, checking admission bounds
    /// before allocating any owned geometry buffers.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    pub fn insert_slices(
        &mut self,
        key: &TessellationKey<'_>,
        vertices: &[[f32; 2]],
        indices: &[u32],
    ) {
        let incoming_bytes = entry_bytes(vertices, indices, key.dash);
        match self.prepare_insert(key, incoming_bytes) {
            InsertAction::Reject => {}
            InsertAction::ReplaceInPlace(slot, new_bytes) => {
                let next_gen = self.generations.next().ok();
                let now = self.current_frame;
                if let Some(Some(node)) = self.slots.get_mut(slot as usize) {
                    if let Some(mesh) = node.entry.gpu.take() {
                        self.dropped.add(MemoryClass::Cache, mesh.bytes() as u64);
                    }
                    node.entry.vertices.clear();
                    node.entry.vertices.extend_from_slice(vertices);
                    node.entry.indices.clear();
                    node.entry.indices.extend_from_slice(indices);
                    node.entry.generation = next_gen;
                    node.entry.last_hit_tick = Some(now);
                    node.entry.consecutive_hits = 1;
                    node.entry.wanted = false;
                }
                self.bytes = new_bytes;
                self.touch_slot(slot);
            }
            InsertAction::InsertFresh => {
                self.insert_fresh_slices(key, incoming_bytes, vertices, indices);
            }
        }
    }

    fn prepare_insert(&self, key: &TessellationKey<'_>, incoming_bytes: usize) -> InsertAction {
        if self.max_entries == 0 {
            return InsertAction::Reject;
        }
        let existing_slot = self
            .entries
            .find(key.hash, |&slot| {
                self.slots
                    .get(slot as usize)
                    .and_then(Option::as_ref)
                    .is_some_and(|node| node.entry.answers(key))
            })
            .copied();

        if let Some(slot) = existing_slot {
            let old_bytes = self
                .slots
                .get(slot as usize)
                .and_then(Option::as_ref)
                .map_or(0, |node| {
                    entry_bytes(
                        &node.entry.vertices,
                        &node.entry.indices,
                        node.entry.dash.as_ref(),
                    )
                    .saturating_add(node.entry.gpu_bytes())
                });
            let base_bytes = self.bytes.saturating_sub(old_bytes);
            return InsertAction::ReplaceInPlace(slot, base_bytes.saturating_add(incoming_bytes));
        }

        InsertAction::InsertFresh
    }

    fn insert_fresh_slices(
        &mut self,
        key: &TessellationKey<'_>,
        incoming_bytes: usize,
        vertices: &[[f32; 2]],
        indices: &[u32],
    ) {
        while !self.entries.is_empty() && self.entries.len() >= self.max_entries {
            if !self.evict_lru_for_insert() {
                return;
            }
        }
        let (mut vert_buf, mut idx_buf) = self.recycled_buffers.pop().unwrap_or_else(|| {
            (
                Vec::with_capacity(vertices.len()),
                Vec::with_capacity(indices.len()),
            )
        });
        vert_buf.clear();
        vert_buf.extend_from_slice(vertices);
        idx_buf.clear();
        idx_buf.extend_from_slice(indices);
        self.insert_fresh(key, incoming_bytes, vert_buf, idx_buf);
    }

    fn insert_fresh(
        &mut self,
        key: &TessellationKey<'_>,
        incoming_bytes: usize,
        vertices: Vec<[f32; 2]>,
        indices: Vec<u32>,
    ) {
        while !self.entries.is_empty() && self.entries.len() >= self.max_entries {
            if !self.evict_lru_for_insert() {
                // Every slot is pinned by a resident path drawn in the current
                // frame; leave them live and let the caller bake this path
                // directly into the segment.
                return;
            }
        }
        let free_slot = self.free_slots.pop();
        let next_slot = if let Some(free) = free_slot {
            free
        } else {
            let Ok(idx) = u32::try_from(self.slots.len()) else {
                return;
            };
            idx
        };
        let cloned_path = key.path.clone();
        if let Some(ptr) = cloned_path.commands_ptr() {
            self.ptr_index
                .insert((ptr, cloned_path.fill_type() as u8, key.params), key.hash);
        }
        self.bytes = self.bytes.saturating_add(incoming_bytes);
        let generation = self.generations.next().ok();
        let node = CacheNode {
            entry: CachedPath {
                path: cloned_path,
                params: key.params,
                dash: key.dash.map(|pattern| DashPattern {
                    intervals: pattern.intervals.as_slice().to_vec(),
                    phase: pattern.phase,
                }),
                hash: key.hash,
                vertices,
                indices,
                last_used_frame: self.current_frame,
                generation,
                last_hit_tick: Some(self.current_frame),
                consecutive_hits: 1,
                wanted: false,
                gpu: None,
            },
            prev: None,
            next: None,
        };
        if free_slot.is_some() {
            if let Some(cell) = self.slots.get_mut(next_slot as usize) {
                *cell = Some(node);
            }
        } else {
            self.slots.push(Some(node));
        }
        self.link_tail(next_slot);
        let slots = &self.slots;
        self.entries.insert_unique(key.hash, next_slot, |&s| {
            slots
                .get(s as usize)
                .and_then(Option::as_ref)
                .map_or(0, |n| n.entry.hash)
        });
    }

    /// The draw count the least recently used entry was last used at.
    fn oldest_used(&self) -> Option<u64> {
        let oldest = self.lru_head?;
        let Some(Some(node)) = self.slots.get(oldest as usize) else {
            return None;
        };
        Some(node.entry.last_used_frame)
    }

    /// Evicts entries last used before `before` from the head of the
    /// monotonically ordered recency queue until `need` bytes are gone, in
    /// `O(evicted)` time.
    fn evict_before(&mut self, before: u64, need: usize) -> usize {
        self.recycled_buffers.clear();
        self.recycled_buffers.shrink_to_fit();
        let held = self.bytes;
        while held - self.bytes < need
            && let Some(oldest) = self.oldest_used()
            && oldest < before
        {
            self.evict_least_recently_used();
        }
        if self.entries.is_empty() {
            self.release();
        }
        held - self.bytes
    }

    /// Evicts the least recently used entry that is not pinned by a resident
    /// draw in the current frame (`last_used_frame == current_frame && (wanted || gpu.is_some())`).
    /// Returns `false` if every live slot is pinned for the current frame.
    fn evict_lru_for_insert(&mut self) -> bool {
        let now = self.current_frame;
        let mut cursor = self.lru_head;
        let victim = loop {
            let Some(slot) = cursor else {
                return false;
            };
            let Some(Some(node)) = self.slots.get(slot as usize) else {
                return false;
            };
            let pinned = node.entry.last_used_frame == now
                && (node.entry.wanted || node.entry.gpu.is_some());
            if !pinned {
                break slot;
            }
            cursor = node.next;
        };
        let hash = self.slots[victim as usize]
            .as_ref()
            .map_or(0, |node| node.entry.hash);
        if let Ok(occupied) = self.entries.find_entry(hash, |&s| s == victim) {
            let _ = occupied.remove();
        }
        self.retire_slot(victim, true);
        true
    }

    /// Removes the oldest entry at the head of the intrusive recency queue in `O(1)`.
    fn evict_least_recently_used(&mut self) {
        let Some(oldest) = self.lru_head else {
            return;
        };
        let Some(Some(node)) = self.slots.get(oldest as usize) else {
            return;
        };
        let hash = node.entry.hash;
        if let Ok(occupied) = self.entries.find_entry(hash, |&s| s == oldest) {
            let _ = occupied.remove();
        }
        self.retire_slot(oldest, false);
    }

    /// Lets the room of an empty cache go.
    fn release(&mut self) {
        for node in self.slots.iter_mut().flatten() {
            if let Some(mesh) = node.entry.gpu.take() {
                self.dropped.add(MemoryClass::Cache, mesh.bytes() as u64);
            }
        }
        self.entries.clear();
        self.entries.shrink_to_fit(|_| 0);
        self.slots.clear();
        self.slots.shrink_to_fit();
        self.free_slots.clear();
        self.free_slots.shrink_to_fit();
        self.pending_resident.clear();
        self.pending_resident.shrink_to_fit();
        self.lru_head = None;
        self.lru_tail = None;
        self.ptr_index.clear();
        self.ptr_index.shrink_to_fit();
        self.recycled_buffers.clear();
        self.recycled_buffers.shrink_to_fit();
        self.bytes = 0;
    }
}

impl<S: BuildHasher> MemoryHolder for PathCache<S> {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.bytes as u64;
        report.held(MemoryHolderKind::Paths, MemoryClass::Cache, bytes);
        report.dropped(MemoryHolderKind::Paths, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.current_frame = now.count();
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        let oldest = DrawTick::from_count(self.oldest_used()?);
        (oldest < now).then_some(oldest)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        if class != MemoryClass::Cache {
            return Evicted::default();
        }
        let need = usize::try_from(need).unwrap_or(usize::MAX);
        let freed = self.evict_before(before.count(), need);
        Evicted {
            bytes: freed as u64,
        }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Cache).then_some(EVICTION_THRESHOLD)
    }
}

/// The bucket of a world scale, already clamped as the tessellator clamps it
/// (`clamp_tessellation_scale`), for cache keying.
///
/// Cached geometry stores the *local* (untransformed) tessellation, but the
/// chord density baked into it was chosen for the scale it was first
/// tessellated at (see the scale-aware tolerance in
/// `crate::record::tessellator::Tessellator`). Reusing a scale-1 tessellation at
/// scale 8 would show facets, so the scale is part of the key, bucketed so that
/// nearby scales share an entry through a smooth zoom.
///
/// The tolerance is relative to the scale, so the bucket is too: `log2` of the
/// scale in steps of 1/16, at most 4.4% apart within a bucket at any
/// magnification. An absolute bucket would put 0.005 and 0.0149, three times
/// apart, in one.
#[must_use]
fn quantize_scale(scale: f32) -> i32 {
    // Saturating: the clamped scale's `log2` lies within about ±127.
    (scale.log2() * SCALE_BUCKETS_PER_OCTAVE).round() as i32
}

/// The buckets [`quantize_scale`] cuts each doubling of the scale into.
const SCALE_BUCKETS_PER_OCTAVE: f32 = 16.0;

/// Hashes the bits of `pattern` as [`same_dash`] compares them.
fn hash_dash(pattern: &DashPattern, hasher: &mut impl Hasher) {
    pattern.phase.to_bits().hash(hasher);
    pattern.intervals.len().hash(hasher);
    for interval in &pattern.intervals {
        interval.to_bits().hash(hasher);
    }
}

/// Whether two strokes are dashed alike: neither is, or both patterns have the
/// same bits.
fn same_dash(cached: Option<&DashPattern>, drawn: Option<&DashPattern>) -> bool {
    match (cached, drawn) {
        (None, None) => true,
        (Some(cached), Some(drawn)) => {
            cached.phase.to_bits() == drawn.phase.to_bits()
                && cached.intervals.len() == drawn.intervals.len()
                && cached
                    .intervals
                    .iter()
                    .zip(&drawn.intervals)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
        }
        _ => false,
    }
}

/// Whether two paths have the same fill rule and the same commands, point
/// coordinates compared by their bits, as the hash reads them.
fn same_geometry(cached: &Path, drawn: &Path) -> bool {
    cached.fill_type() == drawn.fill_type()
        && (cached.shares_commands_with(drawn) || {
            let (mut cached, mut drawn) = (cached.commands(), drawn.commands());
            cached.len() == drawn.len()
                && cached
                    .by_ref()
                    .zip(drawn.by_ref())
                    .all(|(a, b)| command_bits(a) == command_bits(b))
        })
}

/// A command's variant and the bits of its points, unused slots zero.
fn command_bits(command: PathCommand) -> (u8, [u64; 6]) {
    let bits = |p: flui_foundation::geometry::Point<f64>| [p.x.to_bits(), p.y.to_bits()];
    match command {
        PathCommand::MoveTo(p) => {
            let [x, y] = bits(p);
            (0, [x, y, 0, 0, 0, 0])
        }
        PathCommand::LineTo(p) => {
            let [x, y] = bits(p);
            (1, [x, y, 0, 0, 0, 0])
        }
        PathCommand::QuadraticTo(c, p) => {
            let ([cx, cy], [x, y]) = (bits(c), bits(p));
            (2, [cx, cy, x, y, 0, 0])
        }
        PathCommand::CubicTo(c1, c2, p) => {
            let ([ax, ay], [bx, by], [x, y]) = (bits(c1), bits(c2), bits(p));
            (3, [ax, ay, bx, by, x, y])
        }
        PathCommand::Close => (4, [0; 6]),
    }
}

/// Hash a command as [`command_bits`] reads it, so equal keys hash alike.
fn hash_command(command: PathCommand, hasher: &mut impl Hasher) {
    let (variant, bits) = command_bits(command);
    variant.hash(hasher);
    let points = match variant {
        0 | 1 => 2,
        2 => 4,
        3 => 6,
        _ => 0,
    };
    bits[..points].hash(hasher);
}

#[cfg(test)]
mod tests {
    use std::hash::BuildHasherDefault;

    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::paint::{Paint, Path};

    use super::PathCache;
    use crate::resources::memory::{MemoryHolder, MemoryLedger, evict_aged, evict_to};

    /// A hasher under which every key lands in one bucket.
    #[derive(Default)]
    struct OneBucket;

    impl std::hash::Hasher for OneBucket {
        fn finish(&self) -> u64 {
            7
        }

        fn write(&mut self, _bytes: &[u8]) {}
    }

    fn triangle(apex: f64) -> Path {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(10.0, 0.0));
        path.line_to(Point::new(5.0, apex));
        path.close();
        path
    }

    #[test]
    fn paths_that_hash_alike_keep_their_own_geometry() {
        let mut cache = PathCache::with_hasher(8, BuildHasherDefault::<OneBucket>::default());
        let paint = Paint::default();
        let (low, high) = (triangle(5.0), triangle(9.0));

        let low_key = cache.key(&low, &paint, 1.0);
        cache.insert(
            &low_key,
            vec![[0.0, 0.0], [10.0, 0.0], [5.0, 5.0]],
            vec![0, 1, 2],
        );
        let high_key = cache.key(&high, &paint, 1.0);
        assert!(
            cache.get(&high_key).is_none(),
            "a path is answered with another path's triangles"
        );

        cache.insert(
            &high_key,
            vec![[0.0, 0.0], [10.0, 0.0], [5.0, 9.0]],
            vec![0, 1, 2],
        );
        let (low_vertices, _) = cache
            .get(&cache.key(&low, &paint, 1.0))
            .expect("low cached");
        assert_eq!(low_vertices[2], [5.0, 5.0]);
        let (high_vertices, _) = cache
            .get(&cache.key(&high, &paint, 1.0))
            .expect("high cached");
        assert_eq!(high_vertices[2], [5.0, 9.0]);
    }

    #[test]
    fn an_equal_path_built_apart_hits() {
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let mut drawn = Path::new();
        drawn.add_rect(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0));
        let key = cache.key(&drawn, &paint, 1.0);
        cache.insert(&key, vec![[0.0, 0.0]], vec![0]);

        let mut again = Path::new();
        again.add_rect(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0));
        assert!(cache.get(&cache.key(&again, &paint, 1.0)).is_some());
        assert!(cache.get(&cache.key(&again, &paint, 8.0)).is_none());
    }

    /// The scale bucket is relative: 0.005 and 0.0149, three times apart, are
    /// two keys, where `round(s * 100)` made them one, and scales within a
    /// sixteenth of an octave share an entry at any magnification.
    #[test]
    fn a_scale_bucket_is_relative_to_the_scale() {
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        let geometry = || (vec![[0.0_f32, 0.0]], vec![0_u32]);

        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &paint, 0.005), vertices, indices);
        assert!(
            cache.get(&cache.key(&path, &paint, 0.0149)).is_none(),
            "a path at scale 0.0149 reuses the flattening made at 0.005"
        );
        assert!(cache.get(&cache.key(&path, &paint, 0.0051)).is_some());

        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &paint, 300.0), vertices, indices);
        assert!(cache.get(&cache.key(&path, &paint, 303.0)).is_some());
        assert!(cache.get(&cache.key(&path, &paint, 340.0)).is_none());
    }

    /// A stroke's dash pattern and a hairline's exact scale shape its
    /// triangles and are in the key; a fill's dash pattern and width are not.
    #[test]
    fn a_stroke_key_holds_its_dash_pattern_and_its_hairline_width() {
        use flui_painting::paint::DashPattern;
        use flui_painting::styling::Color;

        let mut cache = PathCache::new(16);
        let path = triangle(5.0);
        let solid = Paint::stroke(Color::WHITE, 2.0);
        let dashed = |intervals: Vec<f64>, phase: f64| {
            let mut paint = solid.clone();
            paint.dash_pattern = Some(DashPattern::new(intervals, phase));
            paint
        };
        let geometry = || (vec![[0.0_f32, 0.0]], vec![0_u32]);

        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &solid, 1.0), vertices, indices);
        let four_two = dashed(vec![4.0, 2.0], 0.0);
        assert!(
            cache.get(&cache.key(&path, &four_two, 1.0)).is_none(),
            "a dashed stroke is answered with the solid stroke's triangles"
        );
        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &four_two, 1.0), vertices, indices);
        assert!(
            cache
                .get(&cache.key(&path, &dashed(vec![4.0, 2.0], 0.0), 1.0))
                .is_some()
        );
        for other in [dashed(vec![4.0, 3.0], 0.0), dashed(vec![4.0, 2.0], 1.0)] {
            assert!(
                cache.get(&cache.key(&path, &other, 1.0)).is_none(),
                "{:?} is answered with [4, 2]'s dashes",
                other.dash_pattern
            );
        }

        // A fill ignores its paint's dash pattern and width.
        let fill = Paint::fill(Color::WHITE);
        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &fill, 1.0), vertices, indices);
        let mut dashed_fill = fill.clone();
        dashed_fill.dash_pattern = Some(DashPattern::new(vec![4.0, 2.0], 0.0));
        dashed_fill.stroke_width = 7.0;
        assert!(cache.get(&cache.key(&path, &dashed_fill, 1.0)).is_some());

        // A hairline is a device pixel at its exact scale; a wide stroke shares
        // its bucket.
        let hairline = Paint::stroke(Color::WHITE, 0.0);
        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &hairline, 1.0), vertices, indices);
        assert!(cache.get(&cache.key(&path, &hairline, 1.0)).is_some());
        assert!(
            cache.get(&cache.key(&path, &hairline, 1.01)).is_none(),
            "a hairline stroked at scale 1 is reused at 1.01, a hundredth too wide"
        );
        assert!(cache.get(&cache.key(&path, &solid, 1.01)).is_some());
    }

    /// The ledger a test's cache is charged to, and its draws.
    struct Draws(MemoryLedger);

    impl Draws {
        fn new() -> Self {
            Self(MemoryLedger::default())
        }

        /// Ends the draw and begins the next.
        fn next(&mut self, cache: &mut PathCache) {
            self.0.advance_tick();
            cache.begin_draw(self.0.tick());
        }

        /// Runs the memory pass: the aged entries go, then the budget holds.
        fn pass(&mut self, cache: &mut PathCache, budget: u64) {
            let _ = evict_aged(&self.0, &mut [&mut *cache]);
            let _ = evict_to(&mut self.0, &mut [cache], budget);
        }
    }

    /// The ledger's one order evicts the least recently used entries down to
    /// the budget, and an entry larger than the budget is admitted: bytes
    /// refuse no insert.
    #[test]
    fn the_ledger_evicts_least_recently_used_and_no_insert_is_refused_by_bytes() {
        let mut draws = Draws::new();
        // Each entry below holds 4 vertices (32 bytes) + 6 indices (24 bytes) = 56 bytes.
        let mut cache = PathCache::new(64);
        let paint = Paint::default();
        let (p1, p2, p3) = (triangle(2.0), triangle(4.0), triangle(6.0));
        let verts = vec![[0.0, 0.0]; 4];
        let idxs = vec![0_u32; 6];

        let k1 = cache.key(&p1, &paint, 1.0);
        cache.insert(&k1, verts.clone(), idxs.clone());
        draws.next(&mut cache);
        let k2 = cache.key(&p2, &paint, 1.0);
        cache.insert(&k2, verts.clone(), idxs.clone());
        assert_eq!((cache.len(), cache.bytes()), (2, 112));

        // Touch p1 so p2 becomes least recently used.
        draws.next(&mut cache);
        assert!(cache.get(&cache.key(&p1, &paint, 1.0)).is_some());

        // Inserting p3 (56 bytes) goes over 120 bytes; the pass evicts p2.
        let k3 = cache.key(&p3, &paint, 1.0);
        cache.insert(&k3, verts, idxs);
        assert_eq!((cache.len(), cache.bytes()), (3, 168));
        draws.pass(&mut cache, 120);
        assert_eq!((cache.len(), cache.bytes()), (2, 112));
        assert_eq!(draws.0.measure(&mut [&mut cache]).cache, 112);
        assert!(cache.get(&cache.key(&p1, &paint, 1.0)).is_some());
        assert!(cache.get(&cache.key(&p2, &paint, 1.0)).is_none());
        assert!(cache.get(&cache.key(&p3, &paint, 1.0)).is_some());

        // A geometry larger than the budget is kept for the draw that made it.
        let huge = triangle(12.0);
        let kh = cache.key(&huge, &paint, 1.0);
        cache.insert(&kh, vec![[0.0, 0.0]; 32], vec![0_u32; 32]);
        draws.pass(&mut cache, 120);
        assert!(cache.get(&cache.key(&huge, &paint, 1.0)).is_some());
        draws.next(&mut cache);
        draws.pass(&mut cache, 0);
        assert!(cache.is_empty());
        assert_eq!(draws.0.measure(&mut [&mut cache]).cache, 0);
    }

    /// The cached byte count follows every way an entry changes: replaced in
    /// place, replaced by larger geometry, and dropped once idle.
    #[test]
    fn byte_count_follows_replacement_and_idle_retirement() {
        let mut draws = Draws::new();
        // `n` vertices (8 bytes each) and three indices (12 bytes).
        let geometry = |vertices: usize| (vec![[0.0_f32, 0.0]; vertices], vec![0_u32; 3]);
        let bytes_of = |vertices: usize| vertices * 8 + 12;
        let mut cache = PathCache::new(64);
        let paint = Paint::default();
        let (replaced, neighbour) = (triangle(2.0), triangle(4.0));

        let (vertices, indices) = geometry(2);
        cache.insert(&cache.key(&replaced, &paint, 1.0), vertices, indices);
        let (vertices, indices) = geometry(2);
        cache.insert(&cache.key(&neighbour, &paint, 1.0), vertices, indices);
        assert_eq!((cache.len(), cache.bytes()), (2, 2 * bytes_of(2)));

        // Replaced in place: the old geometry's bytes leave, the new ones come.
        let (vertices, indices) = geometry(5);
        cache.insert(&cache.key(&replaced, &paint, 1.0), vertices, indices);
        assert_eq!((cache.len(), cache.bytes()), (2, bytes_of(2) + bytes_of(5)));
        assert_eq!(
            cache
                .get(&cache.key(&replaced, &paint, 1.0))
                .map(|(vertices, _)| vertices.len()),
            Some(5)
        );

        // Replaced by larger geometry: the bytes follow, the neighbour stays.
        let (vertices, indices) = geometry(21);
        cache.insert(&cache.key(&replaced, &paint, 1.0), vertices, indices);
        assert_eq!(
            (cache.len(), cache.bytes()),
            (2, bytes_of(2) + bytes_of(21))
        );

        // An entry left unused for the idle threshold retires with its bytes,
        // while one used meanwhile keeps them.
        draws.next(&mut cache);
        let (vertices, indices) = geometry(3);
        cache.insert(&cache.key(&replaced, &paint, 1.0), vertices, indices);
        for _ in 0..=super::EVICTION_THRESHOLD {
            draws.next(&mut cache);
            assert!(cache.get(&cache.key(&replaced, &paint, 1.0)).is_some());
            draws.pass(&mut cache, u64::MAX);
        }
        assert_eq!((cache.len(), cache.bytes()), (1, bytes_of(3)));
        assert!(cache.get(&cache.key(&neighbour, &paint, 1.0)).is_none());
    }

    /// A mesh hit on non-consecutive draw ticks stays baked: a skipped tick
    /// resets the consecutive-tick run (ADR-0466 §1).
    #[test]
    fn a_mesh_hit_on_non_consecutive_ticks_stays_baked() {
        use super::{RESIDENT_MESH_VERTICES, SolidPathHit};
        use crate::resources::memory::DrawTick;

        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        let verts = vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES];
        let indices = vec![0_u32, 1, 2];

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(&cache.key(&path, &paint, 1.0), verts, indices);
        // Same tick does not promote.
        assert!(matches!(
            cache.get_for_solid(&cache.key(&path, &paint, 1.0)),
            Some(SolidPathHit::Baked(_, _))
        ));

        // Skip tick 2 -> tick 3 is non-consecutive, so it stays baked.
        cache.begin_draw(DrawTick::from_count(3));
        assert!(matches!(
            cache.get_for_solid(&cache.key(&path, &paint, 1.0)),
            Some(SolidPathHit::Baked(_, _))
        ));

        // Consecutive tick 4 -> now promotes to resident.
        cache.begin_draw(DrawTick::from_count(4));
        assert!(matches!(
            cache.get_for_solid(&cache.key(&path, &paint, 1.0)),
            Some(SolidPathHit::Resident { .. })
        ));
    }

    /// The promotion threshold `RESIDENT_MESH_VERTICES` (256) is exact:
    /// 255 vertices stays baked, 256 vertices promotes on two consecutive ticks.
    #[test]
    fn resident_threshold_is_exact() {
        use super::{RESIDENT_MESH_VERTICES, SolidPathHit};
        use crate::resources::memory::DrawTick;

        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let below = triangle(5.0);
        let exact = triangle(9.0);

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(
            &cache.key(&below, &paint, 1.0),
            vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES - 1],
            vec![0_u32, 1, 2],
        );
        cache.insert(
            &cache.key(&exact, &paint, 1.0),
            vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES],
            vec![0_u32, 1, 2],
        );

        cache.begin_draw(DrawTick::from_count(2));
        assert!(matches!(
            cache.get_for_solid(&cache.key(&below, &paint, 1.0)),
            Some(SolidPathHit::Baked(_, _))
        ));
        assert!(matches!(
            cache.get_for_solid(&cache.key(&exact, &paint, 1.0)),
            Some(SolidPathHit::Resident { .. })
        ));

        // Even on a third consecutive tick, 255 vertices stays baked.
        cache.begin_draw(DrawTick::from_count(3));
        assert!(matches!(
            cache.get_for_solid(&cache.key(&below, &paint, 1.0)),
            Some(SolidPathHit::Baked(_, _))
        ));
    }

    /// Replacing an entry in place mints a new generation so any earlier
    /// recording referencing the old generation misses `retain`, and a
    /// prepared GPU half's bytes are counted in the ledger and retired cleanly
    /// on replacement or eviction (ADR-0466 §1, ADR-0461 §3).
    #[cfg(feature = "testing")]
    #[test]
    fn replace_in_place_mints_new_generation_and_retires_gpu_bytes() {
        use super::{RESIDENT_MESH_VERTICES, SolidPathHit};
        use crate::resources::memory::DrawTick;

        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let mut ledger = MemoryLedger::new(None);
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        let verts = vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES];
        let indices = vec![0_u32, 1, 2];
        let cpu_bytes = verts.len() * 8 + indices.len() * 4;

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(
            &cache.key(&path, &paint, 1.0),
            verts.clone(),
            indices.clone(),
        );
        assert_eq!(cache.bytes(), cpu_bytes);

        cache.begin_draw(DrawTick::from_count(2));
        let SolidPathHit::Resident { slot, generation } = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("promoted")
        else {
            panic!("expected resident promotion on second consecutive tick");
        };
        let uploaded = cache.prepare_resident_meshes(&device, &mut ledger);
        assert_eq!(uploaded, cpu_bytes as u64);
        assert_eq!(cache.resident_count(), 1);
        assert_eq!(
            cache.bytes(),
            cpu_bytes * 2,
            "ledger counts both CPU and GPU halves"
        );
        assert!(cache.retain(std::iter::once((slot, generation))));

        // Replacing in place drops the GPU half, retires its bytes, and mints a
        // fresh generation.
        cache.insert(&cache.key(&path, &paint, 1.0), verts, indices);
        assert_eq!(cache.resident_count(), 0);
        assert_eq!(cache.bytes(), cpu_bytes);
        assert!(
            !cache.retain(std::iter::once((slot, generation))),
            "old generation must fail retain after ReplaceInPlace"
        );
    }

    /// When `MemoryLedger::admit` refuses GPU buffer creation in
    /// `prepare_resident_meshes`, `entry.wanted` resets to `false` so the
    /// current frame draws baked and a later consecutive hit retries promotion
    /// once headroom returns (ADR-0466).
    #[cfg(feature = "testing")]
    #[test]
    fn hard_limit_refusal_resets_wanted_and_retries_when_headroom_returns() {
        use super::{RESIDENT_MESH_VERTICES, SolidPathHit};
        use crate::resources::memory::DrawTick;

        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        // 512 vertices -> 512 * 8 + 3 * 4 = 4 108 bytes > hard limit (4 * 1 024 = 4 096).
        let verts = vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES * 2];
        let indices = vec![0_u32, 1, 2];
        let gpu_bytes = (verts.len() * 8 + indices.len() * 4) as u64;

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(&cache.key(&path, &paint, 1.0), verts, indices);

        cache.begin_draw(DrawTick::from_count(2));
        let hit = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("promoted on tick 2");
        assert!(matches!(hit, SolidPathHit::Resident { .. }));

        // Tiny budget (hard limit 4 096 B) refuses the 4 108 B GPU upload and
        // resets `wanted = false`.
        let mut tight_ledger = MemoryLedger::new(Some(1024));
        assert_eq!(cache.prepare_resident_meshes(&device, &mut tight_ledger), 0);
        assert_eq!(cache.resident_count(), 0);

        // Next consecutive tick with headroom: `get_for_solid` re-marks
        // `wanted = true` and queues promotion again; prepare succeeds.
        cache.begin_draw(DrawTick::from_count(3));
        let retry_hit = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("retries promotion on tick 3");
        assert!(matches!(retry_hit, SolidPathHit::Resident { .. }));

        let mut roomy_ledger = MemoryLedger::new(None);
        assert_eq!(
            cache.prepare_resident_meshes(&device, &mut roomy_ledger),
            gpu_bytes
        );
        assert_eq!(cache.resident_count(), 1);
    }

    /// Steady-state LRU eviction followed by `insert_slices` reuses the
    /// evicted slot's `vertices` and `indices` backing buffers without fresh
    /// heap allocations.
    #[test]
    fn eviction_recycles_buffers_on_insert_slices() {
        use flui_painting::styling::Color;

        let mut cache = PathCache::new(4);
        let paint = Paint::fill(Color::BLACK);
        let large_verts: Vec<[f32; 2]> = (0..64_u32).map(|i| [i as f32, 0.0]).collect();
        let large_indices: Vec<u32> = (1..63_u32).flat_map(|i| [0, i, i + 1]).collect();
        let small_verts = vec![[0.0_f32, 0.0], [10.0, 0.0], [5.0, 10.0]];
        let small_indices = vec![0_u32, 1, 2];

        let make_path = |x: f64| {
            let mut p = Path::new();
            p.move_to(Point::new(x, 0.0));
            p.line_to(Point::new(x + 10.0, 0.0));
            p.line_to(Point::new(x + 5.0, 10.0));
            p.close();
            p
        };

        let first = make_path(0.0);
        let first_key = cache.key(&first, &paint, 1.0);
        cache.insert_slices(&first_key, &large_verts, &large_indices);
        for i in 1..4_u32 {
            let p = make_path(f64::from(i));
            let key = cache.key(&p, &paint, 1.0);
            cache.insert_slices(&key, &small_verts, &small_indices);
        }

        // Fifth insert evicts `first` (64 verts / 186 indices) and recycles
        // its backing buffers into the new 3-vertex entry, preserving capacity.
        let fifth = make_path(4.0);
        let fifth_key = cache.key(&fifth, &paint, 1.0);
        cache.insert_slices(&fifth_key, &small_verts, &small_indices);
        let slot = *cache
            .entries
            .find(fifth_key.hash, |&s| {
                cache.slots[s as usize]
                    .as_ref()
                    .is_some_and(|n| n.entry.answers(&fifth_key))
            })
            .expect("fifth path cached");
        let entry = &cache.slots[slot as usize]
            .as_ref()
            .expect("slot occupied")
            .entry;
        assert!(
            entry.vertices.capacity() >= 64,
            "evicted vertex buffer capacity ({}) must be recycled",
            entry.vertices.capacity()
        );
        assert!(
            entry.indices.capacity() >= 186,
            "evicted index buffer capacity ({}) must be recycled",
            entry.indices.capacity()
        );
    }
}
