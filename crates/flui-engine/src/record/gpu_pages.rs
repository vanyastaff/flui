//! Pages of GPU memory that hold the geometry of many cached paths and line meshes: a shelf of
//! pages for each kind of element, each page lent out in spans.
//!
//! A page is made at one size and never grows or moves, so a path's spans
//! stay where they were placed for as long as its cache entry lives and a
//! recorded draw can name them. A page nothing is placed in is dropped.

use std::ops::Range;

use rustc_hash::FxHashMap;

use super::path_tiles::{TileSegment, TileVertex};
use crate::resources::memory::{DroppedBytes, MemoryClass, MemoryLedger};

/// What makes the pages of a shelf and fills them.
pub(crate) struct PageUploads<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    /// Admits each new page.
    pub(crate) ledger: &'a mut MemoryLedger,
}

/// The width of a page's sheet of pieces, in texels: `PATH_SHEET_WIDTH_SHIFT` and
/// `PATH_SHEET_WIDTH_MASK` of `include/path_coverage.wgsl` say the same.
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

/// What the pages of one shelf hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShelfContents {
    /// The pieces of tiles.
    Pieces,
    /// The corners of tiles.
    Vertices,
    /// The vertices of a mesh, `[f32; 2]` each.
    Positions,
    Indices,
    /// The points of line meshes.
    Points,
}

impl ShelfContents {
    /// The bytes of one element.
    pub(crate) const fn each(self) -> u32 {
        match self {
            Self::Pieces => size_of::<TileSegment>() as u32,
            Self::Vertices => size_of::<TileVertex>() as u32,
            Self::Positions | Self::Points => size_of::<[f32; 2]>() as u32,
            Self::Indices => size_of::<u32>() as u32,
        }
    }

    /// The elements of a shelf's first page: 32 to 64 kB, what a handful of
    /// icons take.
    pub(crate) const fn first_capacity(self) -> u32 {
        match self {
            Self::Pieces => 2 * SHEET_WIDTH,
            Self::Vertices | Self::Positions | Self::Points => 4096,
            Self::Indices => 8192,
        }
    }

    /// The elements of the largest page made for more than one path.
    const fn largest_shared(self) -> u32 {
        self.first_capacity() << DOUBLINGS
    }

    /// The most one path may place. A sheet is as tall as a texture may be
    /// and no taller; a buffer takes a longer path into a page of its own, of
    /// at most 32 MiB, an eighth of what every device allows.
    pub(crate) const fn largest_capacity(self) -> u32 {
        match self {
            Self::Pieces => self.largest_shared(),
            Self::Vertices | Self::Positions | Self::Indices | Self::Points => {
                (32 << 20) / self.each()
            }
        }
    }

    /// The capacity of a page that holds `len` elements, made when the shelf
    /// already has `pages`; `None` when no page may hold that many.
    fn capacity_for(self, len: u32, pages: usize) -> Option<u32> {
        if len > self.largest_capacity() {
            return None;
        }
        let step = u32::try_from(pages).unwrap_or(u32::MAX).min(DOUBLINGS);
        let wanted = (self.first_capacity() << step).max(len);
        Some(match self {
            // A sheet is whole rows.
            Self::Pieces => wanted.next_multiple_of(SHEET_WIDTH),
            Self::Vertices | Self::Positions | Self::Indices | Self::Points => wanted,
        })
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Pieces => "Path Tile Pieces",
            Self::Vertices => "Path Tile Vertices",
            Self::Positions => "Path Mesh Positions",
            Self::Indices => "Path Indices",
            Self::Points => "Line Mesh Points",
        }
    }
}

/// The GPU object of a page.
#[derive(Debug)]
pub(crate) enum PageGpu {
    /// A sheet of pieces and the group that binds it.
    Sheet {
        texture: wgpu::Texture,
        bound: wgpu::BindGroup,
    },
    Buffer(wgpu::Buffer),
}

