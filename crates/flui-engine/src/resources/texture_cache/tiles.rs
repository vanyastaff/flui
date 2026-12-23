//! The tiles of a decoded image wider or taller than the device's texture side
//! (ADR-0457 §3): where each lies in the image ([`TileLayout`]) and the textures
//! that hold them, each with a [`TILE_APRON`] of its neighbours' texels
//! ([`TileGrid`]).

use flui_painting::paint::{Image, ImagePixels};
use wgpu::{
    Device, Extent3d, Origin3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo,
    TextureDescriptor, TextureDimension, TextureUsages, TextureView,
};

use super::{IMAGE_TEXTURE_FORMAT, TexelAlpha, WIDE_IMAGE_TEXTURE_FORMAT, premultiply_rgba8};

/// The texels each tile of a tiled image carries past its own on every side: two, the
/// reach of the 4x4 cubic past the texel it samples between. An inner edge's apron holds
/// the neighbouring tile's texels, an image edge's repeats the edge texel, so a tap near
/// a tile's edge reads what it would read in one texture.
pub(crate) const TILE_APRON: u32 = 2;

/// The tiles of a decoded image: a grid of `side` by `side` regions of the image (the
/// last of a row or column narrower), each a texture of its own with a [`TILE_APRON`]
/// around it. They are one entry of the texture cache, charged and evicted together; a
/// draw reads them as one texture each (`TextureKey::with_tile`), through their one level.
#[derive(Debug)]
pub(crate) struct TileGrid {
    layout: TileLayout,
    /// One view per tile, row by row.
    views: Vec<TextureView>,
}

/// Where the tiles of a tiled image lie in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TileLayout {
    /// The side of each tile's own texels, its apron aside.
    pub side: u32,
    pub columns: u32,
    pub rows: u32,
    pub width: u32,
    pub height: u32,
}

impl TileLayout {
    /// The layout of a `width` by `height` image under textures of at most `max_side`
    /// texels a side; `None` where no tile fits its apron.
    fn try_new(width: u32, height: u32, max_side: u32) -> Option<Self> {
        let side = max_side
            .checked_sub(2 * TILE_APRON)
            .filter(|&side| side > 0)?;
        let columns = width.div_ceil(side);
        let rows = height.div_ceil(side);
        // Every tile's number fits its key.
        columns.checked_mul(rows)?;
        Some(Self {
            side,
            columns,
            rows,
            width,
            height,
        })
    }

    /// The image texels of tile `(column, row)`, `[x0, y0, x1, y1)`, its apron aside.
    #[must_use]
    pub(crate) fn texels(&self, column: u32, row: u32) -> [u32; 4] {
        let x0 = column * self.side;
        let y0 = row * self.side;
        [
            x0,
            y0,
            x0.saturating_add(self.side).min(self.width),
            y0.saturating_add(self.side).min(self.height),
        ]
    }

    /// The number of tile `(column, row)` in its key.
    #[must_use]
    pub(crate) const fn index(&self, column: u32, row: u32) -> u32 {
        row * self.columns + column
    }
}

/// The tiles [`TileGrid::upload`] made, with the bytes their textures hold.
pub(super) struct UploadedTiles {
    pub(super) grid: TileGrid,
    pub(super) size_bytes: usize,
}

impl TileGrid {
    #[must_use]
    pub(crate) const fn layout(&self) -> TileLayout {
        self.layout
    }

    /// The view of tile `tile`, row by row.
    #[must_use]
    pub(crate) fn view(&self, tile: u32) -> Option<&TextureView> {
        self.views.get(usize::try_from(tile).ok()?)
    }

