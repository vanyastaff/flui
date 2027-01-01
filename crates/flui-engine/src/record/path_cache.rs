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
//! recently used entries, and an entry no draw used for 120 draws goes. Bytes
//! refuse no insert.
//!
//! An insert at the entry count takes the least recently used entry's place,
//! unless this draw or the one before it used that entry: every entry is then
//! in use, and the new path is drawn from its own tessellation and not kept.
//! Evicting there would be the worst order for a scene that draws the same
//! paths every frame: with one path more than the cache holds, each insert
//! takes the entry the frame asks for next, and no lookup ever hits.

use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use flui_foundation::{MemoryHolderKind, geometry::Matrix4, panic::FirstPanic};
use flui_painting::paint::{
    DashPattern, Paint, PaintStyle, Path, PathCommand, PathFillType, StrokeCap, StrokeJoin,
};
use hashbrown::HashTable;

mod mesh_pages;

pub(crate) use mesh_pages::PlacedMesh;
use mesh_pages::{MeshPages, MeshPlacement};

use crate::record::gpu_pages::PageUploads;
use crate::record::path_tiles::{
    MAX_HALF_BOX, PathTiler, PathTiles, TileRefusal, TileScale, contours,
    pages::{PlacedTiles, TilePages, TilePlacement},
    stroke::{Stroke, StrokeOutliner},
};
use crate::record::tessellator::Tessellator;
use crate::resources::generation::{Generation, GenerationMint};
use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
};
use crate::resources::recency::{EntryId, RecencyList};

/// The draws an entry may go unused before the memory pass evicts it.
const EVICTION_THRESHOLD: u64 = 120;

/// The most vertices an evicted entry's buffer has room for and is still given
/// to the entry that takes its place: a one-off huge path frees its memory.
const MAX_RECYCLED_VERTICES: usize = 2048;

/// [`MAX_RECYCLED_VERTICES`] for the index buffer.
const MAX_RECYCLED_INDICES: usize = 6144;

/// Minimum vertex count for a cached path mesh to live on the GPU once hit on
/// two consecutive draw ticks (ADR-0466 §3).
pub(crate) const RESIDENT_MESH_VERTICES: usize = 256;

/// Outcome of looking up a solid-colour path in [`PathCache::get_for_solid`].
pub(crate) enum SolidPathHit<'a> {
    /// Draw baked into the segment's CPU vertex/index arenas.
    Baked(&'a [[f32; 2]], &'a [u32]),
    /// Draw as a 40-byte per-instance [`ResidentMeshDraw`] referencing `slot`
    /// at `generation`.
    ///
    /// [`ResidentMeshDraw`]: crate::record::command_ir::ResidentMeshDraw
    Resident {
        slot: EntryId,
        generation: Generation,
        /// The mesh's local box, `[left, top, right, bottom]`.
        bounds: [f32; 4],
    },
}

/// A fill the cache keeps as tiles ([`PathCache::tiles`]): the entry a
/// recorded batch names, as [`SolidPathHit::Resident`] names a mesh's.
pub(crate) struct TileHit {
    pub(crate) slot: EntryId,
    pub(crate) generation: Generation,
    /// The scale the tiles are cut at: that of the draw, or a coarser one where a grid of that
    /// one would have too many cells.
    pub(crate) scale: TileScale,
    /// The box the fill colours a pixel in, `[left, top, right, bottom]` in
    /// tile space, which starts at `anchor`.
    pub(crate) bounds: [f32; 4],
    /// The box of the path's contour before tile space leans ([`PathTiles::contour`]).
    ///
    /// [`PathTiles::contour`]: crate::record::path_tiles::PathTiles::contour
    pub(crate) contour: [f64; 4],
    /// Where the drawn path's first contour starts, in the path's own space:
    /// the origin of the tile space its instance places.
    pub(crate) anchor: [f64; 2],
}

impl TileHit {
    /// The box of the path's contour, `[left, top, right, bottom]` in tile space.
    pub(crate) fn contour_in_tiles(&self) -> [f64; 4] {
        let grown = f64::from(MAX_HALF_BOX);
        let [left, top, right, bottom] = self.bounds.map(f64::from);
        [left + grown, top + grown, right - grown, bottom - grown]
    }
}

/// The most times the tiles of a path are doubled for its grid to fit: sixteen times as wide, a
/// pixel's box is a sixteenth of a unit, and a path of 65,000 pixels a side still fits.
const MAX_COARSER: u8 = 4;

/// Cuts `path`, filled or stroked, into tiles at `scale`, or at the first coarser one whose grid
/// has no more cells than it may, and answers which and how many times coarser by two.
fn cut_no_finer<'t>(
    tiler: &'t mut PathTiler,
    path: &Path,
    stroke: Option<Stroke<'_>>,
    mut scale: TileScale,
    anchor: glam::DVec2,
) -> (Result<&'t mut PathTiles, TileRefusal>, TileScale, u8) {
    let mut cut = |scale| {
        match stroke {
            Some(stroke) => tiler.stroke_tiles(path, stroke, scale, anchor),
            None => tiler.tiles(path, scale, anchor),
        }
        .map(|_| ())
    };
    let mut done = cut(scale);
    let mut doublings = 0;
    while done == Err(TileRefusal::TooManyCells) && doublings < MAX_COARSER {
        doublings += 1;
        scale = scale.coarser();
        done = cut(scale);
    }
    (done.map(|()| tiler.last()), scale, doublings)
}

/// Whether pages of `bytes` more may be made. What needs none has room in a
/// ledger that is past its limit already.
fn has_room_for(ledger: &MemoryLedger, bytes: u64) -> bool {
    bytes == 0 || ledger.has_room(bytes)
}

/// What [`PathCache::cut_tile_mesh`] answers for a fill.
pub(crate) struct CutMesh {
    pub(crate) vertices: usize,
    pub(crate) lives: MeshLives,
}

/// Where the triangles of a fill are when a frame asks for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeshLives {
    /// In pages on the GPU.
    OnGpu,
    /// In the cache's memory, cut by an earlier frame.
    InTheCache,
    /// In the cache's memory, cut for this frame.
    SinceThisFrame,
}

/// The triangles of a fill that is placed as tiles, in the tile space of its
/// tiles: the instance that places one places the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TileMesh {
    /// No frame has asked for them.
    NotCut,
    /// In the entry's vertices and indices.
    Cut,
    /// The path cannot be tessellated.
    Failed,
}

/// What the entry of a tile key holds in place of triangles.
#[derive(Clone, Copy)]
enum TileFill {
    /// The fill's tiles, in the cache's pages.
    Placed {
        placement: TilePlacement,
        bounds: [f32; 4],
        contour: [f64; 4],
        /// What it is cut at ([`TileHit::scale`]).
        scale: TileScale,
        /// How often its tiles were doubled for the grid to fit ([`MAX_COARSER`]).
        doublings: u8,
        /// The entry's own triangles, for a frame that draws its fills from
        /// them (ADR-0515).
        mesh: TileMesh,
    },
    /// The fill is not drawn as tiles: the triangles of its mesh key draw
    /// it, and no draw cuts it into tiles again to learn so.
    Refused,
}

/// What an entry's geometry was cut for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum CutFor {
    /// Triangles, flattened for this bucket of the world scale
    /// ([`quantize_scale`]).
    Mesh(i32),
    /// Tiles, in the tile space of this scale, whose edges are smooth or, for a paint without
    /// anti-aliasing, whole pixels.
    Tiles { scale: TileScale, smooth: bool },
}

/// The path of `commands`, filled by the non-zero rule.
fn path_of(commands: &[PathCommand]) -> Path {
    let mut path = Path::with_fill_type(PathFillType::NonZero);
    for &command in commands {
        match command {
            PathCommand::MoveTo(to) => path.move_to(to),
            PathCommand::LineTo(to) => path.line_to(to),
            PathCommand::QuadraticTo(control, to) => path.quadratic_bezier_to(control, to),
            PathCommand::CubicTo(from, into, to) => path.cubic_to(from, into, to),
            PathCommand::Close => path.close(),
        }
    }
    path
}

