//! Where the tiles of cached paths live on the GPU: pages of pieces, of
//! vertices and of indices, each lent out in spans.
//!
//! A page is made at one size and never grows or moves, so a path's spans
//! stay where they were placed for as long as its cache entry lives and a
//! recorded draw can name them. A page nothing is placed in is dropped.

use std::ops::Range;

use rustc_hash::FxHashMap;

use super::{PathTiles, TileSegment, TileVertex};
use crate::resources::memory::{DroppedBytes, MemoryClass, MemoryLedger};

/// The width of a page's sheet of pieces, in texels: `SHEET_WIDTH_SHIFT` and
/// `SHEET_WIDTH_MASK` of `path_tiles.wgsl` say the same.
pub(crate) const SHEET_WIDTH: u32 = 1024;

/// How often the pages of a shelf double before they stay at one size.
const DOUBLINGS: u32 = 7;

/// The most pages a shelf may have: what a [`Span`] can name.
const MAX_PAGES: usize = u16::MAX as usize;

/// The free stretches of a page: in order, apart, no two touching.
#[derive(Debug)]
struct Spans {
    free: Vec<Range<u32>>,
    capacity: u32,
}

impl Spans {
    fn new(capacity: u32) -> Self {
        Self {
            #[expect(
                clippy::single_range_in_vec_init,
                reason = "one free span, which is the whole page"
            )]
            free: vec![0..capacity],
            capacity,
        }
    }

    /// The start of `len` elements taken from the first stretch that has
    /// them.
    fn take(&mut self, len: u32) -> Option<u32> {
        let at = self
            .free
            .iter()
            .position(|free| free.end - free.start >= len)?;
        let free = &mut self.free[at];
        let start = free.start;
        free.start += len;
        if free.start == free.end {
            self.free.remove(at);
        }
        Some(start)
    }

    /// Gives back a stretch [`Self::take`] lent.
    fn give(&mut self, span: Range<u32>) {
        if span.start == span.end {
            return;
        }
        let at = self.free.partition_point(|free| free.start < span.start);
        let before = at > 0 && self.free[at - 1].end == span.start;
        let after = self.free.get(at).is_some_and(|free| free.start == span.end);
        match (before, after) {
            (true, true) => {
                self.free[at - 1].end = self.free[at].end;
                self.free.remove(at);
            }
            (true, false) => self.free[at - 1].end = span.end,
            (false, true) => self.free[at].start = span.start,
            (false, false) => self.free.insert(at, span),
        }
    }

    /// Whether nothing is lent.
    fn is_unused(&self) -> bool {
        self.free.len() == 1 && self.free[0] == (0..self.capacity)
    }
}

/// The most pieces one fill may place: what the largest sheet holds.
pub(crate) const LARGEST_SHEET: usize = Held::Pieces.largest_capacity() as usize;

/// What the pages of one shelf hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Pieces,
    Vertices,
    Indices,
}

impl Held {
    /// The bytes of one element.
    const fn each(self) -> u32 {
        match self {
            Self::Pieces => size_of::<TileSegment>() as u32,
            Self::Vertices => size_of::<TileVertex>() as u32,
            Self::Indices => size_of::<u32>() as u32,
        }
    }

    /// The elements of a shelf's first page: 32 to 64 kB, what a handful of
    /// icons take.
    const fn first_capacity(self) -> u32 {
        match self {
            Self::Pieces => 2 * SHEET_WIDTH,
            Self::Vertices => 4096,
            Self::Indices => 8192,
        }
    }

    /// The elements of the largest page, which is also the most one path
    /// may place.
    const fn largest_capacity(self) -> u32 {
        self.first_capacity() << DOUBLINGS
    }

    /// The capacity of a page that holds `len` elements, made when the shelf
    /// already has `pages`; `None` when no page may hold that many.
    fn capacity_for(self, len: u32, pages: usize) -> Option<u32> {
        let largest = self.largest_capacity();
        if len > largest {
            return None;
        }
        let step = u32::try_from(pages).unwrap_or(u32::MAX).min(DOUBLINGS);
        let wanted = (self.first_capacity() << step).max(len);
        Some(match self {
            // A sheet is whole rows.
            Self::Pieces => wanted.next_multiple_of(SHEET_WIDTH),
            Self::Vertices | Self::Indices => wanted,
        })
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Pieces => "Path Tile Pieces",
            Self::Vertices => "Path Tile Vertices",
            Self::Indices => "Path Tile Indices",
        }
    }
}

