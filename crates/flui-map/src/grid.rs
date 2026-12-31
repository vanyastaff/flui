//! The tiles of a level, and which of them a view shows.

use flui_sdk::geometry::{Offset, Size};

use crate::camera::MapCamera;
use crate::geo::World;

/// The deepest level there are tiles of: a column of it is still exact in any number it goes
/// through.
pub(crate) const DEEPEST: u8 = 30;

/// A tile as the servers count them: `x` columns east of the 180th meridian and `y` rows south of
/// the northern edge, on a level of 2^`level` by 2^`level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Tile {
    pub(crate) level: u8,
    pub(crate) x: u32,
    pub(crate) y: u32,
}

/// A place for a tile on the endless band the world repeats on: `column` counts on past the
/// 180th meridian, either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Cell {
    pub(crate) level: u8,
    pub(crate) column: i64,
    pub(crate) row: u32,
}

impl Cell {
    /// The tile that belongs there.
    pub(crate) fn tile(self) -> Tile {
        let wide = 1_i64 << self.level;
        Tile {
            level: self.level,
            x: u32::try_from(self.column.rem_euclid(wide)).unwrap_or(0),
            y: self.row,
        }
    }

    /// The cell `levels` above that holds this one, or `None` past the top.
    pub(crate) fn above(self, levels: u8) -> Option<Self> {
        Some(Self {
            level: self.level.checked_sub(levels)?,
            column: self.column >> levels,
            row: self.row >> levels,
        })
    }

    /// The four a level below that lie in this one.
    pub(crate) fn below(self) -> [Self; 4] {
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(right, down)| Self {
            level: self.level + 1,
            column: self.column * 2 + right,
            row: self.row * 2 + down,
        })
    }

    /// How far its middle is from `place`, squared, in tiles.
    fn distance_squared(self, place: Offset<f64>) -> f64 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a column is under 2^40: a view shows a few copies of 2^30"
        )]
        let column = self.column as f64;
        let away = Offset::new(
            column + 0.5 - place.dx,
            f64::from(self.row) + 0.5 - place.dy,
        );
        away.dx * away.dx + away.dy * away.dy
    }
}

/// How many tiles `level` has a side.
pub(crate) fn tiles_a_side(level: u8) -> f64 {
    f64::from(level).exp2()
}

/// Less of a tile than this at the edge of a view is nothing: it is what rounding makes of a tile
/// that only touches it.
const TOUCH: f64 = 1e-6;

/// The part of one row of a level that a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    level: u8,
    row: u32,
    /// The first column, and the one after the last.
    columns: (i64, i64),
}

/// Adds the parts of the rows of `level` that `camera` shows in a view of `view` to `spans`.
///
/// The view is a rectangle, turned over the level: row by row, only what lies in it is taken.
pub(crate) fn add_spans(camera: MapCamera, view: Size<f64>, level: u8, spans: &mut Vec<Span>) {
    if !(view.width > 0.0 && view.height > 0.0) {
        return;
    }
    let tiles = tiles_a_side(level);
    let on_level = |point| on_level(camera, view, level, point);
    let corners = [
        Offset::new(0.0, 0.0),
        Offset::new(view.width, 0.0),
        Offset::new(view.width, view.height),
        Offset::new(0.0, view.height),
    ]
    .map(on_level);
    let edges = [0, 1, 2, 3].map(|i| (corners[i], corners[(i + 1) % 4]));
    let top = corners.iter().fold(f64::INFINITY, |top, c| top.min(c.dy));
    let bottom = (corners.iter()).fold(f64::NEG_INFINITY, |bottom, c| bottom.max(c.dy));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "held to the rows of the level, 2^30 at most"
    )]
    let rows = (
        (top + TOUCH).floor().clamp(0.0, tiles) as u32,
        (bottom - TOUCH).ceil().clamp(0.0, tiles) as u32,
    );
    for row in rows.0..rows.1 {
        let (above, below) = (f64::from(row), f64::from(row) + 1.0);
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        for (from, to) in edges {
            let Some((a, b)) = part_between(from, to, above, below) else {
                continue;
            };
            left = left.min(a.min(b));
            right = right.max(a.max(b));
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a view shows a few copies of a level of 2^30 columns"
        )]
        let columns = ((left + TOUCH).floor() as i64, (right - TOUCH).ceil() as i64);
        if columns.0 < columns.1 {
            spans.push(Span {
                level,
                row,
                columns,
            });
        }
    }
}

/// Where `point` of a view is on `level`, in tiles.
fn on_level(camera: MapCamera, view: Size<f64>, level: u8, point: Offset<f64>) -> Offset<f64> {
    let tiles = tiles_a_side(level);
    let World { x, y } = camera.to_world(point, view);
    Offset::new(x * tiles, y * tiles)
}

/// The spans of each level in `spans`.
pub(crate) fn by_level(spans: &[Span]) -> impl Iterator<Item = &[Span]> {
    spans.chunk_by(|a, b| a.level == b.level)
}

