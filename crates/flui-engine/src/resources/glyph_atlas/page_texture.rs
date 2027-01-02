//! The texture of one glyph page, brought to the page's records: made again
//! where its size changed, with the tiles copied over on the GPU, and written
//! with the texels new since the last time (ADR-0511 §3).

use super::tiles::{Block, Cells, Grid, Page};
use crate::device::encoder::FrameEncoder;

/// The texture of one page.
pub(super) struct PageTexture {
    format: wgpu::TextureFormat,
    label: &'static str,
    /// `None` while the page has no cells.
    allocated_page: Option<AllocatedPage>,
}

struct AllocatedPage {
    grid: Grid,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The cells a tile was written to or copied to: the others are clear.
    used: Cells,
}

impl PageTexture {
    pub(super) fn new(format: wgpu::TextureFormat, label: &'static str) -> Self {
        Self {
            format,
            label,
            allocated_page: None,
        }
    }

    pub(super) fn view(&self) -> Option<&wgpu::TextureView> {
        Some(&self.allocated_page.as_ref()?.view)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(super) fn texture(&self) -> Option<&wgpu::Texture> {
        Some(&self.allocated_page.as_ref()?.texture)
    }

    fn grid(&self) -> Grid {
        self.allocated_page
            .as_ref()
            .map_or(Grid::EMPTY, |allocated_page| allocated_page.grid)
    }

    /// Whether the texture has another size than the page, or a tile lies
    /// elsewhere on the page than on the texture.
    pub(super) fn outdated<K: Copy>(&self, page: &Page<K>) -> bool {
        self.grid() != page.grid() || page.moved()
    }

    /// Makes the texture the page's size, encoding into `copies` one copy for
    /// each tile whose texels lie on the old one, and answers the bytes of the
    /// old. The caller submits `copies` before it writes to the new texture.
    pub(super) fn resize<K: Copy>(
        &mut self,
        device: &wgpu::Device,
        page: &mut Page<K>,
        copies: &mut Option<FrameEncoder>,
    ) -> u64 {
        let old = self.allocated_page.take();
        let released = old.as_ref().map_or(0, |old| page.bytes_of(old.grid));
        let grid = page.grid();
        if grid == Grid::EMPTY {
            return released;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(self.label),
            size: wgpu::Extent3d {
                width: grid.columns * page.cell,
                height: grid.rows * page.cell,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let cell = page.cell;
        let mut used = Cells::default();
        for (_, tile) in page.held_mut() {
            let Some(from) = tile.sent else {
                continue;
            };
            let old = old
                .as_ref()
                .expect("BUG: a tile was sent to a page that had no texture");
            copies
                .get_or_insert_with(|| FrameEncoder::new(device, Some("Glyph Page Copies")))
                .copy_texture_to_texture(
                    at(&old.texture, corner(from, cell)),
                    at(&texture, corner(tile.block, cell)),
                    wgpu::Extent3d {
                        width: from.columns * cell,
                        height: from.rows * cell,
                        depth_or_array_layers: 1,
                    },
                );
            tile.sent = Some(tile.block);
            used = used.with(tile.block.cells());
        }
        self.allocated_page = Some(AllocatedPage {
            grid,
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            used,
        });
        released
    }

    /// Writes what the texture lacks of the tiles, and lets the CPU texels of
    /// every tile but the open one go. Answers the bytes written.
    pub(super) fn write<K: Copy>(&mut self, queue: &wgpu::Queue, page: &mut Page<K>) -> u64 {
        let Some(allocated_page) = &mut self.allocated_page else {
            return 0;
        };
        let cell = page.cell;
        let mut written = 0;
        for (open, tile) in page.held_mut() {
            let Some(texels) = &mut tile.texels else {
                continue;
            };
            let cells = tile.block.cells();
            if tile.sent.is_none() && allocated_page.used.meets(cells) {
                // A tile that went left its texels here.
                texels.owe_all();
            }
            let [left, top] = corner(tile.block, cell);
            for patch in texels.send() {
                written += u64::from(patch.size[0]) * u64::from(patch.size[1]);
                queue.write_texture(
                    at(
                        &allocated_page.texture,
                        [left + patch.at[0], top + patch.at[1]],
                    ),
                    patch.data,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(patch.stride),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: patch.size[0],
                        height: patch.size[1],
                        depth_or_array_layers: 1,
                    },
                );
            }
            tile.sent = Some(tile.block);
            allocated_page.used = allocated_page.used.with(cells);
            if !open {
                tile.texels = None;
            }
        }
        written * u64::from(page.bytes_per_texel)
    }
}

fn corner(block: Block, cell: u32) -> [u32; 2] {
    [block.column * cell, block.row * cell]
}

fn at(texture: &wgpu::Texture, [x, y]: [u32; 2]) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d { x, y, z: 0 },
        aspect: wgpu::TextureAspect::All,
    }
}