    /// Validates `image` and `data` for tiled upload and returns
    /// `(total_gpu_bytes, tile_texture_count)` before any GPU object is created.
    pub(super) fn validate_and_measure(
        image: &Image,
        data: &[u8],
        max_side: u32,
    ) -> Result<(usize, u64), String> {
        let (width, height) = (image.width(), image.height());
        let pixels = image.pixels();
        if !matches!(pixels, ImagePixels::Rgba8 | ImagePixels::Rgba16Float) {
            return Err(format!("no texture format uploads {pixels:?} pixels"));
        }
        let bytes_per_pixel = pixels.bytes_per_pixel();
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(bytes_per_pixel))
            .ok_or_else(|| format!("byte count overflow for {width}x{height}"))?;
        if data.len() != expected || width == 0 || height == 0 {
            return Err(format!(
                "invalid tiled image: {width}x{height} with {} bytes",
                data.len()
            ));
        }
        let layout = TileLayout::try_new(width, height, max_side)
            .ok_or_else(|| format!("a texture side of {max_side} holds no tile with its apron"))?;
        let mut total_bytes = 0usize;
        for row in 0..layout.rows {
            for column in 0..layout.columns {
                let [x0, y0, x1, y1] = layout.texels(column, row);
                let tile_width = (x1 - x0 + 2 * TILE_APRON) as usize;
                let tile_height = (y1 - y0 + 2 * TILE_APRON) as usize;
                let tile_bytes = tile_width
                    .checked_mul(tile_height)
                    .and_then(|px| px.checked_mul(bytes_per_pixel))
                    .ok_or_else(|| format!("tile byte count overflow for {width}x{height}"))?;
                total_bytes = total_bytes
                    .checked_add(tile_bytes)
                    .ok_or_else(|| format!("tiled byte total overflow for {width}x{height}"))?;
            }
        }
        let count = u64::from(layout.columns) * u64::from(layout.rows);
        Ok((total_bytes, count))
    }

    /// Uploads each tile of `image`'s pixels `data` under textures of at most
    /// `max_side` texels a side, with its apron: an inner edge's apron copies the
    /// neighbouring texels, an image edge's repeats the edge texel, as the clamp of one
    /// texture would read it. The texels carry `alpha` once uploaded: `data` is straight, and
    /// each tile of [`TexelAlpha::Premultiplied`] texels is premultiplied on its way.
    pub(super) fn upload(
        device: &Device,
        queue: &Queue,
        image: &Image,
        data: &[u8],
        alpha: TexelAlpha,
        max_side: u32,
    ) -> Result<UploadedTiles, String> {
        let (width, height) = (image.width(), image.height());
        let pixels = image.pixels();
        let format = match pixels {
            ImagePixels::Rgba8 => IMAGE_TEXTURE_FORMAT,
            ImagePixels::Rgba16Float => WIDE_IMAGE_TEXTURE_FORMAT,
            other => return Err(format!("no texture format uploads {other:?} pixels")),
        };
        let bytes_per_pixel = pixels.bytes_per_pixel();
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(bytes_per_pixel))
            .ok_or_else(|| format!("byte count overflow for {width}x{height}"))?;
        if data.len() != expected || width == 0 || height == 0 {
            return Err(format!(
                "invalid tiled image: {width}x{height} with {} bytes",
                data.len()
            ));
        }
        let layout = TileLayout::try_new(width, height, max_side)
            .ok_or_else(|| format!("a texture side of {max_side} holds no tile with its apron"))?;
        let row_bytes = width as usize * bytes_per_pixel;
        let mut views = Vec::with_capacity((layout.columns * layout.rows) as usize);
        let mut size_bytes = 0usize;
        let mut staging = Vec::new();
        for row in 0..layout.rows {
            for column in 0..layout.columns {
                let [x0, y0, x1, y1] = layout.texels(column, row);
                let tile_width = x1 - x0 + 2 * TILE_APRON;
                let tile_height = y1 - y0 + 2 * TILE_APRON;
                staging.clear();
                staging.reserve(tile_width as usize * tile_height as usize * bytes_per_pixel);
                for ty in 0..tile_height {
                    let source_y = (i64::from(y0) + i64::from(ty) - i64::from(TILE_APRON))
                        .clamp(0, i64::from(height) - 1)
                        as usize;
                    let source_row = &data[source_y * row_bytes..(source_y + 1) * row_bytes];
                    for tx in 0..tile_width {
                        let source_x = (i64::from(x0) + i64::from(tx) - i64::from(TILE_APRON))
                            .clamp(0, i64::from(width) - 1)
                            as usize;
                        staging.extend_from_slice(
                            &source_row
                                [source_x * bytes_per_pixel..(source_x + 1) * bytes_per_pixel],
                        );
                    }
                }
                if alpha == TexelAlpha::Premultiplied {
                    premultiply_rgba8(&mut staging);
                }
                let extent = Extent3d {
                    width: tile_width,
                    height: tile_height,
                    depth_or_array_layers: 1,
                };
                let texture = device.create_texture(&TextureDescriptor {
                    label: Some("Cached Image Tile"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &staging,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(
                            tile_width
                                * u32::try_from(bytes_per_pixel)
                                    .expect("BUG: a pixel takes at most 8 bytes"),
                        ),
                        rows_per_image: Some(tile_height),
                    },
                    extent,
                );
                size_bytes = size_bytes.saturating_add(staging.len());
                views.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
            }
        }
        Ok(UploadedTiles {
            grid: Self { layout, views },
            size_bytes,
        })
    }
}
