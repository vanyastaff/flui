//! Where the tiles of cached paths live on the GPU: pages of pieces, of
//! vertices and of indices ([`crate::record::gpu_pages`]).

use std::ops::Range;

use super::{PathTiles, TileSegment};
use crate::{
    record::gpu_pages::{self, PageGpu, PageUploads, SHEET_WIDTH, Shelf, ShelfContents, Span},
    resources::memory::DroppedBytes,
};

/// The most pieces one fill may place: what the largest sheet holds.
pub(crate) const LARGEST_SHEET: usize = ShelfContents::Pieces.largest_capacity() as usize;

/// What the ledger is asked for when a page is made.
const PAGE_BYTES: &str = "path tile page bytes";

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

/// The one entry of the group that binds a sheet of pieces: a texture read texel by texel in the
/// fragment stage.
pub(crate) const SHEET_ENTRY: wgpu::BindGroupLayoutEntry = wgpu::BindGroupLayoutEntry {
    binding: 0,
    visibility: wgpu::ShaderStages::FRAGMENT,
    ty: wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: false },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    },
    count: None,
};

/// The pages of every path drawn as tiles.
#[derive(Debug)]
pub(crate) struct TilePages {
    pieces: Shelf,
    vertices: Shelf,
    indices: Shelf,
}

impl Default for TilePages {
    fn default() -> Self {
        Self {
            pieces: Shelf::new(ShelfContents::Pieces),
            vertices: Shelf::new(ShelfContents::Vertices),
            indices: Shelf::new(ShelfContents::Indices),
        }
    }
}

impl TilePages {
    /// The bytes of the pages on the GPU, and of what waits to be uploaded.
    pub(crate) const fn bytes(&self) -> u64 {
        self.pieces.bytes() + self.vertices.bytes() + self.indices.bytes()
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
            self.pieces.release(pieces, dropped);
            return None;
        };
        // An index counts from the start of its page: WebGL2 and OpenGL ES
        // before 3.2 have no draw that adds a base vertex.
        for index in &mut tiles.indices {
            *index += vertices.start;
        }
        let Some(indices) = self.indices.place(bytemuck::cast_slice(&tiles.indices)) else {
            self.pieces.release(pieces, dropped);
            self.vertices.release(vertices, dropped);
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
        self.pieces.release(placement.pieces, dropped);
        self.vertices.release(placement.vertices, dropped);
        self.indices.release(placement.indices, dropped);
    }

    /// Makes the pages placed in since the last call and uploads what was
    /// placed, returning the bytes written. A sheet is bound under `sheet_layout`,
    /// the layout of [`SHEET_ENTRY`] the pipelines take.
    ///
    /// # Errors
    ///
    /// The ledger refuses the frame when a new page would pass its hard
    /// limit. What was placed stays staged for the next call.
    pub(crate) fn prepare(
        &mut self,
        uploads: &mut PageUploads<'_>,
        sheet_layout: &wgpu::BindGroupLayout,
    ) -> crate::error::Result<u64> {
        let sheet = |device: &wgpu::Device, capacity| sheet(device, sheet_layout, capacity);
        let mut uploaded = self.pieces.prepare(uploads, PAGE_BYTES, sheet)?;
        for (shelf_contents, shelf) in [
            (ShelfContents::Vertices, &mut self.vertices),
            (ShelfContents::Indices, &mut self.indices),
        ] {
            let make = |device: &wgpu::Device, capacity| {
                gpu_pages::buffer(device, shelf_contents, capacity)
            };
            uploaded += shelf.prepare(uploads, PAGE_BYTES, make)?;
        }
        Ok(uploaded)
    }

    /// [`Self::prepare`] of one path's pieces, vertices and indices alone: what other paths
    /// placed stays staged.
    pub(crate) fn prepare_placed(
        &mut self,
        placement: &TilePlacement,
        uploads: &mut PageUploads<'_>,
        sheet_layout: &wgpu::BindGroupLayout,
    ) -> crate::error::Result<u64> {
        let sheet = |device: &wgpu::Device, capacity| sheet(device, sheet_layout, capacity);
        let mut uploaded =
            self.pieces
                .prepare_span(placement.pieces, uploads, PAGE_BYTES, sheet)?;
        for (shelf_contents, shelf, span) in [
            (
                ShelfContents::Vertices,
                &mut self.vertices,
                placement.vertices,
            ),
            (ShelfContents::Indices, &mut self.indices, placement.indices),
        ] {
            let make = |device: &wgpu::Device, capacity| {
                gpu_pages::buffer(device, shelf_contents, capacity)
            };
            uploaded += shelf.prepare_span(span, uploads, PAGE_BYTES, make)?;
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

fn sheet(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, capacity: u32) -> PageGpu {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(ShelfContents::Pieces.label()),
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
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    PageGpu::Sheet { texture, bound }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::path_tiles::TileVertex;

    fn tiles(pieces: usize, vertices: usize, indices: usize) -> PathTiles {
        PathTiles {
            vertices: vec![TileVertex::default(); vertices],
            indices: vec![0; indices],
            segments: vec![TileSegment::default(); pieces],
            bounds: [0.0; 4],
            contour: [0.0; 4],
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
        let too_many = ShelfContents::Indices.largest_capacity() as usize + 1;
        assert_eq!(pages.place(&mut tiles(10, 8, too_many), &mut dropped), None);
        let after = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        assert_eq!((after.vertices.start, after.indices.range()), (16, 24..36));
        assert_eq!(after.pieces.start, 20);

        // More vertices than the first page has left open a second one.
        let more = ShelfContents::Vertices.first_capacity() as usize;
        let large = pages.place(&mut tiles(10, more, 12), &mut dropped).unwrap();
        assert_eq!(pages_of(&large), [0, 1, 0]);

        pages.release(small, &mut dropped);
        let again = pages.place(&mut tiles(10, 8, 12), &mut dropped).unwrap();
        assert_eq!(again, small, "the first fit is the room given back");
    }

    /// A frame drawn from triangles uploads no path but those an image or a program shades
    /// (ADR-0515 §2, ADR-0555 §4): what waits is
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
