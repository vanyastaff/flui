//! The mip levels of an atlas page ([`PageLevels`]), and the levels of one image averaged on
//! the CPU as it is packed ([`PackedLevels`]).

/// The side of a cell of a page with levels, in texels of level zero: one texel of the last.
const CELL: u32 = 16;

/// The mip levels of an atlas page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageLevels {
    /// Level zero alone: the images drawn at `FilterQuality::Low` and `None`.
    One,
    /// Level zero and the four after it: the images drawn at `Medium` and `High`. An image
    /// takes whole cells of [`CELL`] texels, so each of its levels starts and ends on a
    /// whole texel of the page, and the texels of its cells past its own edge repeat it.
    Five,
}

impl PageLevels {
    /// The page of an image drawn with a mip chain, or with level zero alone.
    pub(crate) const fn of(has_chain: bool) -> Self {
        if has_chain { Self::Five } else { Self::One }
    }

    pub(crate) const fn count(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Five => CELL.ilog2() + 1,
        }
    }

    /// The bytes of an `RGBA8` page of `width` by `height` texels.
    pub(crate) fn page_bytes(self, width: u32, height: u32) -> u64 {
        (0..self.count())
            .map(|level| u64::from(width >> level) * u64::from(height >> level) * 4)
            .sum()
    }
}

/// `texels`, rounded up to whole cells.
pub(crate) const fn whole_cells(texels: u32) -> u32 {
    texels.next_multiple_of(CELL)
}

/// The levels of a [`PageLevels::Five`] page an `RGBA8` image fills, one at a time: level
/// zero its texels, each level after it the mean of two by two of the one before, each weighed by the
/// part of it that the image covers (ADR-0501 §2 has the same of a texture of its own).
///
/// A level's texels past the image's own repeat its last ones, so a read between the last
/// texel's centre and the image's edge takes the edge, and the mean of an odd last texel is
/// that texel.
pub(super) struct PackedLevels {
    /// `width * height` texels of this level.
    texels: Vec<u8>,
    width: usize,
    height: usize,
    /// The texels of them the image covers, the last of a side in part or whole.
    covered: [usize; 2],
    /// The image's sides at level zero.
    image: [usize; 2],
    /// Which level this is.
    level: u32,
}

impl PackedLevels {
    /// Level zero of an image of `width` by `height` `texels`, premultiplied or opaque.
    pub(super) fn new(texels: &[u8], width: u32, height: u32) -> Self {
        let image = [width as usize, height as usize];
        let mut level = Self::empty(
            [whole_cells(width) as usize, whole_cells(height) as usize],
            image,
            0,
        );
        let own_row = image[0] * 4;
        for (row, own) in level
            .texels
            .chunks_exact_mut(level.width * 4)
            .zip(texels.chunks_exact(own_row))
        {
            row[..own_row].copy_from_slice(own);
        }
        level.repeat_edges();
        level
    }

    /// Level `level` of an image of `image` texels, `width` by `height` with its repeats.
    fn empty([width, height]: [usize; 2], image: [usize; 2], level: u32) -> Self {
        let covered = image.map(|side| side.div_ceil(1 << level));
        Self {
            texels: vec![0; width * height * 4],
            width,
            height,
            covered,
            image,
            level,
        }
    }

    pub(super) fn texels(&self) -> &[u8] {
        &self.texels
    }

    pub(super) const fn size(&self) -> [u32; 2] {
        [self.width as u32, self.height as u32]
    }