/// The GPU object of a page.
#[derive(Debug)]
enum PageGpu {
    /// A sheet of pieces and the group that binds it.
    Sheet {
        texture: wgpu::Texture,
        bound: wgpu::BindGroup,
    },
    Buffer(wgpu::Buffer),
}

#[derive(Debug)]
struct Page {
    spans: Spans,
    /// Made by the first [`TilePages::prepare`] after the page's first
    /// placement.
    gpu: Option<PageGpu>,
    /// The bytes of each span placed since the last upload, by where the span
    /// starts. A span given back takes its bytes along, so a page that no frame
    /// uploads holds the bytes of what is lent and no more.
    staged: FxHashMap<u32, Box<[u8]>>,
}

impl Page {
    fn bytes(&self, held: Held) -> u64 {
        u64::from(self.spans.capacity) * u64::from(held.each())
    }
}

/// A stretch of one page of a shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    page: u16,
    start: u32,
    len: u32,
}

impl Span {
    /// The elements of the span, from the start of its page.
    pub(crate) const fn range(self) -> Range<u32> {
        self.start..self.start + self.len
    }
}

/// The pages of one kind.
#[derive(Debug)]
struct Shelf {
    held: Held,
    pages: Vec<Option<Page>>,
    /// The bytes staged in the pages.
    staged: u64,
}

impl Shelf {
    const fn new(held: Held) -> Self {
        Self {
            held,
            pages: Vec::new(),
            staged: 0,
        }
    }

    /// Places `bytes`, whole elements and at least one, in a page with room,
    /// or in a new one.
    fn place(&mut self, bytes: &[u8]) -> Option<Span> {
        let len = u32::try_from(bytes.len() / self.held.each() as usize).ok()?;
        for (index, page) in self.pages.iter_mut().enumerate() {
            if let Some(page) = page
                && let Some(start) = page.spans.take(len)
            {
                let _none = page.staged.insert(start, bytes.into());
                self.staged += bytes.len() as u64;
                return Some(Span {
                    page: index as u16,
                    start,
                    len,
                });
            }
        }
        let made = self.pages.iter().flatten().count();
        let capacity = self.held.capacity_for(len, made)?;
        let index = match self.pages.iter().position(Option::is_none) {
            Some(index) => index,
            None if self.pages.len() < MAX_PAGES => {
                self.pages.push(None);
                self.pages.len() - 1
            }
            None => return None,
        };
        let mut page = Page {
            spans: Spans::new(capacity),
            gpu: None,
            staged: FxHashMap::default(),
        };
        let start = page.spans.take(len)?;
        let _none = page.staged.insert(start, bytes.into());
        self.staged += bytes.len() as u64;
        self.pages[index] = Some(page);
        Some(Span {
            page: index as u16,
            start,
            len,
        })
    }

    /// Takes `span` back, and drops its page when that was the last one
    /// lent. The bytes of a dropped page that was on the GPU go to `dropped`.
    fn release(&mut self, span: Span, dropped: &mut DroppedBytes) -> u64 {
        let Some(slot) = self.pages.get_mut(usize::from(span.page)) else {
            return 0;
        };
        let Some(page) = slot else {
            return 0;
        };
        page.spans.give(span.range());
        if let Some(bytes) = page.staged.remove(&span.start) {
            self.staged -= bytes.len() as u64;
        }
        if !page.spans.is_unused() {
            return 0;
        }
        let bytes = if page.gpu.is_some() {
            page.bytes(self.held)
        } else {
            0
        };
        *slot = None;
        dropped.add(MemoryClass::Cache, bytes);
        bytes
    }

    fn gpu(&self, span: Span) -> Option<&PageGpu> {
        self.pages
            .get(usize::from(span.page))?
            .as_ref()?
            .gpu
            .as_ref()
    }
}

/// Where the tiles of one path were placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TilePlacement {
    pieces: Span,
    vertices: Span,
    indices: Span,
}

impl TilePlacement {
    /// The pieces the path's tiles list.
    pub(crate) const fn pieces(&self) -> u32 {
        self.pieces.len
    }
}

