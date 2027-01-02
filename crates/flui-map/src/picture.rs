//! What a map draws: the tiles of the level that are here, and what stands in for the others.

use crate::grid::Cell;

/// One picture of the list, drawn over what goes before it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DrawnPicture {
    /// Whose picture, and where all of it lies.
    pub(crate) cell: Cell,
    /// The part of it that is drawn.
    pub(crate) part: Part,
    /// How much of it is seen, from 0 to 1.
    pub(crate) alpha: f32,
}

/// A rectangle of a tile, in the tiles of a level `deeper` than its own: columns from `left` to
/// below `right`, rows from `top` to below `bottom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) deeper: u8,
    pub(crate) left: u32,
    pub(crate) top: u32,
    pub(crate) right: u32,
    pub(crate) bottom: u32,
}

impl Part {
    /// All of a tile.
    pub(crate) const WHOLE: Self = Self {
        deeper: 0,
        left: 0,
        top: 0,
        right: 1,
        bottom: 1,
    };

    /// The place of `cell` in the one `levels` above it.
    fn of(cell: Cell, levels: u8) -> Self {
        let within = |at: i64| u32::try_from(at & ((1_i64 << levels) - 1)).unwrap_or(0);
        let (left, top) = (within(cell.column), within(i64::from(cell.row)));
        Self {
            deeper: levels,
            left,
            top,
            right: left + 1,
            bottom: top + 1,
        }
    }

    /// The least part that holds both.
    fn with(self, other: Self) -> Self {
        Self {
            deeper: self.deeper,
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// Lists into `drawn_pictures` what shows `cells`, a level of a map, where `here` tells how much of
/// a cell's own tile is seen, `None` where it is not here. What was in `drawn_pictures` is gone.
///
/// Where a tile lacks, the nearest one above it that is here shows the place, softer, and those of
/// the four below that are here lie over it. A source that is `see_through` has neither: they would
/// be seen through its tiles.
pub(crate) fn compose(
    cells: &[Cell],
    see_through: bool,
    here: impl Fn(Cell) -> Option<f32>,
    drawn_pictures: &mut Vec<DrawnPicture>,
) {
    drawn_pictures.clear();
    if !see_through {
        for &cell in cells {
            if here(cell).is_some_and(|alpha| alpha >= 1.0) {
                continue;
            }
            let above = (1..=cell.level)
                .find_map(|levels| cell.above(levels).filter(|&above| here(above).is_some()));
            let Some(above) = above else {
                continue;
            };
            let part = Part::of(cell, cell.level - above.level);
            match drawn_pictures.iter_mut().find(|it| it.cell == above) {
                Some(stands_in) => stands_in.part = stands_in.part.with(part),
                None => drawn_pictures.push(DrawnPicture {
                    cell: above,
                    part,
                    alpha: 1.0,
                }),
            }
        }
        // The softest lies at the bottom.
        drawn_pictures.sort_unstable_by_key(|it| (it.cell.level, it.cell.row, it.cell.column));
        for &cell in cells {
            if here(cell).is_some() || cell.level >= crate::grid::DEEPEST {
                continue;
            }
            drawn_pictures.extend(
                (cell.below().into_iter())
                    .filter(|&below| here(below).is_some())
                    .map(|cell| DrawnPicture {
                        cell,
                        part: Part::WHOLE,
                        alpha: 1.0,
                    }),
            );
        }
    }
    drawn_pictures.extend(cells.iter().filter_map(|&cell| {
        here(cell).map(|alpha| DrawnPicture {
            cell,
            part: Part::WHOLE,
            alpha,
        })
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn cell(level: u8, column: i64, row: u32) -> Cell {
        Cell { level, column, row }
    }

    fn whole(cell: Cell, alpha: f32) -> DrawnPicture {
        DrawnPicture {
            cell,
            part: Part::WHOLE,
            alpha,
        }
    }

    fn composed(cells: &[Cell], see_through: bool, here: &[(Cell, f32)]) -> Vec<DrawnPicture> {
        let mut drawn_pictures = vec![whole(cell(0, 0, 0), 1.0)];
        let of = |cell| here.iter().find(|it| it.0 == cell).map(|it| it.1);
        compose(cells, see_through, of, &mut drawn_pictures);
        drawn_pictures
    }

    const FOUR: [Cell; 4] = [cell(5, -1, 6), cell(5, 0, 6), cell(5, -1, 7), cell(5, 0, 7)];

    #[test]
    fn tiles_that_are_here_are_all_there_is() {
        let here = FOUR.map(|cell| (cell, 1.0));
        assert_eq!(
            composed(&FOUR, false, &here),
            FOUR.map(|cell| whole(cell, 1.0))
        );
    }

    /// Two lack that one tile above holds: it is drawn once, the strip of it they are in, under
    /// everything else.
    #[test]
    fn a_tile_above_stands_in_once_for_all_it_holds() {
        let above = cell(3, 0, 1);
        let here = [(FOUR[0], 1.0), (FOUR[2], 1.0), (above, 1.0)];
        assert_eq!(
            composed(&FOUR, false, &here),
            [
                DrawnPicture {
                    cell: above,
                    part: Part {
                        deeper: 2,
                        left: 0,
                        top: 2,
                        right: 1,
                        bottom: 4,
                    },
                    alpha: 1.0,
                },
                whole(FOUR[0], 1.0),
                whole(FOUR[2], 1.0),
            ]
        );
        assert_eq!(
            composed(&FOUR, true, &here),
            [whole(FOUR[0], 1.0), whole(FOUR[2], 1.0)],
            "a layer one sees through has no stand-ins"
        );
    }

    #[test]
    fn what_fades_in_has_its_stand_in_under_it() {
        let above = cell(4, 0, 3);
        let here = [(FOUR[1], 0.25), (above, 1.0)];
        let drawn_pictures = composed(&FOUR[1..2], false, &here);
        assert_eq!(
            drawn_pictures
                .iter()
                .map(|it| (it.cell, it.alpha))
                .collect::<Vec<_>>(),
            [(above, 1.0), (FOUR[1], 0.25)]
        );
    }

    /// After a step out, the four of the level before fill the place of one, and the nearer they
    /// are to the level the later they are drawn.
    #[test]
    fn those_below_lie_over_the_one_above() {
        let [a, b, ..] = FOUR[1].below();
        let above = cell(2, 0, 0);
        let here = [(a, 1.0), (b, 1.0), (above, 1.0)];
        let drawn_pictures = composed(&FOUR[1..2], false, &here);
        assert_eq!(
            drawn_pictures.iter().map(|it| it.cell).collect::<Vec<_>>(),
            [above, a, b]
        );
        assert_eq!(composed(&FOUR, false, &[]), []);
    }
}