    /// The level after this one.
    pub(super) fn halved(&self) -> Self {
        /// Two of a texel's four channels, each with room for a sum of four.
        const PAIR: u32 = 0x00FF_00FF;
        let mut next = Self::empty(
            [self.width / 2, self.height / 2],
            self.image,
            self.level + 1,
        );
        let row_bytes = self.width * 4;
        let [columns, rows] = next.covered;
        for (pair, out) in self
            .texels
            .chunks_exact(row_bytes * 2)
            .zip(next.texels.chunks_exact_mut(row_bytes / 2))
            .take(rows)
        {
            let (upper, lower) = pair.split_at(row_bytes);
            let blocks = upper
                .as_chunks::<8>()
                .0
                .iter()
                .zip(lower.as_chunks::<8>().0);
            for ((upper, lower), out) in blocks.zip(out.as_chunks_mut::<4>().0).take(columns) {
                let (upper, lower) = (u64::from_le_bytes(*upper), u64::from_le_bytes(*lower));
                let texels = [
                    upper as u32,
                    (upper >> 32) as u32,
                    lower as u32,
                    (lower >> 32) as u32,
                ];
                let mean = |shift: u32| {
                    let sum: u32 = texels.iter().map(|texel| (texel >> shift) & PAIR).sum();
                    ((sum + 0x0002_0002) >> 2) & PAIR
                };
                *out = (mean(0) | (mean(8) << 8)).to_le_bytes();
            }
        }
        self.weigh_edges(&mut next);
        next.repeat_edges();
        next
    }

    /// What the last texel along `axis` of the level after this one takes of the last two here:
    /// `None` where it takes them alike, or its second is a repeat of its first.
    fn edge_shares(&self, axis: usize) -> Option<[u32; 2]> {
        let whole = 1_usize << self.level;
        let last = self.image[axis] - (self.covered[axis] - 1) * whole;
        (self.covered[axis].is_multiple_of(2) && last < whole)
            .then_some([whole as u32, last as u32])
    }

    /// Averages the last column and the last row of `next`, the level after this one, again
    /// where the image covers a part of the texels they are taken from.
    fn weigh_edges(&self, next: &mut Self) {
        let shares = [self.edge_shares(0), self.edge_shares(1)];
        let [columns, rows] = next.covered;
        let mut weigh = |column: usize, row: usize| {
            let along = |axis: usize, is_last: bool| match shares[axis] {
                Some(shares) if is_last => shares,
                _ => [1, 1],
            };
            let (across, down) = (along(0, column + 1 == columns), along(1, row + 1 == rows));
            let total = (across[0] + across[1]) * (down[0] + down[1]);
            for channel in 0..4 {
                let mut sum = 0;
                for (y, down) in down.into_iter().enumerate() {
                    for (x, across) in across.into_iter().enumerate() {
                        let at = (2 * row + y) * self.width + 2 * column + x;
                        sum += u32::from(self.texels[at * 4 + channel]) * across * down;
                    }
                }
                next.texels[(row * next.width + column) * 4 + channel] =
                    ((sum + total / 2) / total) as u8;
            }
        };
        if shares[0].is_some() {
            (0..rows).for_each(|row| weigh(columns - 1, row));
        }
        if shares[1].is_some() {
            (0..columns).for_each(|column| weigh(column, rows - 1));
        }
    }

