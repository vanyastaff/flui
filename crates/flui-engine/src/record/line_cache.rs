//! The points of line meshes on the GPU: each mesh a frame draws has a stretch of a page of
//! points, placed at its first draw and kept between frames. The outline of an area mesh has one of
//! a page of indices too, for the triangles between its points.
//!
//! A mesh never changes, so its address names what it holds; the cache keeps a weak hold on it,
//! and no other mesh takes the address while that stands. The width, the colour and the transform
//! are the draw's, so none of them is part of the key.

use std::ops::Range;

use flui_foundation::MemoryHolderKind;
use flui_painting::{LineMesh, WeakLineMesh};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::gpu_pages::{self, PageGpu, PageUploads, Shelf, ShelfContents, Span};
use crate::resources::{
    generation::{Generation, GenerationMint},
    memory::{DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder},
    recency::{EntryId, RecencyList},
};

/// The draws a mesh stays on the GPU after its last: two seconds at 60 frames a second.
const DRAWS_KEPT: u64 = 120;

/// The points and triangles of a mesh on their way to the GPU or there.
#[derive(Debug)]
struct MeshUpload {
    mesh: WeakLineMesh,
    address: usize,
    span: Span,
    /// Where the lengths along the lines are, once a pattern was drawn by them.
    lengths: Option<Span>,
    triangles: Option<Span>,
    generation: Generation,
    last_used: DrawTick,
}

/// Where the points of a mesh are, as a recorded draw keeps it: [`LineCache::placed`] tells what
/// the slot holds now from what it held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinePlace {
    pub(crate) slot: EntryId,
    pub(crate) generation: Generation,
}

/// The meshes on the GPU, from the least to the most recently drawn.
#[derive(Debug)]
pub(crate) struct LineCache {
    recency: RecencyList<MeshUpload>,
    by_address: FxHashMap<usize, EntryId>,
    points: Shelf,
    triangles: Shelf,
    generations: GenerationMint,
    now: DrawTick,
    /// The bytes of pages dropped since the last report.
    dropped: DroppedBytes,
}

impl LineCache {
    pub(crate) fn new() -> Self {
        Self {
            recency: RecencyList::new(),
            by_address: FxHashMap::default(),
            points: Shelf::new(ShelfContents::Points),
            triangles: Shelf::new(ShelfContents::Indices),
            generations: GenerationMint::default(),
            now: DrawTick::from_count(0),
            dropped: DroppedBytes::default(),
        }
    }

    /// The place of the points of `mesh`, which has some; given now unless it has one. `None`
    /// where no page can take them.
    pub(crate) fn place(&mut self, mesh: &LineMesh) -> Option<LinePlace> {
        let address = mesh.address();
        if let Some(&slot) = self.by_address.get(&address) {
            let mesh_upload = self.recency.touch(slot);
            mesh_upload.last_used = self.now;
            return Some(LinePlace {
                slot,
                generation: mesh_upload.generation,
            });
        }
        let generation = self.generations.next().ok()?;
        let span = self.points.place(bytemuck::cast_slice(mesh.points()))?;
        let triangles = if mesh.triangles().is_empty() {
            None
        } else {
            let placed = (self.triangles).place(bytemuck::cast_slice(mesh.triangles()));
            if placed.is_none() {
                self.points.release(span, &mut self.dropped);
                return None;
            }
            placed
        };
        let slot = self.recency.push_newest(MeshUpload {
            mesh: mesh.downgrade(),
            address,
            span,
            lengths: None,
            triangles,
            generation,
            last_used: self.now,
        });
        self.by_address.insert(address, slot);
        Some(LinePlace { slot, generation })
    }

    /// [`Self::place`] of a mesh a pattern is drawn along, with a place for the lengths along its lines
    /// too. A mesh that has its own keeps it, so a recording of the whole lines stands.
    pub(crate) fn place_with_lengths(&mut self, mesh: &LineMesh) -> Option<LinePlace> {
        let place = self.place(mesh)?;
        let mesh_upload = self.recency.touch(place.slot);
        if mesh_upload.lengths.is_none() {
            mesh_upload.lengths = Some((self.points).place(bytemuck::cast_slice(mesh.lengths()))?);
        }
        Some(place)
    }

    /// Whether each of `places` still holds what it held; where all do, they are drawn in this
    /// frame as [`Self::place`] would have them.
    pub(crate) fn retain(&mut self, places: impl Iterator<Item = LinePlace> + Clone) -> bool {
        let holds = |place: LinePlace| {
            (self.recency.peek(place.slot))
                .is_some_and(|mesh_upload| mesh_upload.generation == place.generation)
        };
        if !places.clone().all(holds) {
            return false;
        }
        for place in places {
            self.recency.touch(place.slot).last_used = self.now;
        }
        true
    }