impl PageGpu {
    /// Writes `bytes`, elements of `shelf_contents`, into the page from element `start` on.
    fn write(&self, shelf_contents: ShelfContents, queue: &wgpu::Queue, start: u32, bytes: &[u8]) {
        match self {
            Self::Sheet { texture, .. } => write_texels(queue, texture, start, bytes),
            Self::Buffer(buffer) => {
                let at = u64::from(start) * u64::from(shelf_contents.each());
                queue.write_buffer(buffer, at, bytes);
            }
        }
    }
}

#[derive(Debug)]
struct Page {
    spans: Spans,
    /// Made by the first [`Shelf::prepare`] after the page's first
    /// placement.
    gpu: Option<PageGpu>,
    /// The bytes of each span placed since the last upload, by where the span
    /// starts. A span given back takes its bytes along, so a page that no frame
    /// uploads holds the bytes of what is lent and no more.
    staged: FxHashMap<u32, Box<[u8]>>,
}

impl Page {
    fn bytes(&self, shelf_contents: ShelfContents) -> u64 {
        u64::from(self.spans.capacity) * u64::from(shelf_contents.each())
    }

    /// Makes the page by `make` from its capacity, unless it is there, and answers the bytes
    /// that took.
    fn make(
        &mut self,
        shelf_contents: ShelfContents,
        uploads: &mut PageUploads<'_>,
        resource: &'static str,
        make: impl Fn(&wgpu::Device, u32) -> PageGpu,
    ) -> crate::error::Result<u64> {
        if self.gpu.is_some() {
            return Ok(0);
        }
        let bytes = self.bytes(shelf_contents);
        uploads.ledger.admit(resource, bytes)?;
        self.gpu = Some(make(uploads.device, self.spans.capacity));
        Ok(bytes)
    }
}

/// A stretch of one page of a shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) page: u16,
    pub(crate) start: u32,
    pub(crate) len: u32,
}

impl Span {
    /// The elements of the span, from the start of its page.
    pub(crate) const fn range(self) -> Range<u32> {
        self.start..self.start + self.len
    }
}

/// The pages of one kind.
#[derive(Debug)]
pub(crate) struct Shelf {
    shelf_contents: ShelfContents,
    pages: Vec<Option<Page>>,
    /// The bytes staged in the pages.
    staged: u64,
    /// The bytes of the pages that are on the GPU.
    on_gpu: u64,
}

impl Shelf {
    pub(crate) const fn new(shelf_contents: ShelfContents) -> Self {
        Self {
            shelf_contents,
            pages: Vec::new(),
            staged: 0,
            on_gpu: 0,
        }
    }

    /// The bytes of the pages on the GPU, and of what waits to be uploaded.
    pub(crate) const fn bytes(&self) -> u64 {
        self.on_gpu + self.staged
    }

    /// The bytes nothing is placed in of the pages there are.
    pub(crate) fn free_bytes(&self) -> u64 {
        let pages = self.pages.iter().flatten();
        let free = pages.flat_map(|page| &page.spans.free);
        let elements: u64 = free.map(|span| u64::from(span.end - span.start)).sum();
        elements * u64::from(self.shelf_contents.each())
    }

    /// The bytes of the pages the next [`Self::prepare`] makes.
    pub(crate) fn to_make(&self) -> u64 {
        let pages = self.pages.iter().flatten();
        pages
            .filter(|page| page.gpu.is_none() && !page.staged.is_empty())
            .map(|page| page.bytes(self.shelf_contents))
            .sum()
    }