/// What a draw of a placed path binds and draws.
#[derive(Clone, Debug)]
pub(crate) struct PlacedTiles<'a> {
    pub(crate) vertices: &'a wgpu::Buffer,
    pub(crate) indices: &'a wgpu::Buffer,
    /// Binds the sheet of the path's pieces.
    pub(crate) sheet: &'a wgpu::BindGroup,
    /// The path's indices in `indices`.
    pub(crate) drawn: Range<u32>,
    /// The pages of pieces, vertices and indices the path lies in: two paths
    /// with the same three draw with the same buffers and group bound.
    pub(crate) pages: [u16; 3],
}

/// The pages of every path drawn as tiles.
#[derive(Debug)]
pub(crate) struct TilePages {
    pieces: Shelf,
    vertices: Shelf,
    indices: Shelf,
    /// The bytes of the pages that are on the GPU.
    bytes: u64,
    /// The layout of the group that binds a sheet, made with the first page.
    /// A pipeline binds the group under a layout of its own with the same
    /// entry ([`Self::sheet_layout`]).
    sheet_layout: Option<wgpu::BindGroupLayout>,
}

impl Default for TilePages {
    fn default() -> Self {
        Self {
            pieces: Shelf::new(Held::Pieces),
            vertices: Shelf::new(Held::Vertices),
            indices: Shelf::new(Held::Indices),
            bytes: 0,
            sheet_layout: None,
        }
    }
}

impl TilePages {
    /// The layout of the group that binds a sheet of pieces: one texture
    /// read texel by texel in the fragment stage.
    pub(crate) fn sheet_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Path Tile Sheet Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        })
    }

    /// The bytes of the pages on the GPU, and of what waits to be uploaded.
    pub(crate) const fn bytes(&self) -> u64 {
        self.bytes + self.pieces.staged + self.vertices.staged + self.indices.staged
    }

    /// Places the pieces, vertices and indices of `tiles`, whose vertices
    /// are left pointing at where the pieces went. `None` when the path is
    /// larger than a page may be; nothing stays placed then.
    pub(crate) fn place(
        &mut self,
        tiles: &mut PathTiles,
        dropped: &mut DroppedBytes,
    ) -> Option<TilePlacement> {
        // A path of whole cells alone still binds a sheet.
        let no_piece = [TileSegment::default()];
        let segments = if tiles.segments.is_empty() {
            &no_piece[..]
        } else {
            &tiles.segments[..]
        };
        let pieces = self.pieces.place(bytemuck::cast_slice(segments))?;
        for vertex in &mut tiles.vertices {
            *vertex = vertex.placed(pieces.start);
        }
        let Some(vertices) = self.vertices.place(bytemuck::cast_slice(&tiles.vertices)) else {
            self.bytes -= self.pieces.release(pieces, dropped);
            return None;
        };
        // An index counts from the start of its page: WebGL2 and OpenGL ES
        // before 3.2 have no draw that adds a base vertex.
        for index in &mut tiles.indices {
            *index += vertices.start;
        }
        let Some(indices) = self.indices.place(bytemuck::cast_slice(&tiles.indices)) else {
            self.bytes -= self.pieces.release(pieces, dropped);
            self.bytes -= self.vertices.release(vertices, dropped);
            return None;
        };
        Some(TilePlacement {
            pieces,
            vertices,
            indices,
        })
    }

    /// Takes back what [`Self::place`] lent. The bytes of the pages this
    /// empties go to `dropped`, since a submitted frame may still read them.
    pub(crate) fn release(&mut self, placement: TilePlacement, dropped: &mut DroppedBytes) {
        self.bytes -= self.pieces.release(placement.pieces, dropped);
        self.bytes -= self.vertices.release(placement.vertices, dropped);
        self.bytes -= self.indices.release(placement.indices, dropped);
    }

    /// Makes the pages placed in since the last call and uploads what was
    /// placed, returning the bytes written.
    ///
    /// # Errors
    ///
    /// The ledger refuses the frame when a new page would pass its hard
    /// limit. What was placed stays staged for the next call.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ledger: &mut MemoryLedger,
    ) -> crate::error::Result<u64> {
        let mut uploaded = 0_u64;
        let layout = &mut self.sheet_layout;
        for shelf in [&mut self.pieces, &mut self.vertices, &mut self.indices] {
            let held = shelf.held;
            for page in shelf.pages.iter_mut().flatten() {
                if page.staged.is_empty() {
                    continue;
                }
                if page.gpu.is_none() {
                    let bytes = page.bytes(held);
                    ledger.admit("path tile page bytes", bytes)?;
                    let sheet_layout = layout.get_or_insert_with(|| Self::sheet_layout(device));
                    page.gpu = Some(make(device, sheet_layout, held, page.spans.capacity));
                    self.bytes += bytes;
                }
                for (start, bytes) in page.staged.drain() {
                    uploaded += bytes.len() as u64;
                    shelf.staged -= bytes.len() as u64;
                    match page.gpu.as_ref() {
                        Some(PageGpu::Sheet { texture, .. }) => {
                            write_texels(queue, texture, start, &bytes);
                        }
                        Some(PageGpu::Buffer(buffer)) => {
                            queue.write_buffer(
                                buffer,
                                u64::from(start) * u64::from(held.each()),
                                &bytes,
                            );
                        }
                        None => {}
                    }
                }
            }
        }
        Ok(uploaded)
    }

    /// What a draw of `placement` binds; `None` until [`Self::prepare`] has
    /// made its pages.
    pub(crate) fn placed(&self, placement: &TilePlacement) -> Option<PlacedTiles<'_>> {
        let (
            Some(PageGpu::Sheet { bound, .. }),
            Some(PageGpu::Buffer(vertices)),
            Some(PageGpu::Buffer(indices)),
        ) = (
            self.pieces.gpu(placement.pieces),
            self.vertices.gpu(placement.vertices),
            self.indices.gpu(placement.indices),
        )
        else {
            return None;
        };
        Some(PlacedTiles {
            vertices,
            indices,
            sheet: bound,
            drawn: placement.indices.range(),
            pages: [
                placement.pieces.page,
                placement.vertices.page,
                placement.indices.page,
            ],
        })
    }
}