/// The box of `positions`, `[left, top, right, bottom]`.
fn position_bounds(positions: &[[f32; 2]]) -> [f32; 4] {
    positions.iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |[left, top, right, bottom], &[x, y]| {
            [left.min(x), top.min(y), right.max(x), bottom.max(y)]
        },
    )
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
    /// The place of each entry in [`Self::recency`], by its key's hash.
    entries: HashTable<EntryId>,
    /// The entries, the least recently used first.
    recency: RecencyList<CachedPath>,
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
    /// Slots marked `wanted` during recording whose triangles have no place on
    /// the GPU yet; drained by [`Self::place_wanted_meshes`].
    pending_resident: Vec<EntryId>,
    /// GPU bytes of resident meshes dropped since the last ledger report,
    /// retired until in-flight submissions complete (ADR-0461 §1).
    dropped: DroppedBytes,
    /// Cuts a fill into tiles on a miss of [`Self::tiles`].
    tiler: PathTiler,
    /// Dashed strokes cut into tiles without their dashes since
    /// [`Self::take_dashed_strokes_drawn_solid`].
    dashed_strokes_drawn_solid: u64,
    /// The first panic [`Self::cut_tile_mesh`] contained since the last
    /// [`Self::take_cut_panic`].
    cut_panic: FirstPanic,
    /// Where the tiles of the entries of tile keys live (ADR-0512).
    tile_pages: TilePages,
    /// Where the triangles of the entries that draw from the GPU live (ADR-0466).
    mesh_pages: MeshPages,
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
    cut_for: CutFor,
}

impl GeometryParams {
    /// The stroke these parameters and `dash` draw, or `None` for a fill.
    fn stroke<'a>(&self, dash: Option<&'a DashPattern>) -> Option<Stroke<'a>> {
        (self.style != PaintStyle::Fill).then(|| Stroke {
            width: f32::from_bits(self.stroke_width_bits).into(),
            cap: self.stroke_cap,
            join: self.stroke_join,
            miter_limit: f32::from_bits(self.stroke_miter_limit_bits).into(),
            dash,
        })
    }
}

/// The geometry buffers an entry keeps: positions and indices.
type GeometryBuffers = (Vec<[f32; 2]>, Vec<u32>);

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
    /// The draw tick this entry was last used in.
    last_used: u64,
    /// Placement generation minted on insert; `None` only if the mint is
    /// exhausted.
    generation: Option<Generation>,
    /// Draw tick of the last solid-path recording hit (or initial insert),
    /// used to detect two consecutive ticks (ADR-0466 §1).
    last_hit_tick: Option<u64>,
    /// Count of consecutive draw ticks on which this entry was recorded.
    consecutive_hits: u8,
    /// The box of `vertices`, once recording promoted this entry to live on
    /// the GPU.
    wanted: Option<[f32; 4]>,
    /// Where the triangles lie on the GPU, once placed (ADR-0466 §1).
    gpu: Option<MeshPlacement>,
    /// `Some` for the entry of a tile key ([`CutFor::Tiles`]), which holds no
    /// triangles.
    tiles: Option<TileFill>,
}

impl CachedPath {
    /// Whether a recorded batch may name the entry by its place: its mesh
    /// is wanted on the GPU, or its tiles are placed.
    fn draws_by_place(&self) -> bool {
        self.wanted.is_some() || matches!(self.tiles, Some(TileFill::Placed { .. }))
    }

    /// The bytes the entry is charged: its CPU half, since the pages its GPU half lies in are
    /// charged whole.
    fn bytes(&self) -> usize {
        entry_bytes(&self.vertices, &self.indices, self.dash.as_ref())
    }

    /// The entry's buffers, emptied, for the entry that takes its place; new
    /// ones when these are too large to keep.
    fn into_buffers(self) -> GeometryBuffers {
        let Self {
            mut vertices,
            mut indices,
            ..
        } = self;
        if vertices.capacity() > MAX_RECYCLED_VERTICES || indices.capacity() > MAX_RECYCLED_INDICES
        {
            return GeometryBuffers::default();
        }
        vertices.clear();
        indices.clear();
        (vertices, indices)
    }

    fn answers(&self, key: &TessellationKey<'_>) -> bool {
        self.hash == key.hash
            && self.params == key.params
            && same_dash(self.dash.as_ref(), key.dash)
            && match self.params.cut_for {
                CutFor::Mesh(_) => same_geometry(&self.path, key.path),
                CutFor::Tiles { scale, .. } => same_shape(&self.path, key.path, scale),
            }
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
        Self {
            entries: HashTable::with_capacity(max_entries.min(512)),
            recency: RecencyList::new(),
            ptr_index: rustc_hash::FxHashMap::default(),
            hasher,
            max_entries,
            bytes: 0,
            current_frame: 0,
            generations: GenerationMint::default(),
            pending_resident: Vec::new(),
            dropped: DroppedBytes::default(),
            tiler: PathTiler::default(),
            dashed_strokes_drawn_solid: 0,
            cut_panic: FirstPanic::new(),
            tile_pages: TilePages::default(),
            mesh_pages: MeshPages::default(),
        }
    }

    /// The bytes the ledger is told: the entries' own and the pages of
    /// tiles and of meshes.
    fn held(&self) -> u64 {
        (self.bytes as u64)
            .saturating_add(self.tile_pages.bytes())
            .saturating_add(self.mesh_pages.bytes())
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
        let (params, dash) = self.params(paint, scale, CutFor::Mesh(quantize_scale(scale)));
        self.hashed(path, params, dash)
    }