    /// Places `bytes`, whole elements and at least one, in a page with room,
    /// or in a new one.
    pub(crate) fn place(&mut self, bytes: &[u8]) -> Option<Span> {
        let len = u32::try_from(bytes.len() / self.shelf_contents.each() as usize).ok()?;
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
        let capacity = self.shelf_contents.capacity_for(len, made)?;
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
    pub(crate) fn release(&mut self, span: Span, dropped: &mut DroppedBytes) {
        let Some(slot) = self.pages.get_mut(usize::from(span.page)) else {
            return;
        };
        let Some(page) = slot else {
            return;
        };
        page.spans.give(span.range());
        if let Some(bytes) = page.staged.remove(&span.start) {
            self.staged -= bytes.len() as u64;
        }
        if !page.spans.is_unused() {
            return;
        }
        if page.gpu.is_some() {
            let bytes = page.bytes(self.shelf_contents);
            self.on_gpu -= bytes;
            dropped.add(MemoryClass::Cache, bytes);
        }
        *slot = None;
    }

    /// Makes the pages placed in since the last call, by `make` from their capacity, and uploads
    /// what was placed, returning the bytes written.
    ///
    /// # Errors
    ///
    /// The ledger refuses `resource` when a new page would pass its hard limit. What was placed
    /// stays staged for the next call.
    pub(crate) fn prepare(
        &mut self,
        uploads: &mut PageUploads<'_>,
        resource: &'static str,
        make: impl Fn(&wgpu::Device, u32) -> PageGpu,
    ) -> crate::error::Result<u64> {
        let mut uploaded = 0_u64;
        for page in self.pages.iter_mut().flatten() {
            if page.staged.is_empty() {
                continue;
            }
            self.on_gpu += page.make(self.shelf_contents, uploads, resource, &make)?;
            let Some(gpu) = page.gpu.as_ref() else {
                continue;
            };
            for (start, bytes) in page.staged.drain() {
                uploaded += bytes.len() as u64;
                self.staged -= bytes.len() as u64;
                gpu.write(self.shelf_contents, uploads.queue, start, &bytes);
            }
        }
        Ok(uploaded)
    }

    /// [`Self::prepare`] of what was placed at `span` alone: what else waits in its page stays
    /// staged.
    pub(crate) fn prepare_span(
        &mut self,
        span: Span,
        uploads: &mut PageUploads<'_>,
        resource: &'static str,
        make: impl Fn(&wgpu::Device, u32) -> PageGpu,
    ) -> crate::error::Result<u64> {
        let Some(page) = self
            .pages
            .get_mut(usize::from(span.page))
            .and_then(Option::as_mut)
            .filter(|page| page.staged.contains_key(&span.start))
        else {
            return Ok(0);
        };
        self.on_gpu += page.make(self.shelf_contents, uploads, resource, make)?;
        let (Some(gpu), Some(bytes)) = (page.gpu.as_ref(), page.staged.remove(&span.start)) else {
            return Ok(0);
        };
        self.staged -= bytes.len() as u64;
        gpu.write(self.shelf_contents, uploads.queue, span.start, &bytes);
        Ok(bytes.len() as u64)
    }

    /// The page `span` lies in; `None` until [`Self::prepare`] has made it.
    pub(crate) fn gpu(&self, span: Span) -> Option<&PageGpu> {
        self.pages
            .get(usize::from(span.page))?
            .as_ref()?
            .gpu
            .as_ref()
    }
}

/// A page of buffer that holds `capacity` elements of `shelf_contents`.
pub(crate) fn buffer(
    device: &wgpu::Device,
    shelf_contents: ShelfContents,
    capacity: u32,
) -> PageGpu {
    let usage = if shelf_contents == ShelfContents::Indices {
        wgpu::BufferUsages::INDEX
    } else {
        wgpu::BufferUsages::VERTEX
    };
    PageGpu::Buffer(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(shelf_contents.label()),
        size: u64::from(capacity) * u64::from(shelf_contents.each()),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }))
}