fn make(
    device: &wgpu::Device,
    sheet_layout: &wgpu::BindGroupLayout,
    held: Held,
    capacity: u32,
) -> PageGpu {
    let usage = match held {
        Held::Pieces => {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(held.label()),
                size: wgpu::Extent3d {
                    width: SHEET_WIDTH,
                    height: capacity / SHEET_WIDTH,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bound = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Path Tile Sheet"),
                layout: sheet_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            return PageGpu::Sheet { texture, bound };
        }
        Held::Vertices => wgpu::BufferUsages::VERTEX,
        Held::Indices => wgpu::BufferUsages::INDEX,
    };
    PageGpu::Buffer(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(held.label()),
        size: u64::from(capacity) * u64::from(held.each()),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }))
}

/// Writes `bytes`, whole texels, into `sheet` from texel `start` on, row
/// after row.
fn write_texels(queue: &wgpu::Queue, sheet: &wgpu::Texture, start: u32, bytes: &[u8]) {
    let each = Held::Pieces.each();
    let (mut at, mut rest) = (start, bytes);
    while !rest.is_empty() {
        let texels = rest.len() as u32 / each;
        let (x, y) = (at % SHEET_WIDTH, at / SHEET_WIDTH);
        // Whole rows from the start of a row, else what is left of this row.
        let (width, rows) = if x == 0 && texels >= SHEET_WIDTH {
            (SHEET_WIDTH, texels / SHEET_WIDTH)
        } else {
            ((SHEET_WIDTH - x).min(texels), 1)
        };
        let (now, later) = rest.split_at((width * rows * each) as usize);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: sheet,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            now,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * each),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        at += width * rows;
        rest = later;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_given_back_joins_its_neighbours() {
        let mut spans = Spans::new(100);
        let a = spans.take(10).unwrap();
        let b = spans.take(20).unwrap();
        let c = spans.take(30).unwrap();
        assert_eq!((a, b, c), (0, 10, 30));
        assert_eq!(spans.take(41), None, "40 are left");
        spans.give(b..b + 20);
        assert_eq!(spans.free, vec![10..30, 60..100]);
        // Too long for the gap, so it comes from the end.
        assert_eq!(spans.take(25), Some(60));
        spans.give(a..a + 10);
        assert_eq!(spans.free, vec![0..30, 85..100]);
        spans.give(c..c + 30);
        assert_eq!(spans.free, vec![0..60, 85..100]);
        spans.give(60..85);
        assert!(spans.is_unused());
        spans.give(5..5);
        assert!(spans.is_unused(), "an empty span changes nothing");
    }

    #[test]
    fn pages_double_until_they_stay_and_hold_what_is_larger_than_their_step() {
        let first = Held::Vertices.first_capacity();
        assert_eq!(Held::Vertices.capacity_for(1, 0), Some(first));
        assert_eq!(Held::Vertices.capacity_for(1, 3), Some(first << 3));
        let largest = Held::Vertices.largest_capacity();
        assert_eq!(Held::Vertices.capacity_for(1, 40), Some(largest));
        assert_eq!(Held::Vertices.capacity_for(first + 1, 0), Some(first + 1));
        assert_eq!(Held::Vertices.capacity_for(largest, 0), Some(largest));
        assert_eq!(Held::Vertices.capacity_for(largest + 1, 0), None);
        // A sheet is whole rows.
        assert_eq!(
            Held::Pieces.capacity_for(2 * SHEET_WIDTH + 1, 0),
            Some(3 * SHEET_WIDTH)
        );
    }

    fn tiles(pieces: usize, vertices: usize, indices: usize) -> PathTiles {
        PathTiles {
            vertices: vec![TileVertex::default(); vertices],
            indices: vec![0; indices],
            segments: vec![TileSegment::default(); pieces],
            bounds: [0.0; 4],
        }
    }

    fn pages_of(placement: &TilePlacement) -> [u16; 3] {
        [
            placement.pieces.page,
            placement.vertices.page,
            placement.indices.page,
        ]
    }

    #[test]
    fn a_path_is_placed_whole_or_not_at_all_and_its_room_is_lent_again() {
        let mut pages = TilePages::default();
        let mut dropped = DroppedBytes::default();
        let small = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        assert_eq!(pages_of(&small), [0, 0, 0]);
        assert_eq!((small.vertices.start, small.indices.range()), (0, 0..12));
        let mut second = tiles(10, 8, 12);
        let next = pages.place(&mut second, &mut dropped).unwrap();
        assert_eq!((next.vertices.start, next.indices.range()), (8, 12..24));
        assert!(
            second.indices.iter().all(|&index| index == 8),
            "an index counts from the start of its page, so a draw adds no base vertex"
        );

        // More indices than any page holds: the pieces and vertices placed
        // for it go back.
        let too_many = Held::Indices.largest_capacity() as usize + 1;
        assert_eq!(pages.place(&mut tiles(10, 8, too_many), &mut dropped), None);
        let after = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        assert_eq!((after.vertices.start, after.indices.range()), (16, 24..36));
        assert_eq!(after.pieces.start, 20);

        // More vertices than the first page has left open a second one.
        let more = Held::Vertices.first_capacity() as usize;
        let large = pages.place(&mut tiles(10, more, 12), &mut dropped).unwrap();
        assert_eq!(pages_of(&large), [0, 1, 0]);

        pages.release(small, &mut dropped);
        let again = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        assert_eq!(again, small, "the first fit is the room given back");
    }

    /// A frame drawn from triangles uploads no page (ADR-0515 §2): what waits is
    /// counted, and goes with the path it is of.
    #[test]
    fn bytes_no_frame_uploads_are_held_only_while_their_path_is() {
        let mut pages = TilePages::default();
        let mut dropped = DroppedBytes::default();
        let one = 10 * 16 + 8 * size_of::<TileVertex>() as u64 + 12 * 4;
        let kept = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        for _ in 0..100 {
            let passing = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
            assert_eq!(pages.bytes(), 2 * one);
            pages.release(passing, &mut dropped);
        }
        assert_eq!(pages.bytes(), one);
        pages.release(kept, &mut dropped);
        assert_eq!(pages.bytes(), 0);
    }

    #[test]
    fn a_path_of_whole_cells_alone_has_a_texel_to_bind() {
        let mut pages = TilePages::default();
        let placed = pages
            .place(&mut tiles(0, 4, 6), &mut DroppedBytes::default())
            .unwrap();
        assert_eq!(placed.pieces.len, 1);
    }
}
