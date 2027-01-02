//! Where the triangles of cached paths live on the GPU: pages of positions and of indices
//! ([`crate::record::gpu_pages`]), so that the draws of many small shapes bind one pair of
//! buffers.

use std::ops::Range;

use crate::{
    record::gpu_pages::{self, PageGpu, PageUploads, Shelf, ShelfContents, Span},
    resources::memory::DroppedBytes,
};

/// Where the triangles of one path were placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MeshPlacement {
    positions: Span,
    indices: Span,
}

/// What a draw of a mesh on the GPU binds and draws.
#[derive(Clone, Debug)]
pub(crate) struct PlacedMesh<'a> {
    /// Untransformed local positions, `[f32; 2]` each.
    pub(crate) positions: &'a wgpu::Buffer,
    pub(crate) indices: &'a wgpu::Buffer,
    /// The mesh's indices in `indices`.
    pub(crate) drawn: Range<u32>,
    /// The pages of positions and indices the mesh lies in: two meshes with
    /// the same two draw with the same buffers bound.
    pub(crate) pages: [u16; 2],
}

/// The pages of every mesh on the GPU.
#[derive(Debug)]
pub(super) struct MeshPages {
    positions: Shelf,
    indices: Shelf,
    /// The indices of the mesh being placed, counted from the start of its page.
    pub(super) moved: Vec<u32>,
}

impl Default for MeshPages {
    fn default() -> Self {
        Self {
            positions: Shelf::new(ShelfContents::Positions),
            indices: Shelf::new(ShelfContents::Indices),
            moved: Vec::new(),
        }
    }
}

impl MeshPages {
    /// The bytes of the pages on the GPU, and of what waits to be uploaded.
    pub(super) const fn bytes(&self) -> u64 {
        self.positions.bytes() + self.indices.bytes()
    }

    /// The bytes of the pages the next [`Self::prepare`] makes.
    pub(super) fn to_make(&self) -> u64 {
        self.positions.to_make() + self.indices.to_make()
    }

    /// The bytes no mesh takes of the pages there are.
    pub(super) fn free_bytes(&self) -> u64 {
        self.positions.free_bytes() + self.indices.free_bytes()
    }

    /// Places a mesh that has a triangle. `None` when it is larger than a page may be; nothing
    /// stays placed then.
    pub(super) fn place(
        &mut self,
        positions: &[[f32; 2]],
        indices: &[u32],
        dropped: &mut DroppedBytes,
    ) -> Option<MeshPlacement> {
        let positions = self.positions.place(bytemuck::cast_slice(positions))?;
        // An index counts from the start of its page: WebGL2 and OpenGL ES
        // before 3.2 have no draw that adds a base vertex.
        self.moved.clear();
        self.moved
            .extend(indices.iter().map(|index| index + positions.start));
        let Some(indices) = self.indices.place(bytemuck::cast_slice(&self.moved)) else {
            self.positions.release(positions, dropped);
            return None;
        };
        Some(MeshPlacement { positions, indices })
    }

    /// Takes back what [`Self::place`] lent. The bytes of the pages this
    /// empties go to `dropped`, since a submitted frame may still read them.
    pub(super) fn release(&mut self, placement: MeshPlacement, dropped: &mut DroppedBytes) {
        self.positions.release(placement.positions, dropped);
        self.indices.release(placement.indices, dropped);
    }

    /// Makes the pages placed in since the last call and uploads what was
    /// placed, returning the bytes written.
    ///
    /// # Errors
    ///
    /// The ledger refuses a new page that would pass its hard limit.
    pub(super) fn prepare(&mut self, uploads: &mut PageUploads<'_>) -> crate::error::Result<u64> {
        let mut uploaded = 0;
        for (shelf_contents, shelf) in [
            (ShelfContents::Positions, &mut self.positions),
            (ShelfContents::Indices, &mut self.indices),
        ] {
            let make = |device: &wgpu::Device, capacity| {
                gpu_pages::buffer(device, shelf_contents, capacity)
            };
            uploaded += shelf.prepare(uploads, "resident path mesh bytes", make)?;
        }
        Ok(uploaded)
    }

    /// What a draw of `placement` binds; `None` until [`Self::prepare`] has
    /// made its pages.
    pub(super) fn placed(&self, placement: MeshPlacement) -> Option<PlacedMesh<'_>> {
        let (Some(PageGpu::Buffer(positions)), Some(PageGpu::Buffer(indices))) = (
            self.positions.gpu(placement.positions),
            self.indices.gpu(placement.indices),
        ) else {
            return None;
        };
        Some(PlacedMesh {
            positions,
            indices,
            drawn: placement.indices.range(),
            pages: [placement.positions.page, placement.indices.page],
        })
    }

    /// The buffers a mesh is copied through before it is placed go.
    pub(super) fn release_scratch(&mut self) {
        self.moved = Vec::new();
    }
}