/// Writes `bytes`, whole texels, into `sheet` from texel `start` on, row
/// after row.
fn write_texels(queue: &wgpu::Queue, sheet: &wgpu::Texture, start: u32, bytes: &[u8]) {
    let each = ShelfContents::Pieces.each();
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
        let first = ShelfContents::Vertices.first_capacity();
        assert_eq!(ShelfContents::Vertices.capacity_for(1, 0), Some(first));
        assert_eq!(ShelfContents::Vertices.capacity_for(1, 3), Some(first << 3));
        let largest = ShelfContents::Vertices.largest_capacity();
        assert_eq!(
            ShelfContents::Vertices.capacity_for(1, 40),
            Some(first << DOUBLINGS)
        );
        assert_eq!(
            ShelfContents::Vertices.capacity_for(first + 1, 0),
            Some(first + 1)
        );
        assert_eq!(
            ShelfContents::Vertices.capacity_for(largest, 0),
            Some(largest)
        );
        assert!(largest > first << DOUBLINGS, "a long path has its own page");
        assert_eq!(ShelfContents::Vertices.capacity_for(largest + 1, 0), None);
        // A sheet is whole rows.
        assert_eq!(
            ShelfContents::Pieces.capacity_for(2 * SHEET_WIDTH + 1, 0),
            Some(3 * SHEET_WIDTH)
        );
    }

    #[test]
    fn a_page_taken_to_the_last_element_has_no_room() {
        let mut spans = Spans::new(10);
        assert_eq!(spans.take(10), Some(0));
        assert_eq!(spans.free, []);
        assert!(!spans.is_unused());
        spans.give(2..4);
        assert!(!spans.is_unused(), "one free stretch is not the page");
        spans.give(0..2);
        spans.give(4..10);
        assert!(spans.is_unused());
    }

    #[test]
    fn a_shelf_counts_what_is_free_in_its_pages() {
        let mut shelf = Shelf::new(ShelfContents::Indices);
        let mut dropped = DroppedBytes::default();
        assert_eq!(shelf.free_bytes(), 0);
        let first = shelf.place(&[0; 12]).expect("room for three");
        let _second = shelf.place(&[0; 40]).expect("room for ten");
        let page = u64::from(ShelfContents::Indices.first_capacity()) * 4;
        assert_eq!(shelf.free_bytes(), page - 52);
        shelf.release(first, &mut dropped);
        assert_eq!(shelf.free_bytes(), page - 40);
        assert_eq!((shelf.bytes(), shelf.to_make()), (40, page));
    }

    /// Pieces lie in a sheet one after another, past the end of a row and over
    /// several whole ones, and write over nothing beside them.
    #[cfg(feature = "testing")]
    #[test]
    fn pieces_run_on_from_row_to_row() {
        use crate::tests::support::{readback_texels, try_test_device_and_queue};

        let Some((device, queue)) = try_test_device_and_queue("pieces of a sheet") else {
            return;
        };
        const ROWS: u32 = 7;
        let size = wgpu::Extent3d {
            width: SHEET_WIDTH,
            height: ROWS,
            depth_or_array_layers: 1,
        };
        let sheet = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // Inside a row; past its end; two whole rows and a part; a part, two
        // whole rows and a part. A texel is left out between them.
        let spans = [
            (3, 8),
            (SHEET_WIDTH - 4, 9),
            (2 * SHEET_WIDTH, 2 * SHEET_WIDTH + 5),
            (4 * SHEET_WIDTH + 6, 2 * SHEET_WIDTH + 1000),
        ];
        let mut expected = vec![[0.0_f32; 4]; (SHEET_WIDTH * ROWS) as usize];
        for (start, len) in spans {
            let texels: Vec<[f32; 4]> = (start..start + len)
                .map(|at| [at as f32, 1.0, 2.0, 3.0])
                .collect();
            write_texels(&queue, &sheet, start, bytemuck::cast_slice(&texels));
            expected[start as usize..(start + len) as usize].copy_from_slice(&texels);
        }
        let read = readback_texels(&device, &queue, &sheet, SHEET_WIDTH, ROWS, 16);
        let read: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&read);
        let wrong = read.iter().zip(&expected).position(|(is, was)| is != was);
        assert_eq!(wrong, None, "the first texel that differs");
    }
}