    /// Makes the pages placed in since the last call and uploads what was placed, returning the
    /// bytes written.
    ///
    /// # Errors
    ///
    /// The ledger refuses the frame when a new page would pass its hard limit. What was placed
    /// waits for the next call.
    pub(crate) fn prepare(&mut self, uploads: &mut PageUploads<'_>) -> crate::error::Result<u64> {
        let points =
            (self.points).prepare(uploads, "line mesh page bytes", |device, capacity| {
                gpu_pages::buffer(device, ShelfContents::Points, capacity)
            })?;
        let resource = "area mesh page bytes";
        let triangles = (self.triangles).prepare(uploads, resource, |device, capacity| {
            gpu_pages::buffer(device, ShelfContents::Indices, capacity)
        })?;
        Ok(points + triangles)
    }

    /// The buffer that holds the points at `place` and which of its elements they are; `None` once
    /// the slot holds others or none, or before [`Self::prepare`].
    pub(crate) fn placed(&self, place: LinePlace) -> Option<(&wgpu::Buffer, Range<u32>)> {
        let mesh_upload = self.at(place)?;
        on_page(&self.points, mesh_upload.span)
    }

    /// [`Self::placed`] of the lengths along the lines, one for each point; `None` where no pattern was
    /// drawn by them.
    pub(crate) fn placed_lengths(&self, place: LinePlace) -> Option<(&wgpu::Buffer, Range<u32>)> {
        on_page(&self.points, self.at(place)?.lengths?)
    }

    /// [`Self::placed`] of the indices of the triangles at `place`, which count from the first of its
    /// points; `None` where it has none too.
    pub(crate) fn placed_triangles(&self, place: LinePlace) -> Option<(&wgpu::Buffer, Range<u32>)> {
        on_page(&self.triangles, self.at(place)?.triangles?)
    }

    fn at(&self, place: LinePlace) -> Option<&MeshUpload> {
        (self.recency.peek(place.slot))
            .filter(|mesh_upload| mesh_upload.generation == place.generation)
    }

    fn held(&self) -> u64 {
        let entries = self.recency.len() * RecencyList::<MeshUpload>::NODE_BYTES;
        (self.points.bytes())
            .saturating_add(self.triangles.bytes())
            .saturating_add(entries as u64)
    }

    fn remove(&mut self, slot: EntryId) {
        let mesh_upload = self.recency.remove(slot);
        self.by_address.remove(&mesh_upload.address);
        self.points.release(mesh_upload.span, &mut self.dropped);
        if let Some(lengths) = mesh_upload.lengths {
            self.points.release(lengths, &mut self.dropped);
        }
        if let Some(triangles) = mesh_upload.triangles {
            self.triangles.release(triangles, &mut self.dropped);
        }
    }
}

/// The page of `shelf` that `span` lies in, and where in it.
fn on_page(shelf: &Shelf, span: Span) -> Option<(&wgpu::Buffer, Range<u32>)> {
    match shelf.gpu(span)? {
        PageGpu::Buffer(buffer) => Some((buffer, span.range())),
        PageGpu::Sheet { .. } => None,
    }
}

impl MemoryHolder for LineCache {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        report.held(
            MemoryHolderKind::LineMeshes,
            MemoryClass::Cache,
            self.held(),
        );
        report.dropped(MemoryHolderKind::LineMeshes, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
        // A mesh nobody holds is drawn no more, wherever it stands among the others. There are as
        // many as an application has pictures of lines, not as many as they have segments.
        let is_gone = |slot: &EntryId| {
            (self.recency.peek(*slot)).is_some_and(|mesh_upload| mesh_upload.mesh.is_gone())
        };
        let gone: SmallVec<[EntryId; 8]> = (self.by_address.values().copied())
            .filter(is_gone)
            .collect();
        for slot in gone {
            self.remove(slot);
        }
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        let oldest = self.recency.peek_oldest()?.last_used;
        (oldest < now).then_some(oldest)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Cache {
            return EvictionResult::default();
        }
        let held = self.held();
        while held.saturating_sub(self.held()) < need
            && (self.recency.peek_oldest())
                .is_some_and(|mesh_upload| mesh_upload.last_used < before)
            && let Some(oldest) = self.recency.oldest()
        {
            self.remove(oldest);
        }
        if self.recency.len() == 0 {
            self.recency.release();
            self.by_address = FxHashMap::default();
        }
        EvictionResult {
            bytes: held.saturating_sub(self.held()),
        }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Cache).then_some(DRAWS_KEPT)
    }
}