    /// The key of the tiles of `path` drawn with `paint` in the tile space of
    /// `scale`. A stroke of no width is a hairline, one pixel wide at the world
    /// scale `max_scale`, and has a key for each such scale.
    fn tile_key<'a>(
        &self,
        path: &'a Path,
        paint: &'a Paint,
        scale: TileScale,
        max_scale: f32,
    ) -> TessellationKey<'a> {
        let cut_for = CutFor::Tiles {
            scale,
            smooth: paint.anti_alias,
        };
        if paint.style == PaintStyle::Fill {
            let params = GeometryParams {
                style: PaintStyle::Fill,
                stroke_width_bits: 0,
                stroke_cap: StrokeCap::default(),
                stroke_join: StrokeJoin::default(),
                stroke_miter_limit_bits: 0,
                dash: None,
                cut_for,
            };
            return self.hashed(path, params, None);
        }
        let (params, dash) = self.params(paint, max_scale, cut_for);
        self.hashed(path, params, dash)
    }

    /// What `paint` makes of a path's geometry cut for `cut_for` at world scale
    /// `max_scale`, with the dash pattern to compare.
    fn params<'a>(
        &self,
        paint: &'a Paint,
        max_scale: f32,
        cut_for: CutFor,
    ) -> (GeometryParams, Option<&'a DashPattern>) {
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
            cut_for,
        };
        (params, dash)
    }

    /// The key of `path` cut by `params` and `dash`, hashed: at once for a
    /// path an entry already holds at that address.
    fn hashed<'a>(
        &self,
        path: &'a Path,
        params: GeometryParams,
        dash: Option<&'a DashPattern>,
    ) -> TessellationKey<'a> {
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
        match params.cut_for {
            CutFor::Mesh(_) => {
                for command in path.commands() {
                    hash_command(command, &mut hasher);
                }
            }
            CutFor::Tiles { scale, .. } => {
                let from = ShapeFrom::of(path, scale);
                for command in path.commands() {
                    from.steps(command).hash(&mut hasher);
                }
            }
        }
        TessellationKey {
            path,
            params,
            dash,
            hash: hasher.finish(),
        }
    }

    /// The place of the entry that answers `key`.
    fn find(&self, key: &TessellationKey<'_>) -> Option<EntryId> {
        self.entries
            .find(key.hash, |&place| {
                self.recency
                    .peek(place)
                    .is_some_and(|entry| entry.answers(key))
            })
            .copied()
    }

    /// The entry at `place`, marked used at the current draw tick.
    fn touch(&mut self, place: EntryId) -> &mut CachedPath {
        let entry = self.recency.touch(place);
        entry.last_used = self.current_frame;
        entry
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
        let place = self.find(key)?;
        let entry = self.touch(place);
        Some((&entry.vertices, &entry.indices))
    }

    /// Look up cached tessellation data for a solid-colour path draw,
    /// promoting the entry to a GPU-resident mesh when it reaches
    /// [`RESIDENT_MESH_VERTICES`] and is hit on two consecutive draw ticks
    /// (ADR-0466 §1).
    pub(crate) fn get_for_solid(&mut self, key: &TessellationKey<'_>) -> Option<SolidPathHit<'_>> {
        let place = self.find(key)?;
        let now = self.current_frame;
        // Not `Self::touch`: the entry's borrow is held beside `pending_resident`.
        let entry = self.recency.touch(place);
        entry.last_used = now;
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
        if entry.wanted.is_none()
            && entry.generation.is_some()
            && entry.vertices.len() >= RESIDENT_MESH_VERTICES
            && !entry.indices.is_empty()
            && entry.consecutive_hits >= 2
        {
            entry.wanted = Some(position_bounds(&entry.vertices));
            self.pending_resident.push(place);
        }
        if let (Some(bounds), Some(generation)) = (entry.wanted, entry.generation) {
            return Some(SolidPathHit::Resident {
                slot: place,
                generation,
                bounds,
            });
        }
        Some(SolidPathHit::Baked(&entry.vertices, &entry.indices))
    }

    /// The tiles of `path` drawn with `paint`, a fill or a stroke, in the tile
    /// space of `scale` at world scale `max_scale`, cut and placed on a miss
    /// (ADR-0512, ADR-0520). `None` where the path is not drawn as tiles, which
    /// the entry remembers, or the cache has no room for one more entry: the
    /// triangles of [`Self::key`] draw the path then.
    pub(crate) fn tiles(
        &mut self,
        path: &Path,
        paint: &Paint,
        scale: TileScale,
        max_scale: f32,
    ) -> Option<TileHit> {
        let key = self.tile_key(path, paint, scale, max_scale);
        let anchor = contours::anchor(path);
        let place = if let Some(place) = self.find(&key) {
            place
        } else {
            self.room_for(&key)?;
            let stroke = key.params.stroke(key.dash);
            let (cut, scale, doublings) =
                cut_no_finer(&mut self.tiler, path, stroke, scale, anchor);
            let fill = match cut {
                Ok(tiles) => {
                    if !paint.anti_alias {
                        tiles.harden();
                    }
                    let (bounds, contour) = (tiles.bounds, tiles.contour);
                    self.tile_pages.place(tiles, &mut self.dropped).map_or(
                        TileFill::Refused,
                        |placement| TileFill::Placed {
                            placement,
                            bounds,
                            contour,
                            scale,
                            doublings,
                            mesh: TileMesh::NotCut,
                        },
                    )
                }
                Err(_) => TileFill::Refused,
            };
            // One the tiles refuse is counted by the tessellator that draws it.
            if key.params.stroke(key.dash).is_some()
                && matches!(fill, TileFill::Placed { .. })
                && self.tiler.strokes().lost_its_dashes()
            {
                self.dashed_strokes_drawn_solid = self.dashed_strokes_drawn_solid.saturating_add(1);
            }
            self.keep(&key, GeometryBuffers::default(), Some(fill))
        };
        let entry = self.touch(place);
        match (entry.tiles, entry.generation) {
            (
                Some(TileFill::Placed {
                    bounds,
                    contour,
                    scale,
                    ..
                }),
                Some(generation),
            ) => Some(TileHit {
                slot: place,
                generation,
                scale,
                bounds,
                contour,
                anchor: anchor.to_array(),
            }),
            _ => None,
        }
    }

    /// The first panic of a fill's tessellation since the last call, whose tiles drew the
    /// fill (ADR-0540 §4).
    pub(crate) fn take_cut_panic(&mut self) -> FirstPanic {
        std::mem::take(&mut self.cut_panic)
    }

    /// The dashed strokes cut into tiles without their dashes since the last call.
    pub(crate) fn take_dashed_strokes_drawn_solid(&mut self) -> u64 {
        std::mem::take(&mut self.dashed_strokes_drawn_solid)
    }

    /// What the tiles at `(slot, generation)` cost, in pieces of tiles that were not doubled; none
    /// when the entry is gone. A pixel adds up every piece of its tile, and each doubling
    /// has a tile hold four times the pixels.
    pub(crate) fn tile_cost(&self, slot: EntryId, generation: Generation) -> f64 {
        self.recency
            .peek(slot)
            .filter(|entry| entry.generation == Some(generation))
            .map_or(0.0, |entry| match &entry.tiles {
                Some(TileFill::Placed {
                    placement,
                    doublings,
                    ..
                }) => f64::from(placement.pieces()) * f64::from(2 * doublings).exp2(),
                _ => 0.0,
            })
    }

    /// Cuts the fill whose tiles are at `(slot, generation)` into triangles in
    /// the space of its tiles, once, and answers what they are:
    /// none for an entry that is gone, which draws nothing either way. `None`
    /// when the path cannot be tessellated, or is a stroke that may be thinner
    /// than half a pixel (ADR-0520 §5), or when the tessellator panics on it: the
    /// call writes to its scratch alone, which is made anew, and the panic waits
    /// for [`Self::take_cut_panic`] (ADR-0540 §4).
    ///
    /// The curves are flattened for the largest transform the tiles serve, so
    /// one mesh serves them all too.
    pub(crate) fn cut_tile_mesh(
        &mut self,
        slot: EntryId,
        generation: Generation,
        tessellator: &mut Tessellator,
    ) -> Option<CutMesh> {
        let gone = CutMesh {
            vertices: 0,
            lives: MeshLives::SinceThisFrame,
        };
        let Some(entry) = self.recency.peek_mut(slot) else {
            return Some(gone);
        };
        if entry.generation != Some(generation) {
            return Some(gone);
        }
        let Some(TileFill::Placed {
            mesh,
            scale,
            doublings,
            ..
        }) = &mut entry.tiles
        else {
            return Some(gone);
        };
        let scale = *scale;
        // A pixel reaches up to a unit of the tiles before they were doubled.
        let units = scale.units() * f64::from(*doublings).exp2();
        match mesh {
            TileMesh::Cut => {
                return Some(CutMesh {
                    vertices: entry.vertices.len(),
                    lives: if entry.gpu.is_some() {
                        MeshLives::OnGpu
                    } else {
                        MeshLives::InTheCache
                    },
                });
            }
            TileMesh::Failed => return None,
            TileMesh::NotCut => {}
        }
        // Four samples lose a line that passes between them, which the tiles
        // draw as faint as it is: its frame keeps to the tiles.
        let stroke = entry.params.stroke(entry.dash.as_ref());
        if stroke.is_some_and(|stroke| 2.0 * stroke.width * units <= 1.0) {
            *mesh = TileMesh::Failed;
            return None;
        }
        let anchor = contours::anchor(&entry.path);
        tessellator.set_max_scale((2.0 * scale.stretched()) as f32);
        let (strokes, path) = (self.tiler.strokes(), &entry.path);
        let cut = self.cut_panic.contain(|| {
            let in_tiles = if let Some(stroke) = stroke {
                strokes
                    .outline(path, stroke, scale, anchor)
                    .ok()
                    .and_then(|outline| path_of(outline).transform(&scale.lean_matrix()))
            } else {
                let units = scale.units();
                let from = anchor * units;
                path.transform(
                    &(scale.lean_matrix()
                        * Matrix4::translation(-from.x, -from.y, 0.0)
                        * Matrix4::scaling(units, units, 1.0)),
                )
            };
            in_tiles.and_then(|path: Path| {
                tessellator
                    .tessellate_flui_path_fill(&path, &Paint::default())
                    .inspect_err(|error| tracing::warn!(%error, "failed to tessellate a path"))
                    .ok()
            })
        });
        let Some(cut) = cut else {
            tessellator.renew();
            *self.tiler.strokes() = StrokeOutliner::default();
            *mesh = TileMesh::Failed;
            return None;
        };
        let Some((vertices, indices)) = cut else {
            *mesh = TileMesh::Failed;
            return None;
        };
        *mesh = TileMesh::Cut;
        let held = entry.bytes();
        entry
            .vertices
            .extend(vertices.iter().map(|vertex| vertex.position));
        entry.indices.extend_from_slice(indices);
        self.bytes = self
            .bytes
            .saturating_sub(held)
            .saturating_add(entry.bytes());
        Some(CutMesh {
            vertices: entry.vertices.len(),
            lives: MeshLives::SinceThisFrame,
        })
    }

    /// Has the triangles of [`Self::cut_tile_mesh`] at `slots` live on the GPU
    /// from this frame on, and answers the bytes uploaded for them and for the
    /// meshes that waited. `None` when the ledger has no room for one of them:
    /// none is kept then, and the room is left to the tiles.
    pub(crate) fn keep_tile_meshes_on_gpu(
        &mut self,
        slots: impl Iterator<Item = EntryId> + Clone,
        uploads: &mut PageUploads<'_>,
    ) -> Option<u64> {
        // What cannot fit however it is laid out is not laid out at all.
        let bytes: u64 = slots
            .clone()
            .filter_map(|slot| self.recency.peek(slot))
            .map(|entry| (size_of_val(&*entry.vertices) + size_of_val(&*entry.indices)) as u64)
            .sum();
        let past_the_pages = bytes.saturating_sub(self.mesh_pages.free_bytes());
        if !has_room_for(uploads.ledger, past_the_pages) {
            return None;
        }
        // The fills are placed before the meshes that waited: a refusal takes
        // none of their room.
        let waited = std::mem::take(&mut self.pending_resident);
        for slot in slots.clone() {
            if let Some(entry) = self.recency.peek_mut(slot)
                && entry.wanted.is_none()
                && !entry.indices.is_empty()
            {
                entry.wanted = Some(position_bounds(&entry.vertices));
                self.pending_resident.push(slot);
            }
        }
        self.place_wanted_meshes(uploads.ledger);
        self.pending_resident = waited;
        let is_refused = |slot: EntryId| {
            let entry = self.recency.peek(slot);
            entry.is_some_and(|entry| entry.gpu.is_none() && !entry.indices.is_empty())
        };
        if slots.clone().any(is_refused) {
            for slot in slots {
                self.take_mesh_back(slot);
            }
            return None;
        }
        Some(self.prepare_resident_meshes(uploads))
    }

    /// Makes the tile pages placed in since the last call and uploads what
    /// was placed, returning the bytes written.
    ///
    /// # Errors
    ///
    /// The ledger refuses the frame when a new page would pass its hard
    /// limit; what was placed is uploaded by the next call that is admitted.
    pub(crate) fn prepare_tiles(
        &mut self,
        uploads: &mut PageUploads<'_>,
        sheet_layout: &wgpu::BindGroupLayout,
    ) -> crate::error::Result<u64> {
        self.tile_pages.prepare(uploads, sheet_layout)
    }

    /// [`Self::prepare_tiles`] of the tiles at `(slot, generation)` alone, for a frame that draws
    /// its other paths from triangles. Nothing where the slot holds another generation.
    pub(crate) fn prepare_tiles_at(
        &mut self,
        slot: EntryId,
        generation: Generation,
        uploads: &mut PageUploads<'_>,
        sheet_layout: &wgpu::BindGroupLayout,
    ) -> crate::error::Result<u64> {
        let placement = match self.recency.peek(slot) {
            Some(entry) if entry.generation == Some(generation) => match &entry.tiles {
                Some(TileFill::Placed { placement, .. }) => placement,
                _ => return Ok(0),
            },
            _ => return Ok(0),
        };
        self.tile_pages
            .prepare_placed(placement, uploads, sheet_layout)
    }

    /// What a draw of the tiles at `(slot, generation)` binds, if the slot
    /// still holds that generation and its pages are on the GPU.
    pub(crate) fn placed_tiles(
        &self,
        slot: EntryId,
        generation: Generation,
    ) -> Option<PlacedTiles<'_>> {
        let entry = self.recency.peek(slot)?;
        let Some(TileFill::Placed { placement, .. }) = &entry.tiles else {
            return None;
        };
        (entry.generation == Some(generation))
            .then(|| self.tile_pages.placed(placement))
            .flatten()
    }

    /// Places every entry promoted during recording in the pages of meshes. One
    /// the ledger has no room for, or no page can hold, is not wanted any more:
    /// it is drawn from its CPU vertices until a later frame asks again.
    fn place_wanted_meshes(&mut self, ledger: &MemoryLedger) {
        while let Some(place) = self.pending_resident.pop() {
            // An entry evicted since left its place empty, or to one that is
            // not wanted yet or is queued on its own account.
            let Some(entry) = self.recency.peek_mut(place) else {
                continue;
            };
            if entry.wanted.is_none() || entry.gpu.is_some() || entry.indices.is_empty() {
                continue;
            }
            entry.gpu = self
                .mesh_pages
                .place(&entry.vertices, &entry.indices, &mut self.dropped);
            if entry.gpu.is_none() || !has_room_for(ledger, self.mesh_pages.to_make()) {
                self.take_mesh_back(place);
            }
        }
    }

    /// Takes the triangles of the entry at `place` out of the pages of meshes:
    /// it is drawn from its CPU vertices until it is wanted again.
    fn take_mesh_back(&mut self, place: EntryId) {
        if let Some(entry) = self.recency.peek_mut(place) {
            entry.wanted = None;
            if let Some(placement) = entry.gpu.take() {
                self.mesh_pages.release(placement, &mut self.dropped);
            }
        }
    }

    /// Places every entry promoted during recording in the pages of meshes the
    /// ledger has room for, makes those that are new and uploads what was
    /// placed, returning the bytes written (ADR-0466 §1, §3).
    pub(crate) fn prepare_resident_meshes(&mut self, uploads: &mut PageUploads<'_>) -> u64 {
        self.place_wanted_meshes(uploads.ledger);
        let uploaded = self.mesh_pages.prepare(uploads);
        // There was room for every page when the last mesh was placed in it.
        uploaded.unwrap_or_else(|error| {
            tracing::warn!(%error, "a page of path meshes was refused");
            0
        })
    }

    /// What a draw of the mesh at `(slot, generation)` binds, if the slot still
    /// holds that generation and its pages are on the GPU.
    pub(crate) fn resident_mesh(
        &self,
        slot: EntryId,
        generation: Generation,
    ) -> Option<PlacedMesh<'_>> {
        let entry = self.recency.peek(slot)?;
        let placement = entry.gpu.filter(|_| entry.generation == Some(generation))?;
        self.mesh_pages.placed(placement)
    }

    /// Returns the CPU positions and indices for `(slot, generation)` when the
    /// slot still holds that generation, used as the baked fallback when GPU
    /// buffers are absent at flush time (ADR-0466).
    pub(crate) fn cpu_mesh(
        &self,
        slot: EntryId,
        generation: Generation,
    ) -> Option<(&[[f32; 2]], &[u32])> {
        let entry = self.recency.peek(slot)?;
        (entry.generation == Some(generation)).then_some((&entry.vertices, &entry.indices))
    }

    /// Checks that every `(slot, generation)` named by a cached chunk recording
    /// is still live in this cache (ADR-0461 §3, ADR-0466 §2). When all match,
    /// marks each used at the current draw tick and returns `true`; otherwise
    /// returns `false` so the caller re-records the chunk.
    pub(crate) fn retain(
        &mut self,
        refs: impl Iterator<Item = (EntryId, Generation)> + Clone,
    ) -> bool {
        let all_live = refs.clone().all(|(slot, generation)| {
            self.recency
                .peek(slot)
                .is_some_and(|entry| entry.draws_by_place() && entry.generation == Some(generation))
        });
        if !all_live {
            return false;
        }
        for (slot, _) in refs {
            self.touch(slot);
        }
        true
    }

    /// Drops the GPU half of every resident entry while keeping the CPU
    /// geometry intact, so tests can exercise the baked fallback path at flush.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn drop_gpu_meshes_for_test(&mut self) {
        self.pending_resident.clear();
        for &place in &self.entries {
            if let Some(placement) = self.recency.get(place).gpu.take() {
                self.mesh_pages.release(placement, &mut self.dropped);
            }
        }
    }

    /// Count of entries that currently hold a GPU-resident mesh.
    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn resident_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|&&place| {
                self.recency
                    .peek(place)
                    .is_some_and(|entry| entry.gpu.is_some())
            })
            .count()
    }

    /// Takes the entry at `place` out of the cache and answers it. Its
    /// spans on the GPU are lent again, and a page this leaves empty is retired:
    /// work already submitted may still read it.
    fn remove(&mut self, place: EntryId) -> CachedPath {
        let mut removed = self.recency.remove(place);
        if let Ok(occupied) = self.entries.find_entry(removed.hash, |&held| held == place) {
            let _ = occupied.remove();
        }
        self.bytes = self.bytes.saturating_sub(removed.bytes());
        if let Some(placement) = removed.gpu.take() {
            self.mesh_pages.release(placement, &mut self.dropped);
        }
        if let Some(TileFill::Placed { placement, .. }) = removed.tiles.take() {
            self.tile_pages.release(placement, &mut self.dropped);
        }
        if let Some(ptr) = removed.path.commands_ptr() {
            self.ptr_index
                .remove(&(ptr, removed.path.fill_type() as u8, removed.params));
        }
        removed
    }

    /// Keeps a copy of the geometry tessellated for `key`, in place of the
    /// entry that answers it, if one does. A full cache gives it the least
    /// recently used entry's place, and keeps nothing while that entry was used
    /// in this draw or the one before.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
        )
    )]
    pub fn insert(&mut self, key: &TessellationKey<'_>, vertices: &[[f32; 2]], indices: &[u32]) {
        let Some((mut kept_vertices, mut kept_indices)) = self.room_for(key) else {
            return;
        };
        kept_vertices.extend_from_slice(vertices);
        kept_indices.extend_from_slice(indices);
        self.keep(key, (kept_vertices, kept_indices), None);
    }

    /// Room for an entry that answers `key`: the emptied buffers of the
    /// entry it replaces or evicts, or new ones while the cache has entries
    /// to spare. `None` when the cache keeps nothing, or is full of entries
    /// this draw or the one before used.
    fn room_for(&mut self, key: &TessellationKey<'_>) -> Option<GeometryBuffers> {
        if self.max_entries == 0 {
            return None;
        }
        if let Some(replaced) = self.find(key) {
            Some(self.remove(replaced).into_buffers())
        } else if self.recency.len() < self.max_entries {
            Some(GeometryBuffers::default())
        } else {
            self.make_room()
        }
    }

    /// Keeps an entry that answers `key`, in the room [`Self::room_for`]
    /// made, and answers its place.
    fn keep(
        &mut self,
        key: &TessellationKey<'_>,
        (vertices, indices): GeometryBuffers,
        tiles: Option<TileFill>,
    ) -> EntryId {
        let path = key.path.clone();
        if let Some(ptr) = path.commands_ptr() {
            self.ptr_index
                .insert((ptr, path.fill_type() as u8, key.params), key.hash);
        }
        let entry = CachedPath {
            path,
            params: key.params,
            dash: key.dash.cloned(),
            hash: key.hash,
            vertices,
            indices,
            last_used: self.current_frame,
            generation: self.generations.next().ok(),
            last_hit_tick: Some(self.current_frame),
            consecutive_hits: 1,
            wanted: None,
            gpu: None,
            tiles,
        };
        self.bytes = self.bytes.saturating_add(entry.bytes());
        let place = self.recency.push_newest(entry);
        let recency = &self.recency;
        self.entries.insert_unique(key.hash, place, |&held| {
            recency.peek(held).map_or(0, |entry| entry.hash)
        });
        place
    }

    /// Evicts the least recently used entry and answers its buffers; `None`
    /// when this draw or the one before used it, and so every entry, which
    /// costs one look at the list whatever it holds.
    fn make_room(&mut self) -> Option<GeometryBuffers> {
        if self.oldest_used()?.saturating_add(1) >= self.current_frame {
            return None;
        }
        let oldest = self.recency.oldest()?;
        Some(self.remove(oldest).into_buffers())
    }

    /// The draw tick the least recently used entry was last used in.
    fn oldest_used(&self) -> Option<u64> {
        self.recency.peek_oldest().map(|entry| entry.last_used)
    }

    /// Evicts entries last used before `before`, the oldest first, until
    /// `need` bytes are gone, at the cost of what it evicts.
    fn evict_before(&mut self, before: u64, need: u64) -> u64 {
        let held = self.held();
        while held.saturating_sub(self.held()) < need
            && self.oldest_used().is_some_and(|used| used < before)
            && let Some(oldest) = self.recency.oldest()
        {
            self.remove(oldest);
        }
        if self.entries.is_empty() {
            self.release();
        }
        held.saturating_sub(self.held())
    }

    /// Releases transient CPU tiling and meshing scratch while keeping live cached paths.
    pub(crate) fn release_scratch(&mut self) {
        self.tiler = PathTiler::default();
        self.mesh_pages.release_scratch();
    }

    /// Lets the room of an empty cache go.
    fn release(&mut self) {
        self.entries = HashTable::new();
        self.recency.release();
        self.pending_resident = Vec::new();
        self.ptr_index = rustc_hash::FxHashMap::default();
        self.release_scratch();
    }
}

