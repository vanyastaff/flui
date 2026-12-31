//! The masks one pass asks for, side by side in as few textures as they fit.

use std::ops::Range;

use super::{
    kept::MaskKey,
    tiles::{MaskTile, MaskTiles, TILE},
};
use crate::record::{
    clip_contour::ClipContours,
    sheet_layout::{Tile, lay_out},
};

/// The sides of a texture of several masks are multiples of it, so masks that change a little from frame to
/// frame are drawn in the textures there are.
const SIDE_STEP: u32 = 64;

/// A mask that waits to be drawn, and the place it is given.
#[derive(Debug)]
pub(crate) struct SheetMask {
    pub(crate) key: MaskKey,
    pub(crate) contours: ClipContours,
    pub(crate) extent: (u32, u32),
    /// Whether it covers each of its pixels whole.
    pub(crate) whole: bool,
    /// In [`MaskSheets::tiles`].
    tiles: Range<usize>,
    /// Which of the textures holds it, and its first texel there.
    pub(crate) sheet: u32,
    pub(crate) at: [u32; 2],
}

impl SheetMask {
    pub(crate) fn new(
        key: MaskKey,
        contours: ClipContours,
        extent: (u32, u32),
        whole: bool,
    ) -> Self {
        Self {
            key,
            contours,
            extent,
            whole,
            tiles: 0..0,
            sheet: 0,
            at: [0; 2],
        }
    }
}

impl Tile for SheetMask {
    /// Each begins at a multiple of [`TILE`], from which a pixel finds its place in a tile.
    fn extent(&self) -> (u32, u32) {
        let (width, height) = self.extent;
        (width.next_multiple_of(TILE), height.next_multiple_of(TILE))
    }

    fn put(&mut self, sheet: u32, at: [u32; 2]) {
        (self.sheet, self.at) = (sheet, at);
    }
}

/// See the [module](self). Reused from pass to pass.
#[derive(Debug, Default)]
pub(crate) struct MaskSheets {
    masks: Vec<SheetMask>,
    tiles: Vec<MaskTile>,
    /// The tiles of one texture, as they are drawn there.
    placed: Vec<MaskTile>,
    order: Vec<u32>,
    extents: Vec<(u32, u32)>,
}

impl MaskSheets {
    pub(crate) fn clear(&mut self) {
        self.masks.clear();
        self.tiles.clear();
        self.extents.clear();
    }

    /// The number of the mask cut along `contours`, whose key is `key`, if it waits here.
    pub(crate) fn find(&self, key: MaskKey, contours: &ClipContours) -> Option<u32> {
        let is_it = |mask: &SheetMask| mask.key == key && mask.contours.cut_alike(contours);
        self.masks.iter().position(is_it).map(|at| at as u32)
    }

    /// Adds `mask`, whose coverage is `tiles`, and answers its number.
    pub(crate) fn add(&mut self, mut mask: SheetMask, tiles: &MaskTiles) -> u32 {
        let first = self.tiles.len();
        self.tiles.extend_from_slice(tiles.tiles());
        mask.tiles = first..self.tiles.len();
        self.masks.push(mask);
        (self.masks.len() - 1) as u32
    }

    pub(crate) fn masks(&self) -> &[SheetMask] {
        &self.masks
    }

    /// Gives each mask its place, and answers how many textures of at most `max_extent` texels a side
    /// hold them.
    pub(crate) fn lay_out(&mut self, max_extent: u32) -> usize {
        lay_out(
            &mut self.masks,
            max_extent,
            &mut self.order,
            &mut self.extents,
        );
        let stepped = |side: u32| side.next_multiple_of(SIDE_STEP).min(max_extent).max(side);
        for (sheet, extent) in (0..).zip(&mut self.extents) {
            let mut inside = self.masks.iter().filter(|mask| mask.sheet == sheet);
            *extent = match (inside.next(), inside.next()) {
                (Some(alone), None) => alone.extent,
                _ => (stepped(extent.0), stepped(extent.1)),
            };
        }
        self.extents.len()
    }

    /// The size of the texture `sheet`, and the tiles to draw it with.
    pub(crate) fn sheet(&mut self, sheet: usize) -> ((u32, u32), &[MaskTile]) {
        let extent = self.extents[sheet];
        self.placed.clear();
        for mask in &self.masks {
            if mask.sheet as usize == sheet {
                let tiles = &self.tiles[mask.tiles.clone()];
                self.placed
                    .extend(tiles.iter().map(|tile| tile.placed(mask.at, extent)));
            }
        }
        (extent, &self.placed)
    }

    /// Takes the masks of the texture `sheet`, which was drawn.
    pub(crate) fn take(&mut self, sheet: usize) -> impl Iterator<Item = SheetMask> {
        self.masks
            .extract_if(.., move |mask| mask.sheet as usize == sheet)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn capacity(&self) -> usize {
        self.masks.capacity()
            + self.tiles.capacity()
            + self.placed.capacity()
            + self.order.capacity()
            + self.extents.capacity()
    }
}
