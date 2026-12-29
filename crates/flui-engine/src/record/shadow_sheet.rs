//! Lays the tiles of path shadows side by side in one texture (ADR-0428 §2).
//!
//! A shadow takes three passes: its silhouette, and a blur along each of two lines. Tiles that lie in
//! one texture take them together, so a page of shadows costs what one does. Two shadows of one
//! silhouette, blurred alike from the same place in a pixel, are one tile that both show.

use flui_foundation::ShortSort as _;

use super::{
    command_ir::{PathShadowOp, Silhouette},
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

/// How many texels of a sheet may lie empty where its tiles are fewer: what the three passes of another
/// sheet cost, as `layer_share` weighs a pass.
const EMPTY: f64 = 131_072.0;

/// Gives each of `tiles` its place, in rows of falling height, and adds the sizes of the sheets they
/// take to `sheets`: one, unless they are more than a texture of `max_extent` holds, or of shapes so
/// unlike that more than half of it, and more than [`EMPTY`] texels, would lie empty. `order` is room to
/// sort them in.
pub(crate) fn lay_out(
    tiles: &mut [SheetTile],
    max_extent: u32,
    order: &mut Vec<u32>,
    sheets: &mut Vec<(u32, u32)>,
) {
    let area = |tile: &SheetTile| {
        let (width, height) = tile.tile.extent;
        f64::from(width) * f64::from(height)
    };
    let widest = tiles.iter().map(|tile| tile.tile.extent.0).max();
    let Some(widest) = widest else {
        return;
    };
    let square = tiles.iter().map(area).sum::<f64>().sqrt().ceil();
    // Never narrower than a tile, which `ShadowTile::plan` holds to `max_extent`.
    let width = (square.min(f64::from(max_extent)) as u32).max(widest);

    order.clear();
    order.extend(0..tiles.len() as u32);
    order.sort_short_by_key(|&at| {
        let (width, height) = tiles[at as usize].tile.extent;
        std::cmp::Reverse((height, width))
    });
    let first = sheets.len();
    let (mut corner, mut row) = ([0; 2], 0);
    let mut held = 0.0;
    sheets.push((0, 0));
    for &at in &*order {
        let placed = &mut tiles[at as usize];
        let (across, down) = placed.tile.extent;
        if corner[0] + across > width {
            corner = [0, corner[1] + row];
            row = 0;
        }
        let texels = area(placed);
        let grown = sheets.last().map_or((0, 0), |sheet| {
            (
                sheet.0.max(corner[0] + across),
                sheet.1.max(corner[1] + down),
            )
        });
        let empty = f64::from(grown.0) * f64::from(grown.1) - (held + texels);
        if grown.1 > max_extent || empty > (held + texels).max(EMPTY) {
            sheets.push((0, 0));
            (corner, row, held) = ([0; 2], 0, 0.0);
        }
        placed.sheet = (sheets.len() - 1 - first) as u32;
        placed.at = corner;
        corner[0] += across;
        row = row.max(down);
        held += texels;
        if let Some(sheet) = sheets.last_mut() {
            *sheet = (sheet.0.max(corner[0]), sheet.1.max(corner[1] + down));
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::paint::{FilterLength, ImageFilter};

    use super::{SheetTile, lay_out};
    use crate::record::stage_geometry::ShadowTile;

    fn tile_of((width, height): (u32, u32)) -> SheetTile {
        let blur = ImageFilter::device_sigma([FilterLength::new(1.0); 2], &Matrix4::IDENTITY);
        let everything = Rect::from_ltrb(0.0, 0.0, 1000.0, 1000.0);
        let drawn = Rect::from_ltrb(400.0, 400.0, 410.0, 410.0);
        let mut tile = ShadowTile::plan(drawn, blur, [0.0; 2], everything, 8192)
            .expect("a visible shadow has a tile");
        tile.extent = (width, height);
        SheetTile::new(tile, 0)
    }

    /// Lays `sizes` out, holds every tile to its sheet and apart from the others, and answers the sheets.
    fn laid_out(sizes: &[(u32, u32)], max_extent: u32) -> Vec<(u32, u32)> {
        let mut tiles: Vec<_> = sizes.iter().copied().map(tile_of).collect();
        let mut sheets = Vec::new();
        lay_out(&mut tiles, max_extent, &mut Vec::new(), &mut sheets);
        let ends = |tile: &SheetTile| {
            let (width, height) = tile.tile.extent;
            [tile.at[0] + width, tile.at[1] + height]
        };
        for (at, one) in tiles.iter().enumerate() {
            let sheet = sheets[one.sheet as usize];
            assert!(
                ends(one)[0] <= sheet.0 && ends(one)[1] <= sheet.1,
                "{one:?} in {sheet:?}"
            );
            for two in tiles[..at].iter().filter(|two| two.sheet == one.sheet) {
                let apart = [0, 1]
                    .map(|axis| ends(one)[axis] <= two.at[axis] || ends(two)[axis] <= one.at[axis]);
                assert!(apart[0] || apart[1], "{one:?} lies on {two:?}");
            }
        }
        assert!(
            sheets
                .iter()
                .all(|sheet| sheet.0.max(sheet.1) <= max_extent)
        );
        sheets
    }

    #[test]
    fn tiles_of_a_sheet_lie_apart_and_fill_it() {
        assert_eq!(laid_out(&[], 8192), []);
        assert_eq!(
            laid_out(&[(70, 31)], 8192),
            [(70, 31)],
            "one tile is its sheet"
        );
        assert_eq!(laid_out(&[(100, 100); 24], 8192), [(400, 600)]);
        let sizes: Vec<_> = (0..97_u32)
            .map(|at| (3 + at * 37 % 90, 2 + at * 53 % 70))
            .collect();
        let [sheet] = laid_out(&sizes, 8192)[..] else {
            panic!("one texture holds them");
        };
        let area: u32 = sizes.iter().map(|(width, height)| width * height).sum();
        assert!(
            sheet.0 * sheet.1 < area * 5 / 4,
            "{sheet:?} for {area} texels"
        );
    }

    #[test]
    fn tiles_past_a_texture_take_another() {
        assert_eq!(laid_out(&[(60, 60); 3], 64), [(60, 60); 3]);
        assert_eq!(laid_out(&[(32, 64), (64, 64), (32, 64)], 64).len(), 2);
        assert_eq!(laid_out(&[(64, 1), (1, 64)], 64).len(), 2);
    }

    /// A wide tile and a tall one would leave the texture of both empty.
    #[test]
    fn tiles_of_unlike_shapes_take_a_sheet_each() {
        assert_eq!(
            laid_out(&[(1200, 32), (32, 780)], 8192),
            [(32, 780), (1200, 32)]
        );
        assert_eq!(laid_out(&[(200, 32), (32, 180)], 8192).len(), 1);
    }
}
