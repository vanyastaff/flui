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
/// zero its texels, each level after it the mean of two by two of the one before.
///
/// A level's texels past the image's own repeat its last ones, so a read between the last
/// texel's centre and the image's edge takes the edge, and the mean of an odd last texel is
/// that texel.
pub(super) struct PackedLevels {
    /// `width * height` texels of this level.
    texels: Vec<u8>,
    width: usize,
    height: usize,
    /// The part of them the image covers.
    covered: [usize; 2],
}

impl PackedLevels {
    /// Level zero of an image of `width` by `height` `texels`, premultiplied or opaque.
    pub(super) fn new(texels: &[u8], width: u32, height: u32) -> Self {
        let covered = [width as usize, height as usize];
        let mut level = Self::empty(
            [whole_cells(width) as usize, whole_cells(height) as usize],
            covered,
        );
        let own_row = covered[0] * 4;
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

    fn empty([width, height]: [usize; 2], covered: [usize; 2]) -> Self {
        Self {
            texels: vec![0; width * height * 4],
            width,
            height,
            covered,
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
            self.covered.map(|side| side.div_ceil(2)),
        );
        let row_bytes = self.width * 4;
        for (pair, out) in self
            .texels
            .chunks_exact(row_bytes * 2)
            .zip(next.texels.chunks_exact_mut(row_bytes / 2))
            .take(next.covered[1])
        {
            let (upper, lower) = pair.split_at(row_bytes);
            let blocks = upper
                .as_chunks::<8>()
                .0
                .iter()
                .zip(lower.as_chunks::<8>().0);
            for ((upper, lower), out) in blocks.zip(out.as_chunks_mut::<4>().0) {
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
        next.repeat_edges();
        next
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
        assert_eq!(row(&three), [170, 170]);
        let four = three.halved();
        assert_eq!((row(&four), four.size()), (vec![170], [1, 1]));
        for level in [level, one, two, three, four] {
            let first = row(&level);
            assert!(
                greys(&level).chunks(level.width).all(|row| row == first),
                "one row, repeated down the cell"
            );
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
