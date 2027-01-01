//! Lays tiles side by side in textures, so that a pass draws the tiles of many contents (ADR-0429 §4).

use flui_foundation::ShortSort as _;

use super::backdrop_share::STARTING_PIXELS;

/// What takes a place in a sheet.
pub(crate) trait Tile {
    /// Its size in texels.
    fn extent(&self) -> (u32, u32);

    /// Puts it into `sheet`, counted from the first of its layout, with its first texel at `at`.
    fn put(&mut self, sheet: u32, at: [u32; 2]);
}

/// Gives each of `tiles` its place, in rows of falling height, and adds the sizes of the sheets they
/// take to `sheets`: one, unless they are more than a texture of `max_extent` holds, or of shapes so
/// unlike that more than half of it, and more than the price of a pass, would lie empty. `order` is room to
/// sort them in.
pub(crate) fn lay_out<T: Tile>(
    tiles: &mut [T],
    max_extent: u32,
    order: &mut Vec<u32>,
    sheets: &mut Vec<(u32, u32)>,
) {
    let area = |tile: &T| {
        let (width, height) = tile.extent();
        f64::from(width) * f64::from(height)
    };
    let widest = tiles.iter().map(|tile| tile.extent().0).max();
    let Some(widest) = widest else {
        return;
    };
    let square = tiles.iter().map(area).sum::<f64>().sqrt().ceil();
    // Never narrower than a tile, which whoever planned it holds to `max_extent`.
    let width = (square.min(f64::from(max_extent)) as u32).max(widest);

    order.clear();
    order.extend(0..tiles.len() as u32);
    order.sort_short_by_key(|&at| {
        let (width, height) = tiles[at as usize].extent();
        std::cmp::Reverse((height, width))
    });
    let first = sheets.len();
    let (mut corner, mut row) = ([0; 2], 0);
    let mut held = 0.0;
    sheets.push((0, 0));
    for &at in &*order {
        let placed = &mut tiles[at as usize];
        let (across, down) = placed.extent();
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
        if grown.1 > max_extent || empty > (held + texels).max(STARTING_PIXELS) {
            sheets.push((0, 0));
            (corner, row, held) = ([0; 2], 0, 0.0);
        }
        placed.put((sheets.len() - 1 - first) as u32, corner);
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
    use super::{Tile, lay_out};

    #[derive(Debug)]
    struct SheetItem {
        extent: (u32, u32),
        sheet: u32,
        at: [u32; 2],
    }

    impl Tile for SheetItem {
        fn extent(&self) -> (u32, u32) {
            self.extent
        }

        fn put(&mut self, sheet: u32, at: [u32; 2]) {
            (self.sheet, self.at) = (sheet, at);
        }
    }

    fn tile_of(extent: (u32, u32)) -> SheetItem {
        SheetItem {
            extent,
            sheet: 0,
            at: [0; 2],
        }
    }

    /// Lays `sizes` out, holds every tile to its sheet and apart from the others, and answers the sheets.
    fn laid_out(sizes: &[(u32, u32)], max_extent: u32) -> Vec<(u32, u32)> {
        let mut tiles: Vec<_> = sizes.iter().copied().map(tile_of).collect();
        let mut sheets = Vec::new();
        lay_out(&mut tiles, max_extent, &mut Vec::new(), &mut sheets);
        let ends = |tile: &SheetItem| {
            let (width, height) = tile.extent;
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