/// Puts the cells of `spans`, all of one level, which `camera` shows in a view of `view`, into `cells`, the
/// nearest to the middle of the view first. What was there is gone; its room is used again.
pub(crate) fn cells_of(spans: &[Span], camera: MapCamera, view: Size<f64>, cells: &mut Vec<Cell>) {
    cells.clear();
    let Some(&Span { level, .. }) = spans.first() else {
        return;
    };
    for &Span { row, columns, .. } in spans {
        cells.extend((columns.0..columns.1).map(|column| Cell { level, column, row }));
    }
    let middle = Offset::new(view.width / 2.0, view.height / 2.0);
    let focus = on_level(camera, view, level, middle);
    cells.sort_unstable_by(|a, b| {
        a.distance_squared(focus)
            .total_cmp(&b.distance_squared(focus))
            // An order of its own for those as far, so that the same view asks the same way.
            .then_with(|| (a.row, a.column).cmp(&(b.row, b.column)))
    });
}

/// Where the part of the edge `from`..`to` that lies between two rows begins and ends across.
fn part_between(from: Offset<f64>, to: Offset<f64>, above: f64, below: f64) -> Option<(f64, f64)> {
    let (from, to) = if from.dy <= to.dy {
        (from, to)
    } else {
        (to, from)
    };
    if to.dy < above || from.dy > below {
        return None;
    }
    let down = to.dy - from.dy;
    let at = |y: f64| {
        if down > 0.0 {
            from.dx + (to.dx - from.dx) * ((y - from.dy) / down).clamp(0.0, 1.0)
        } else {
            from.dx
        }
    };
    if down > 0.0 {
        Some((at(above.max(from.dy)), at(below.min(to.dy))))
    } else {
        Some((from.dx, to.dx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Zoom;
    use crate::geo::GeoPoint;

    const VIEW: Size<f64> = Size::new(700.0, 500.0);
    const MIDDLE: Offset<f64> = Offset::new(350.0, 250.0);

    fn camera(latitude: f64, longitude: f64, zoom: f64) -> MapCamera {
        MapCamera::at(
            GeoPoint::try_new(latitude, longitude).expect("a place"),
            Zoom::new(zoom),
        )
    }

    fn covered(camera: MapCamera, view: Size<f64>, level: u8) -> Vec<Cell> {
        let mut cells = Vec::new();
        let mut spans = Vec::new();
        add_spans(camera, view, level, &mut spans);
        cells_of(&spans, camera, view, &mut cells);
        cells
    }

    /// Every point of the view lies in a cell of the list, and every cell has a point in the view.
    #[test]
    fn a_turned_view_asks_for_what_it_shows_and_no_more() {
        for bearing in [0.0, 17.0, 45.0, 90.0, 301.0] {
            for (longitude, zoom) in [(12.0, 6.4), (179.99, 9.0), (-3.0, 3.7)] {
                let camera = camera(41.0, longitude, zoom).facing(bearing);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a level is small"
                )]
                let level = zoom.round() as u8;
                let cells = covered(camera, VIEW, level);
                let mut seen = vec![false; cells.len()];
                for x in 0..=350 {
                    for y in 0..=250 {
                        let point = Offset::new(f64::from(x) * 2.0, f64::from(y) * 2.0);
                        let world = camera.to_world(point, VIEW);
                        let tiles = tiles_a_side(level);
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "inside the level"
                        )]
                        let cell = Cell {
                            level,
                            column: (world.x * tiles).floor() as i64,
                            row: (world.y * tiles).floor() as u32,
                        };
                        let found = cells.iter().position(|&it| it == cell);
                        seen[found.unwrap_or_else(|| panic!("{point:?} {cell:?}"))] = true;
                    }
                }
                let unseen = seen.iter().filter(|&&seen| !seen).count();
                assert!(unseen <= 1, "{unseen} of {} are not seen", cells.len());
            }
        }
    }

    #[test]
    fn a_view_on_the_grid_asks_for_no_tile_it_only_touches() {
        // At a whole zoom with a corner of four tiles in the middle, 512 by 512 points are four.
        let cells = covered(camera(0.0, 0.0, 3.0), Size::new(512.0, 512.0), 3);
        assert_eq!(cells.len(), 4, "{cells:?}");
    }

    #[test]
    fn the_nearest_to_the_middle_goes_first() {
        let camera = camera(41.0, 12.0, 8.0).facing(20.0);
        let cells = covered(camera, VIEW, 8);
        let world = camera.to_world(MIDDLE, VIEW);
        let tiles = tiles_a_side(8);
        let place = Offset::new(world.x * tiles, world.y * tiles);
        assert!(cells.len() > 4);
        assert!(cells.is_sorted_by_key(|cell| cell.distance_squared(place)));
    }

    #[test]
    fn a_cell_past_the_180th_meridian_shows_the_tile_from_the_other_side() {
        let cell = Cell {
            level: 4,
            column: -1,
            row: 3,
        };
        assert_eq!(
            cell.tile(),
            Tile {
                level: 4,
                x: 15,
                y: 3
            }
        );
        let above = cell.above(2).expect("a level above");
        assert_eq!((above.column, above.row), (-1, 0));
        let (tile, over) = (cell.tile(), above.tile());
        assert_eq!((over.x, over.y), (tile.x >> 2, tile.y >> 2));
        assert!(cell.above(1).expect("one above").below().contains(&cell));
        assert_eq!(cell.above(5), None);
    }
}