    /// Fills the texels past the image's own with its last column, then its last row.
    fn repeat_edges(&mut self) {
        let row_bytes = self.width * 4;
        let [columns, rows] = self.covered;
        if columns < self.width {
            for row in self.texels.chunks_exact_mut(row_bytes).take(rows) {
                let (own, past) = row.split_at_mut(columns * 4);
                let last: [u8; 4] = own[own.len() - 4..]
                    .try_into()
                    .expect("BUG: a texel is four bytes");
                for texel in past.as_chunks_mut::<4>().0 {
                    *texel = last;
                }
            }
        }
        for row in rows..self.height {
            self.texels
                .copy_within((rows - 1) * row_bytes..rows * row_bytes, row * row_bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first channel of every texel of a level, whose four channels are equal.
    fn greys(level: &PackedLevels) -> Vec<u8> {
        level
            .texels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|texel| {
                assert!(
                    texel.iter().all(|channel| channel == &texel[0]),
                    "{texel:?}"
                );
                texel[0]
            })
            .collect()
    }

    fn row_of(greys: &[u8]) -> PackedLevels {
        let texels: Vec<u8> = greys.iter().flat_map(|grey| [*grey; 4]).collect();
        PackedLevels::new(&texels, greys.len() as u32, 1)
    }

    /// Five texels fill one cell. Each level halves the ones before it, the odd last texel
    /// alone, and repeats its last texel to the end of the cell and down it.
    #[test]
    fn an_odd_last_texel_is_its_own_mean() {
        let level = row_of(&[0, 40, 100, 200, 255]);
        assert_eq!(level.size(), [16, 16]);
        let row = |level: &PackedLevels| greys(level)[..level.width].to_vec();
        assert_eq!(row(&level)[..6], [0, 40, 100, 200, 255, 255]);
        assert!(row(&level)[6..].iter().all(|grey| *grey == 255));

        let one = level.halved();
        assert_eq!(row(&one), [20, 150, 255, 255, 255, 255, 255, 255]);
        let two = one.halved();
        assert_eq!(row(&two), [85, 255, 255, 255]);
        let three = two.halved();
        assert_eq!(row(&three), [119, 119]);
        let four = three.halved();
        assert_eq!((row(&four), four.size()), (vec![119], [1, 1]));
        for level in [level, one, two, three, four] {
            let first = row(&level);
            assert!(
                greys(&level).chunks(level.width).all(|row| row == first),
                "one row, repeated down the cell"
            );
        }
    }

    /// The last texel of each level is the mean of the image's texels under it, whichever part of
    /// it they fill, along a row and down a column.
    ///
    /// Red-check: answer `None` in `PackedLevels::edge_shares`, for one axis or for both.
    /// ```diff
    /// src/resources/atlas/page_levels.rs
    /// -        (self.covered[axis].is_multiple_of(2) && last < whole)
    /// +        (axis == 1 && self.covered[axis].is_multiple_of(2) && last < whole)
    /// ```
    /// ```diff
    /// src/resources/atlas/page_levels.rs
    /// -        (self.covered[axis].is_multiple_of(2) && last < whole)
    /// +        (axis == 0 && self.covered[axis].is_multiple_of(2) && last < whole)
    /// ```
    /// ```diff
    /// src/resources/atlas/page_levels.rs
    /// -        (self.covered[axis].is_multiple_of(2) && last < whole)
    /// +        (false && self.covered[axis].is_multiple_of(2) && last < whole)
    /// ```
    #[test]
    fn a_partly_covered_texel_weighs_what_the_image_covers() {
        // Seven texels: the last of level one holds one of them, and of level two three.
        let greys_in = [0, 0, 0, 0, 0, 120, 240];
        let along: Vec<u8> = greys_in.iter().flat_map(|grey| [*grey; 4]).collect();
        for (width, height) in [(7, 1), (1, 7)] {
            let level = PackedLevels::new(&along, width, height);
            let two = level.halved().halved();
            assert_eq!(greys(&two)[if width > 1 { 1 } else { 4 }], 120);
            // Seven texels under one, (120 + 240) / 7.
            assert_eq!(greys(&two.halved())[0], 51);
        }
    }

    /// Every channel is averaged over the two rows and two columns by itself and rounded to
    /// the nearest code, halves up.
    #[test]
    fn a_mean_is_taken_channel_by_channel() {
        let texels = [
            [255, 0, 1, 255],
            [255, 0, 1, 255],
            [255, 1, 0, 255],
            [254, 1, 0, 252],
        ];
        let level = PackedLevels::new(texels.as_flattened(), 2, 2).halved();
        assert_eq!(level.texels()[..4], [255, 1, 1, 254]);
    }

    #[test]
    fn a_pages_bytes_are_its_levels() {
        assert_eq!(PageLevels::One.page_bytes(32, 16), 32 * 16 * 4);
        assert_eq!(
            PageLevels::Five.page_bytes(32, 16),
            (32 * 16 + 16 * 8 + 8 * 4 + 4 * 2 + 2) * 4
        );
    }
}