impl<S: BuildHasher> MemoryHolder for PathCache<S> {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.held();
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

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Cache {
            return EvictionResult::default();
        }
        EvictionResult {
            bytes: self.evict_before(before.count(), need),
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

/// The steps to a tile unit at which the points of two fills are told apart,
/// times what the scale stretches a unit by: under a 2000th of a device
/// pixel. The sum that places a path's point rounds, so two paths that differ
/// by a translation are compared from where each starts, to a part of a pixel
/// no draw shows.
const SHAPE_STEPS: f64 = 4096.0;

/// What the points of a path are counted from when its fill is tiles
/// (ADR-0512 §1): its anchor, in steps of [`SHAPE_STEPS`] to a tile unit.
#[derive(Clone, Copy)]
struct ShapeFrom {
    anchor: [f64; 2],
    steps: f64,
}

impl ShapeFrom {
    fn of(path: &Path, scale: TileScale) -> Self {
        Self {
            anchor: contours::anchor(path).to_array(),
            steps: scale.units() * SHAPE_STEPS * scale.stretched(),
        }
    }

    /// A command's variant and how many steps each coordinate of its points
    /// lies from the anchor, unused slots zero. A coordinate that is no
    /// number is its own value, apart from every number.
    fn steps(self, command: PathCommand) -> (u8, [i64; 6]) {
        let (variant, bits) = command_bits(command);
        let mut steps = [0; 6];
        for (index, slot) in steps[..coordinates(variant)].iter_mut().enumerate() {
            let away = (f64::from_bits(bits[index]) - self.anchor[index % 2]) * self.steps;
            *slot = if away.is_finite() {
                away.round() as i64
            } else {
                i64::MIN
            };
        }
        (variant, steps)
    }
}

/// Whether two paths have the same fill rule and, each from its own anchor,
/// the same commands, as the hash of a tile key reads them.
fn same_shape(cached: &Path, drawn: &Path, scale: TileScale) -> bool {
    cached.fill_type() == drawn.fill_type()
        && (cached.shares_commands_with(drawn) || {
            let (cached_from, drawn_from) =
                (ShapeFrom::of(cached, scale), ShapeFrom::of(drawn, scale));
            let (mut cached, mut drawn) = (cached.commands(), drawn.commands());
            cached.len() == drawn.len()
                && cached
                    .by_ref()
                    .zip(drawn.by_ref())
                    .all(|(a, b)| cached_from.steps(a) == drawn_from.steps(b))
        })
}

/// The coordinates the points of a command of `variant` hold, as
/// [`command_bits`] numbers the variants.
fn coordinates(variant: u8) -> usize {
    match variant {
        0 | 1 => 2,
        2 => 4,
        3 => 6,
        _ => 0,
    }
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
    bits[..coordinates(variant)].hash(hasher);
}

#[cfg(test)]
mod tests {
    use std::hash::BuildHasherDefault;

    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::paint::{Paint, Path};

    #[cfg(feature = "testing")]
    use super::PageUploads;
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
        cache.insert(&low_key, &[[0.0, 0.0], [10.0, 0.0], [5.0, 5.0]], &[0, 1, 2]);
        let high_key = cache.key(&high, &paint, 1.0);
        assert!(
            cache.get(&high_key).is_none(),
            "a path is answered with another path's triangles"
        );

        cache.insert(
            &high_key,
            &[[0.0, 0.0], [10.0, 0.0], [5.0, 9.0]],
            &[0, 1, 2],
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

    /// A shape has one set of tiles wherever it starts, found where every key
    /// hashes alike too, and the hit names where the drawn path starts.
    /// Another shape, another fill rule and a path that draws before it
    /// moves, which starts at the origin, each have a set of their own.
    #[test]
    fn a_shape_has_one_set_of_tiles_wherever_it_starts() {
        use flui_painting::paint::PathFillType;

        use crate::record::path_tiles::TileScale;

        let mut cache = PathCache::with_hasher(8, BuildHasherDefault::<OneBucket>::default());
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).expect("the scale of no transform");
        let wedge = |x: f64, y: f64, apex: f64| {
            let mut path = Path::new();
            path.move_to(Point::new(x, y));
            path.line_to(Point::new(x + 30.0, y + 4.0));
            path.line_to(Point::new(x + 8.0, y + apex));
            path.close();
            path
        };
        let first = cache
            .tiles(&wedge(3.0, 4.0, 40.0), &Paint::default(), scale, 1.0)
            .expect("tiles");
        assert_eq!(first.anchor, [3.0, 4.0]);
        let moved = cache
            .tiles(&wedge(1000.37, -52.9, 40.0), &Paint::default(), scale, 1.0)
            .expect("tiles");
        assert!(
            moved.slot == first.slot && moved.generation == first.generation,
            "the shape is found where it was moved to"
        );
        assert_eq!(moved.anchor, [1000.37, -52.9]);

        let taller = cache
            .tiles(&wedge(3.0, 4.0, 41.0), &Paint::default(), scale, 1.0)
            .expect("tiles");
        assert!(taller.slot != first.slot, "another shape");
        let mut ruled = wedge(3.0, 4.0, 40.0);
        ruled.set_fill_type(PathFillType::EvenOdd);
        let ruled = cache
            .tiles(&ruled, &Paint::default(), scale, 1.0)
            .expect("tiles");
        assert!(ruled.slot != first.slot, "another fill rule");

        let from_origin = |x: f64, y: f64| {
            let mut path = Path::new();
            path.line_to(Point::new(x, y));
            path.line_to(Point::new(x + 8.0, y + 40.0));
            path.close();
            path
        };
        let near = cache
            .tiles(&from_origin(30.0, 4.0), &Paint::default(), scale, 1.0)
            .expect("tiles");
        let far = cache
            .tiles(&from_origin(60.0, 8.0), &Paint::default(), scale, 1.0)
            .expect("tiles");
        assert!(near.slot != far.slot, "each starts at the origin");
        assert_eq!(far.anchor, [0.0, 0.0]);
        assert_eq!(cache.len(), 5);
    }

    /// A pixel adds up every piece of its tile, so tiles four times as wide, which list as many pieces
    /// for a square of four times the side, cost sixteen times as much (ADR-0515 §1).
    ///
    /// Red-check: price a piece alike whatever its tile.
    /// ```diff
    /// src/record/path_cache.rs
    /// -                }) => f64::from(placement.pieces()) * f64::from(2 * doublings).exp2(),
    /// +                }) => f64::from(placement.pieces()) * f64::from(0 * doublings).exp2(),
    /// ```
    #[test]
    fn the_pieces_of_doubled_tiles_cost_what_their_pixels_add_up() {
        use crate::record::path_tiles::TileScale;

        let mut cache = PathCache::with_hasher(8, BuildHasherDefault::<OneBucket>::default());
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).expect("the scale of no transform");
        let mut cost = |side: f64| {
            let mut path = Path::new();
            path.move_to(Point::new(0.0, 0.0));
            path.line_to(Point::new(side, 0.3));
            path.line_to(Point::new(side, side));
            path.line_to(Point::new(0.4, side));
            path.close();
            let hit = cache
                .tiles(&path, &Paint::default(), scale, 1.0)
                .expect("tiles");
            cache.tile_cost(hit.slot, hit.generation)
        };
        // 750 tiles a side, and 3000, too many for a grid, doubled twice.
        let (one, four_times) = (cost(3000.0), cost(12_000.0));
        let ratio = four_times / one;
        assert!((14.0..18.0).contains(&ratio), "{one} and {four_times}");
    }

    #[test]
    fn fills_a_stretch_tells_apart_have_tiles_of_their_own() {
        use crate::record::path_tiles::TileScale;

        let mut cache = PathCache::with_hasher(8, BuildHasherDefault::<OneBucket>::default());
        let wedge = |apex: f64| {
            let mut path = Path::new();
            path.move_to(Point::new(3.0, 4.0));
            path.line_to(Point::new(33.0, 8.0));
            path.line_to(Point::new(3.0 + apex, 44.0));
            path.close();
            path
        };
        // A unit of the path is a thousand device pixels along x: the two
        // apexes lie a tenth of a pixel apart.
        let stretched = TileScale::of([1000.0, 0.0, 0.0, 1.0]).expect("a stretch within bounds");
        let first = cache
            .tiles(&wedge(8.0), &Paint::default(), stretched, 1.0)
            .expect("tiles");
        let other = cache
            .tiles(&wedge(8.0001), &Paint::default(), stretched, 1.0)
            .expect("tiles");
        assert!(
            other.slot != first.slot,
            "a tenth of a pixel is another shape"
        );

        // At rest they lie a 10000th of a pixel apart, which no draw shows.
        let rest = TileScale::of([1.0, 0.0, 0.0, 1.0]).expect("the scale of no transform");
        let first = cache
            .tiles(&wedge(8.0), &Paint::default(), rest, 1.0)
            .expect("tiles");
        let other = cache
            .tiles(&wedge(8.0001), &Paint::default(), rest, 1.0)
            .expect("tiles");
        assert!(other.slot == first.slot, "one shape at rest");
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn an_equal_path_built_apart_hits() {
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let mut drawn = Path::new();
        drawn.add_rect(Rect::from_ltrb(0.0, 0.0, 4.0, 4.0));
        let key = cache.key(&drawn, &paint, 1.0);
        cache.insert(&key, &[[0.0, 0.0]], &[0]);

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
        cache.insert(&cache.key(&path, &paint, 0.005), &vertices, &indices);
        assert!(
            cache.get(&cache.key(&path, &paint, 0.0149)).is_none(),
            "a path at scale 0.0149 reuses the flattening made at 0.005"
        );
        assert!(cache.get(&cache.key(&path, &paint, 0.0051)).is_some());

        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &paint, 300.0), &vertices, &indices);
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
        cache.insert(&cache.key(&path, &solid, 1.0), &vertices, &indices);
        let four_two = dashed(vec![4.0, 2.0], 0.0);
        assert!(
            cache.get(&cache.key(&path, &four_two, 1.0)).is_none(),
            "a dashed stroke is answered with the solid stroke's triangles"
        );
        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &four_two, 1.0), &vertices, &indices);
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
        cache.insert(&cache.key(&path, &fill, 1.0), &vertices, &indices);
        let mut dashed_fill = fill.clone();
        dashed_fill.dash_pattern = Some(DashPattern::new(vec![4.0, 2.0], 0.0));
        dashed_fill.stroke_width = 7.0;
        assert!(cache.get(&cache.key(&path, &dashed_fill, 1.0)).is_some());

        // A hairline is a device pixel at its exact scale; a wide stroke shares
        // its bucket.
        let hairline = Paint::stroke(Color::WHITE, 0.0);
        let (vertices, indices) = geometry();
        cache.insert(&cache.key(&path, &hairline, 1.0), &vertices, &indices);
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
        cache.insert(&k1, &verts, &idxs);
        draws.next(&mut cache);
        let k2 = cache.key(&p2, &paint, 1.0);
        cache.insert(&k2, &verts, &idxs);
        assert_eq!((cache.len(), cache.bytes()), (2, 112));

        // Touch p1 so p2 becomes least recently used.
        draws.next(&mut cache);
        assert!(cache.get(&cache.key(&p1, &paint, 1.0)).is_some());

        // Inserting p3 (56 bytes) goes over 120 bytes; the pass evicts p2.
        let k3 = cache.key(&p3, &paint, 1.0);
        cache.insert(&k3, &verts, &idxs);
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
        cache.insert(&kh, &[[0.0, 0.0]; 32], &[0_u32; 32]);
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
        cache.insert(&cache.key(&replaced, &paint, 1.0), &vertices, &indices);
        let (vertices, indices) = geometry(2);
        cache.insert(&cache.key(&neighbour, &paint, 1.0), &vertices, &indices);
        assert_eq!((cache.len(), cache.bytes()), (2, 2 * bytes_of(2)));

        // Replaced in place: the old geometry's bytes leave, the new ones come.
        let (vertices, indices) = geometry(5);
        cache.insert(&cache.key(&replaced, &paint, 1.0), &vertices, &indices);
        assert_eq!((cache.len(), cache.bytes()), (2, bytes_of(2) + bytes_of(5)));
        assert_eq!(
            cache
                .get(&cache.key(&replaced, &paint, 1.0))
                .map(|(vertices, _)| vertices.len()),
            Some(5)
        );

        // Replaced by larger geometry: the bytes follow, the neighbour stays.
        let (vertices, indices) = geometry(21);
        cache.insert(&cache.key(&replaced, &paint, 1.0), &vertices, &indices);
        assert_eq!(
            (cache.len(), cache.bytes()),
            (2, bytes_of(2) + bytes_of(21))
        );

        // An entry left unused for the idle threshold retires with its bytes,
        // while one used meanwhile keeps them.
        draws.next(&mut cache);
        let (vertices, indices) = geometry(3);
        cache.insert(&cache.key(&replaced, &paint, 1.0), &vertices, &indices);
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
        cache.insert(&cache.key(&path, &paint, 1.0), &verts, &indices);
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
            &[[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES - 1],
            &[0_u32, 1, 2],
        );
        cache.insert(
            &cache.key(&exact, &paint, 1.0),
            &[[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES],
            &[0_u32, 1, 2],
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

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut ledger = MemoryLedger::new(None);
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        let verts = vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES];
        let indices = vec![0_u32, 1, 2];
        let cpu_bytes = verts.len() * 8 + indices.len() * 4;

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(&cache.key(&path, &paint, 1.0), &verts, &indices);
        assert_eq!(cache.bytes(), cpu_bytes);

        cache.begin_draw(DrawTick::from_count(2));
        let SolidPathHit::Resident {
            slot, generation, ..
        } = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("promoted")
        else {
            panic!("expected resident promotion on second consecutive tick");
        };
        let uploaded = cache.prepare_resident_meshes(&mut PageUploads {
            device: &device,
            queue: &queue,
            ledger: &mut ledger,
        });
        assert_eq!(uploaded, cpu_bytes as u64);
        assert_eq!(cache.resident_count(), 1);
        // The first pages: 4096 positions and 8192 indices.
        assert_eq!(
            cache.held(),
            cpu_bytes as u64 + 4096 * 8 + 8192 * 4,
            "the ledger counts the CPU half and the pages of the GPU half"
        );
        assert!(cache.retain(std::iter::once((slot, generation))));

        // Replacing in place drops the GPU half, retires its bytes, and mints a
        // fresh generation.
        cache.insert(&cache.key(&path, &paint, 1.0), &verts, &indices);
        assert_eq!(cache.resident_count(), 0);
        assert_eq!(cache.held(), cpu_bytes as u64, "the pages went with it");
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

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let path = triangle(5.0);
        let verts = vec![[0.0_f32, 0.0]; RESIDENT_MESH_VERTICES * 2];
        let indices = vec![0_u32, 1, 2];
        let gpu_bytes = (verts.len() * 8 + indices.len() * 4) as u64;

        cache.begin_draw(DrawTick::from_count(1));
        cache.insert(&cache.key(&path, &paint, 1.0), &verts, &indices);

        cache.begin_draw(DrawTick::from_count(2));
        let hit = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("promoted on tick 2");
        assert!(matches!(hit, SolidPathHit::Resident { .. }));

        // A hard limit of 40 000 bytes has room for the page of positions and
        // not for that of indices: neither is made.
        let mut tight_ledger = MemoryLedger::new(Some(10_000));
        assert_eq!(
            cache.prepare_resident_meshes(&mut PageUploads {
                device: &device,
                queue: &queue,
                ledger: &mut tight_ledger,
            }),
            0
        );
        assert_eq!(cache.resident_count(), 0);
        assert_eq!(cache.mesh_pages.bytes(), 0, "nothing stays placed");

        // Next consecutive tick with headroom: `get_for_solid` re-marks
        // `wanted = true` and queues promotion again; prepare succeeds.
        cache.begin_draw(DrawTick::from_count(3));
        let retry_hit = cache
            .get_for_solid(&cache.key(&path, &paint, 1.0))
            .expect("retries promotion on tick 3");
        assert!(matches!(retry_hit, SolidPathHit::Resident { .. }));

        let mut roomy_ledger = MemoryLedger::new(None);
        assert_eq!(
            cache.prepare_resident_meshes(&mut PageUploads {
                device: &device,
                queue: &queue,
                ledger: &mut roomy_ledger,
            }),
            gpu_bytes
        );
        assert_eq!(cache.resident_count(), 1);
    }

    /// Fills there is no room for take none from a mesh that waited since the
    /// recording: it is placed once they are refused.
    #[cfg(feature = "testing")]
    #[test]
    fn refused_fills_leave_the_room_to_a_mesh_that_waited() {
        use super::RESIDENT_MESH_VERTICES;
        use crate::resources::memory::DrawTick;

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        // Room for a page of positions of 32 KiB and one of 64, and their indices.
        let mut ledger = MemoryLedger::new(Some(40_000));
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let waiting = triangle(4.0);
        cache.begin_draw(DrawTick::from_count(1));
        let shapes = [
            (triangle(5.0), 4000),
            (triangle(6.0), 12_000),
            (waiting.clone(), RESIDENT_MESH_VERTICES),
        ];
        for (path, vertices) in &shapes {
            let key = cache.key(path, &paint, 1.0);
            cache.insert(&key, &vec![[0.0; 2]; *vertices], &[0, 1, 2]);
        }
        cache.begin_draw(DrawTick::from_count(2));
        let hit = cache.get_for_solid(&cache.key(&waiting, &paint, 1.0));
        assert!(hit.is_some());
        let fills: Vec<_> = (cache.entries.iter().copied())
            .filter(|&place| {
                cache
                    .recency
                    .peek(place)
                    .is_some_and(|it| it.wanted.is_none())
            })
            .collect();
        assert_eq!(fills.len(), 2);

        let mut uploads = PageUploads {
            device: &device,
            queue: &queue,
            ledger: &mut ledger,
        };
        let kept = cache.keep_tile_meshes_on_gpu(fills.iter().copied(), &mut uploads);
        assert_eq!(kept, None);
        assert_eq!(cache.mesh_pages.bytes(), 0, "nothing of them stays placed");
        assert!(cache.prepare_resident_meshes(&mut uploads) > 0);
        assert_eq!(cache.resident_count(), 1);
    }

    /// A mesh there is no room for leaves the room to those that wait beside it.
    #[cfg(feature = "testing")]
    #[test]
    fn a_refused_mesh_takes_no_other_with_it() {
        use super::RESIDENT_MESH_VERTICES;
        use crate::resources::memory::DrawTick;

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        // Room for the first pair of pages, 64 KiB, and not for a page of 20 000 positions.
        let mut ledger = MemoryLedger::new(Some(20_000));
        let mut cache = PathCache::new(8);
        let paint = Paint::default();
        let shapes = [
            (triangle(4.0), RESIDENT_MESH_VERTICES),
            (triangle(5.0), 20_000),
            (triangle(6.0), RESIDENT_MESH_VERTICES),
        ];
        cache.begin_draw(DrawTick::from_count(1));
        for (path, vertices) in &shapes {
            let key = cache.key(path, &paint, 1.0);
            cache.insert(&key, &vec![[0.0; 2]; *vertices], &[0, 1, 2]);
        }
        cache.begin_draw(DrawTick::from_count(2));
        for (path, _) in &shapes {
            assert!(cache.get_for_solid(&cache.key(path, &paint, 1.0)).is_some());
        }
        let uploaded = cache.prepare_resident_meshes(&mut PageUploads {
            device: &device,
            queue: &queue,
            ledger: &mut ledger,
        });
        assert_eq!(cache.resident_count(), 2);
        assert_eq!(uploaded, 2 * (RESIDENT_MESH_VERTICES as u64 * 8 + 3 * 4));
    }

    /// Two meshes share a pair of pages: the second one's indices count from
    /// where its positions start, and the first one's going leaves it in place.
    #[cfg(feature = "testing")]
    #[test]
    fn meshes_share_their_pages() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut ledger = MemoryLedger::new(None);
        let mut pages = super::MeshPages::default();
        let mut dropped = super::DroppedBytes::default();
        let positions = [[0.0_f32; 2]; 5];
        let first = pages.place(&positions, &[0, 1, 2], &mut dropped);
        let first = first.expect("a page holds five positions");
        let second = pages.place(&positions, &[2, 3, 4, 0, 1, 2], &mut dropped);
        let second = second.expect("the same page holds ten");
        assert_eq!(pages.moved, [7, 8, 9, 5, 6, 7]);
        assert!(pages.placed(first).is_none(), "no page is made yet");
        let uploaded = pages.prepare(&mut PageUploads {
            device: &device,
            queue: &queue,
            ledger: &mut ledger,
        });
        assert_eq!(uploaded.expect("room"), 2 * 5 * 8 + 9 * 4);
        let on_gpu = pages.placed(first).expect("on the GPU");
        let beside = pages.placed(second).expect("on the GPU");
        assert_eq!((on_gpu.drawn, beside.drawn), (0..3, 3..9));
        assert_eq!(on_gpu.pages, beside.pages);

        let held = pages.bytes();
        pages.release(first, &mut dropped);
        assert_eq!(pages.bytes(), held);
        assert!(pages.placed(second).is_some());
        pages.release(second, &mut dropped);
        assert_eq!(pages.bytes(), 0);
    }

    /// A mesh whose indices fill more than a page takes no page for its positions.
    #[test]
    fn a_mesh_no_page_holds_leaves_nothing_placed() {
        let mut pages = super::MeshPages::default();
        let mut dropped = super::DroppedBytes::default();
        let past = crate::record::gpu_pages::ShelfContents::Indices.largest_capacity() as usize + 1;
        let refused = pages.place(&[[0.0; 2]; 3], &vec![0; past], &mut dropped);
        assert!(refused.is_none());
        assert_eq!((pages.bytes(), pages.to_make()), (0, 0));
        assert_eq!(pages.free_bytes(), 0);

        let mesh = pages.place(&[[0.0; 2]; 3], &[0, 1, 2], &mut dropped);
        assert!(mesh.is_some());
        assert_eq!(pages.to_make(), 4096 * 8 + 8192 * 4);
        assert_eq!(pages.free_bytes(), pages.to_make() - 3 * 8 - 3 * 4);
    }

    /// An entry that took the place of one waiting for the GPU does not go
    /// there in its stead.
    #[cfg(feature = "testing")]
    #[test]
    fn an_evicted_mesh_leaves_its_turn_to_no_other() {
        use super::RESIDENT_MESH_VERTICES;
        use crate::resources::memory::DrawTick;

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut ledger = MemoryLedger::new(None);
        let mut cache = PathCache::new(1);
        let paint = Paint::default();
        let (waits, comes) = (triangle(5.0), triangle(6.0));
        cache.begin_draw(DrawTick::from_count(1));
        let key = cache.key(&waits, &paint, 1.0);
        cache.insert(&key, &[[0.0; 2]; RESIDENT_MESH_VERTICES], &[0, 1, 2]);
        cache.begin_draw(DrawTick::from_count(2));
        assert!(cache.get_for_solid(&key).is_some());
        cache.begin_draw(DrawTick::from_count(4));
        let key = cache.key(&comes, &paint, 1.0);
        cache.insert(&key, &[[0.0; 2]; 3], &[0, 1, 2]);
        assert!(cache.find(&key).is_some(), "it took the only place");
        let uploaded = cache.prepare_resident_meshes(&mut PageUploads {
            device: &device,
            queue: &queue,
            ledger: &mut ledger,
        });
        assert_eq!((uploaded, cache.resident_count()), (0, 0));
    }

    /// The triangle each `apex` names, looked up and, on a miss, inserted, as
    /// a draw of it does; answers how many hit.
    fn draw_each(cache: &mut PathCache, paths: &[Path]) -> usize {
        let paint = Paint::default();
        let mut hits = 0;
        for path in paths {
            let key = cache.key(path, &paint, 1.0);
            if cache.get(&key).is_some() {
                hits += 1;
            } else {
                cache.insert(&key, &[[0.0, 0.0]], &[0]);
            }
        }
        hits
    }

    /// A scene of more paths than the cache holds, drawn the same every
    /// frame, hits on every entry the cache has room for, where evicting the
    /// least recently used entry for each miss hits on none. Refusing an
    /// insert reads the oldest entry and walks nothing.
    #[test]
    fn a_scene_larger_than_the_cache_keeps_hitting_on_what_it_holds() {
        const HELD: usize = 64;
        let paths: Vec<Path> = (0..HELD + 16).map(|n| triangle(1.0 + n as f64)).collect();
        let mut draws = Draws::new();
        let mut cache = PathCache::new(HELD);
        draws.next(&mut cache);
        assert_eq!(draw_each(&mut cache, &paths), 0, "the first frame is cold");
        for frame in 0..4 {
            draws.next(&mut cache);
            assert_eq!(draw_each(&mut cache, &paths), HELD, "frame {frame}");
        }

        let _ = cache.recency.take_visits();
        let paint = Paint::default();
        let refused = cache.key(&paths[HELD], &paint, 1.0);
        cache.insert(&refused, &[[0.0, 0.0]], &[0]);
        assert_eq!(cache.recency.take_visits(), 0, "a refusal walks no entry");
        assert_eq!(cache.len(), HELD);
    }

    /// Once the scene changes, the entries it left give way: they are older
    /// than the previous draw from the second frame on.
    #[test]
    fn a_new_scene_takes_the_entries_the_old_one_left() {
        let old: Vec<Path> = (0..8).map(|n| triangle(1.0 + f64::from(n))).collect();
        let new: Vec<Path> = (0..8).map(|n| triangle(101.0 + f64::from(n))).collect();
        let mut draws = Draws::new();
        let mut cache = PathCache::new(8);
        draws.next(&mut cache);
        draw_each(&mut cache, &old);

        let hits: [usize; 3] = std::array::from_fn(|_| {
            draws.next(&mut cache);
            draw_each(&mut cache, &new)
        });
        assert_eq!(hits, [0, 0, 8], "refused, then kept, then hit");
        assert_eq!(cache.len(), 8);
    }

    /// An insert into a full cache gives the evicted entry's buffers to the
    /// entry that takes its place, unless they are too large to keep.
    #[test]
    fn an_insert_into_a_full_cache_reuses_the_evicted_buffers() {
        use super::{MAX_RECYCLED_INDICES, MAX_RECYCLED_VERTICES};

        let paint = Paint::default();
        for (vertices, indices, reused) in [
            (MAX_RECYCLED_VERTICES, MAX_RECYCLED_INDICES, true),
            (MAX_RECYCLED_VERTICES + 1, 3, false),
            (3, MAX_RECYCLED_INDICES + 1, false),
        ] {
            let mut draws = Draws::new();
            let mut cache = PathCache::new(1);
            let (evicted, kept) = (triangle(2.0), triangle(4.0));
            cache.insert(
                &cache.key(&evicted, &paint, 1.0),
                &vec![[0.0, 0.0]; vertices],
                &vec![0; indices],
            );
            draws.next(&mut cache);
            draws.next(&mut cache);

            let key = cache.key(&kept, &paint, 1.0);
            cache.insert(&key, &[[1.0, 2.0]; 3], &[0, 1, 2]);
            let place = cache.find(&key).expect("the new path is cached");
            let entry = cache.recency.get(place);
            assert_eq!(entry.vertices, [[1.0, 2.0]; 3]);
            assert_eq!(entry.indices, [0, 1, 2]);
            assert_eq!(
                entry.vertices.capacity() >= vertices && entry.indices.capacity() >= indices,
                reused,
                "{vertices} vertices and {indices} indices"
            );
            assert_eq!((cache.len(), cache.bytes()), (1, 3 * 8 + 3 * 4));
        }
    }
}
