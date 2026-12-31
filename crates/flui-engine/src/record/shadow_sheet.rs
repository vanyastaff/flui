//! Lays the tiles of path shadows side by side in one texture (ADR-0428 §2).
//!
//! A shadow takes three passes: its silhouette, and a blur along each of two lines. Tiles that lie in
//! one texture take them together, so a page of shadows costs what one does. Two shadows of one
//! silhouette, blurred alike from the same place in a pixel, are one tile that both show.

use super::{
    command_ir::{DrawItem, PathShadowOp, Silhouette},
    sheet_layout::Tile,
    stage_geometry::ShadowTile,
    texel_map::TexelMap,
};

/// How many tiles a shadow is held against, the latest first, which bounds the work of a page whose
/// shadows all differ.
const HELD_AGAINST: usize = 32;

/// How far apart, in texels, two silhouettes may lie in their tiles and be one: what a rasteriser
/// rounds a vertex to.
const SAME_PLACE: f64 = 1.0 / 256.0;

/// The tile of a path shadow and where it lies.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SheetTile {
    pub(crate) tile: ShadowTile,
    /// The shadow it is of, counted among the items from the first one of its sheets, and while they are
    /// recorded from the first item.
    pub(crate) item: u32,
    /// Its sheet, counted from the first one of its plan.
    pub(crate) sheet: u32,
    /// Its first texel there.
    pub(crate) at: [u32; 2],
}

impl SheetTile {
    pub(crate) fn new(tile: ShadowTile, item: u32) -> Self {
        Self {
            tile,
            item,
            sheet: 0,
            at: [0; 2],
        }
    }

    /// Where a shadow whose own tile is `tile`, of the same look, shows this one in a sheet of `size`.
    pub(crate) fn shown_as(&self, tile: &ShadowTile, size: (u32, u32)) -> TexelMap {
        TexelMap {
            corner: tile.corner,
            texel: tile.texel,
            first: self.at,
            size,
        }
    }
}

/// The place among `tiles` of one that looks as `tile` of `op` does, whatever the colour of either:
/// `op_of` answers the shadow of one.
pub(crate) fn twin<'a>(
    tiles: &[SheetTile],
    (op, tile): (&PathShadowOp, &ShadowTile),
    op_of: impl Fn(&SheetTile) -> &'a PathShadowOp,
) -> Option<usize> {
    let Silhouette::Tiles {
        slot,
        generation,
        place,
    } = &op.silhouette
    else {
        return None;
    };
    let in_tile = |origin: [f64; 2], tile: &ShadowTile| {
        [0, 1].map(|axis| (origin[axis] - tile.origin[axis]) / tile.texel[axis])
    };
    let is_twin = |other: &SheetTile| {
        let cast = op_of(other);
        let Silhouette::Tiles {
            slot: other_slot,
            generation: other_generation,
            place: other_place,
        } = &cast.silhouette
        else {
            return false;
        };
        let (one, two) = (
            in_tile(place.origin, tile),
            in_tile(other_place.origin, &other.tile),
        );
        (slot, generation) == (other_slot, other_generation)
            && place.linear == other_place.linear
            && (tile.extent, tile.texel, tile.passes)
                == (other.tile.extent, other.tile.texel, other.tile.passes)
            && op.blur_style == cast.blur_style
            && (one.iter().zip(two)).all(|(one, two)| (one - two).abs() < SAME_PLACE)
    };
    let latest = tiles.len().saturating_sub(HELD_AGAINST);
    tiles[latest..]
        .iter()
        .rposition(is_twin)
        .map(|at| latest + at)
}

/// Has the path shadows of `items`, whose tiles the sheets of several lists held until the lists were joined, share
/// the passes of the first.
pub(crate) fn share_passes(items: &mut [DrawItem]) {
    let mut sheet = None;
    for item in items {
        if let DrawItem::PathShadow(op) = item
            && let Some(shown) = &mut op.shown_as
        {
            shown.sheet = *sheet.get_or_insert(shown.content);
        }
    }
}

impl PathShadowOp {
    /// How many texels the tile a segment shows holds.
    pub(crate) fn shown_texels(&self) -> f64 {
        let tile = (self.shown_as.and_then(|shown| shown.output)).and_then(|output| {
            ShadowTile::plan(self.device_bounds, self.blur, self.offset, output, u32::MAX)
        });
        tile.map_or(0.0, |tile| {
            f64::from(tile.extent.0) * f64::from(tile.extent.1)
        })
    }
}

impl Tile for SheetTile {
    fn extent(&self) -> (u32, u32) {
        self.tile.extent
    }

    fn put(&mut self, sheet: u32, at: [u32; 2]) {
        (self.sheet, self.at) = (sheet, at);
    }
}
