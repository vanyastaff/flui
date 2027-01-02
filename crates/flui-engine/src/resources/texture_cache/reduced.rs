//! An image wider or taller than the device's texture side, held as the levels of its mip chain
//! that fit it (ADR-0457 §3): which level is the first of them, and its texels, each the mean of
//! the image's texels it covers ([`Reduction`]).

use flui_foundation::half_float;

use super::rows::write_in_bands;

/// The first level of the chain of an image of `size` that no side of is longer than `max_side`:
/// `0` where the image fits a texture itself.
pub(crate) fn first_level(size: [u32; 2], max_side: u32) -> u32 {
    let longer = size[0].max(size[1]);
    (0..u32::BITS)
        .find(|&level| longer >> level <= max_side.max(1))
        .unwrap_or(u32::BITS - 1)
}

/// The sides of level `level` of an image of `size`.
pub(crate) fn level_sides(size: [u32; 2], level: u32) -> [u32; 2] {
    size.map(|side| (side >> level).max(1))
}

/// How the texels of an image are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TexelStorage {
    /// `RGBA`, a byte a channel.
    Rgba8,
    /// `RGBA`, half a float a channel.
    Rgba16Float,
    /// One byte.
    R8,
}

impl TexelStorage {
    pub(crate) const fn bytes(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Rgba16Float => 8,
            Self::R8 => 1,
        }
    }
}

/// What the mean of texels is taken of, and how it is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mean {
    /// Of colours weighed by their alpha, which the mean is multiplied by.
    Premultiplied,
    /// Of colours weighed by their alpha, divided by it again: the colour of a transparent texel
    /// darkens no other.
    Straight,
    /// Of each channel by itself.
    Plain,
}

/// The texels a new texel covers along one axis: `lead` of the texel `first`, the whole of those
/// after it up to `last`, and `tail` of `last`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    first: usize,
    last: usize,
    lead: f32,
    tail: f32,
}

impl Span {
    /// The part of `side` texels that texel `at` of `reduced` covers, no fewer than one.
    fn new(at: u32, side: u32, reduced: u32) -> Self {
        let (at, side, reduced) = (u64::from(at), u64::from(side), u64::from(reduced));
        let (start, end) = (at * side, (at + 1) * side);
        let part = |of: u64| (of % reduced) as f32 / reduced as f32;
        Self {
            first: (start / reduced) as usize,
            last: (end / reduced) as usize,
            lead: 1.0 - part(start),
            tail: part(end),
        }
    }

    /// The sum of the texels covered, of a row of them.
    fn sum(&self, texels: &[[f32; 4]]) -> [f32; 4] {
        let mut total = texels[self.first].map(|channel| channel * self.lead);
        let mut add = |texel: &[f32; 4], share: f32| {
            for (total, channel) in total.iter_mut().zip(texel) {
                *total += channel * share;
            }
        };
        for texel in &texels[self.first + 1..self.last] {
            add(texel, 1.0);
        }
        if self.tail > 0.0 {
            add(&texels[self.last], self.tail);
        }
        total
    }
}

/// An image reduced to a level of its chain a row at a time, so that it takes no second image in
/// memory. A texel of the level is the mean of the image's texels it covers, each weighed by the
/// part it covers, as `mipmap_downsample.wgsl` makes one level of the one before it.
///
/// The rows of the image a row of the level covers are summed first, channel by channel, which the
/// processor does several channels at a time, and the columns of that sum once.
pub(crate) struct Reduction<'a> {
    texels: &'a [u8],
    texel_storage: TexelStorage,
    mean: Mean,
    size: [u32; 2],
    sides: [u32; 2],
    columns: Vec<Span>,
    /// The rows summed for a row of the level, a sum a texel of the image.
    rows: Vec<[f32; 4]>,
}

impl<'a> Reduction<'a> {
    /// Of an image of `size` texels to `sides`, no longer than its own.
    pub(crate) fn new(
        texels: &'a [u8],
        (texel_storage, mean): (TexelStorage, Mean),
        size: [u32; 2],
        sides: [u32; 2],
    ) -> Self {
        Self {
            texels,
            texel_storage,
            mean,
            size,
            sides,
            columns: (0..sides[0])
                .map(|at| Span::new(at, size[0], sides[0]))
                .collect(),
            rows: vec![[0.0; 4]; size[0] as usize],
        }
    }

    /// Writes the level into level zero of `texture`, whose sides are its own.
    pub(crate) fn write(mut self, queue: &wgpu::Queue, texture: &wgpu::Texture) {
        write_in_bands(queue, texture, self.texel_storage.bytes(), |row, band| {
            self.append_row(row, band);
        });
    }

    /// Puts row `row` of the level at the end of `band`.
    fn append_row(&mut self, row: u32, band: &mut Vec<u8>) {
        let span = Span::new(row, self.size[1], self.sides[1]);
        self.rows.fill([0.0; 4]);
        self.add(span.first, span.lead);
        for whole in span.first + 1..span.last {
            self.add(whole, 1.0);
        }
        if span.tail > 0.0 {
            self.add(span.last, span.tail);
        }
        let covered = [0, 1].map(|axis| f64::from(self.size[axis]) / f64::from(self.sides[axis]));
        let share = (1.0 / (covered[0] * covered[1] * self.whole())) as f32;
        for span in &self.columns {
            let mean = self.mean_of(span.sum(&self.rows).map(|channel| channel * share));
            match self.texel_storage {
                TexelStorage::Rgba8 => band.extend(mean.map(code)),
                TexelStorage::Rgba16Float => band.extend(
                    mean.map(|channel| half_float::encode(channel).to_le_bytes())
                        .as_flattened(),
                ),
                TexelStorage::R8 => band.push(code(mean[0])),
            }
        }
    }

    /// What [`Self::add`] counts a channel of one as.
    fn whole(&self) -> f64 {
        match (self.texel_storage, self.mean) {
            (TexelStorage::Rgba16Float, _) => 1.0,
            (TexelStorage::Rgba8, Mean::Premultiplied | Mean::Straight) => 255.0 * 255.0,
            (TexelStorage::Rgba8, Mean::Plain) | (TexelStorage::R8, _) => 255.0,
        }
    }

    /// The channels to store for the mean of what [`Self::add`] summed.
    fn mean_of(&self, [red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
        match self.mean {
            Mean::Premultiplied | Mean::Plain => [red, green, blue, alpha],
            Mean::Straight if alpha > 0.0 => [red / alpha, green / alpha, blue / alpha, alpha],
            Mean::Straight => [0.0; 4],
        }
    }

    /// Adds `share` of row `row` of the image to the sums.
    fn add(&mut self, row: usize, share: f32) {
        let row_bytes = self.size[0] as usize * self.texel_storage.bytes();
        let texels = &self.texels[row * row_bytes..][..row_bytes];
        let rows = self.rows.as_mut_slice();
        match (self.texel_storage, self.mean) {
            (TexelStorage::Rgba8, Mean::Plain) => {
                add_row(texels, share, rows, |texel: &[u8; 4]| texel.map(f32::from));
            }
            (TexelStorage::Rgba8, _) => add_row(texels, share, rows, weighed_codes),
            (TexelStorage::Rgba16Float, Mean::Plain) => add_row(texels, share, rows, plain_halves),
            (TexelStorage::Rgba16Float, _) => add_row(texels, share, rows, weighed_halves),
            (TexelStorage::R8, _) => add_row(texels, share, rows, |&[red]: &[u8; 1]| {
                [f32::from(red), 0.0, 0.0, 0.0]
            }),
        }
    }
}

/// The nearest code of a channel from 0 to 1.
fn code(channel: f32) -> u8 {
    // A saturating float-to-int cast.
    (channel * 255.0 + 0.5) as u8
}

/// The channels of a texel times its alpha, and its alpha, in parts of 255 squared.
fn weighed_codes(&[red, green, blue, alpha]: &[u8; 4]) -> [f32; 4] {
    [red, green, blue, u8::MAX].map(|channel| f32::from(u16::from(channel) * u16::from(alpha)))
}

fn plain_halves(texel: &[u8; 8]) -> [f32; 4] {
    let channel = |at: usize| half_float::decode(u16::from_le_bytes([texel[at], texel[at + 1]]));
    [channel(0), channel(2), channel(4), channel(6)]
}

fn weighed_halves(texel: &[u8; 8]) -> [f32; 4] {
    let [red, green, blue, alpha] = plain_halves(texel);
    [red * alpha, green * alpha, blue * alpha, alpha]
}

/// Adds `share` of what `read` makes of each texel to its sum.
#[inline]
fn add_row<const BYTES: usize>(
    texels: &[u8],
    share: f32,
    sums: &mut [[f32; 4]],
    read: impl Fn(&[u8; BYTES]) -> [f32; 4],
) {
    for (sum, texel) in sums.iter_mut().zip(texels.as_chunks::<BYTES>().0) {
        let texel = read(texel);
        for (sum, channel) in sum.iter_mut().zip(texel) {
            *sum += channel * share;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reduced(
        texels: &[u8],
        how: (TexelStorage, Mean),
        size: [u32; 2],
        sides: [u32; 2],
    ) -> Vec<u8> {
        let mut reduction = Reduction::new(texels, how, size, sides);
        let mut rows = Vec::new();
        for row in 0..sides[1] {
            reduction.append_row(row, &mut rows);
        }
        rows
    }

    /// Every texel of a level is the mean of the texels it covers, by the parts of them it covers,
    /// where a side is odd as well: against the integral in `f64`.
    ///
    /// Red-check: take `lead` for a whole texel.
    /// ```diff
    /// src/resources/texture_cache/reduced.rs
    /// -            lead: 1.0 - part(start),
    /// +            lead: 1.0,
    /// ```
    ///
    /// Red-check: take `tail` for a whole texel.
    /// ```diff
    /// src/resources/texture_cache/reduced.rs
    /// -            tail: part(end),
    /// +            tail: 1.0,
    /// ```
    ///
    /// Red-check: keep the line of another row.
    /// ```diff
    /// src/resources/texture_cache/reduced.rs
    /// -        self.rows.fill([0.0; 4]);
    /// ```
    #[test]
    fn a_texel_is_the_mean_of_what_it_covers() {
        for (size, level) in [([12, 8], 2), ([13, 11], 1), ([37, 5], 2), ([5, 90], 4)] {
            let [width, height] = size;
            let texel = |x: u32, y: u32| {
                [
                    x * 37 + y * 11,
                    x * 5 + y * 59,
                    x * y * 7,
                    40 + (x * 83 + y * 29) % 216,
                ]
                .map(|channel| (channel % 256) as u8)
            };
            let texels = (0..height)
                .flat_map(|y| (0..width).flat_map(move |x| texel(x, y)))
                .collect::<Vec<u8>>();
            let sides = level_sides(size, level);
            let mean = |x: u32, y: u32| {
                let part = |at: u32, side: u32, reduced: u32, of: u32| {
                    let covered = f64::from(side) / f64::from(reduced);
                    let (start, end) = (f64::from(at) * covered, f64::from(at + 1) * covered);
                    let held = end.min(f64::from(of + 1)) - start.max(f64::from(of));
                    held.max(0.0) / covered
                };
                let mut sum = [0.0; 4];
                for row in 0..height {
                    for column in 0..width {
                        let share =
                            part(x, width, sides[0], column) * part(y, height, sides[1], row);
                        let [red, green, blue, alpha] =
                            texel(column, row).map(|channel| f64::from(channel) / 255.0);
                        for (sum, channel) in
                            sum.iter_mut()
                                .zip([red * alpha, green * alpha, blue * alpha, alpha])
                        {
                            *sum += channel * share;
                        }
                    }
                }
                sum
            };
            let premultiplied = reduced(
                &texels,
                (TexelStorage::Rgba8, Mean::Premultiplied),
                size,
                sides,
            );
            let straight = reduced(&texels, (TexelStorage::Rgba8, Mean::Straight), size, sides);
            for y in 0..sides[1] {
                for x in 0..sides[0] {
                    let [red, green, blue, alpha] = mean(x, y);
                    let at = ((y * sides[0] + x) * 4) as usize;
                    for (stored, expected) in [
                        (&premultiplied, [red, green, blue, alpha]),
                        (&straight, [red / alpha, green / alpha, blue / alpha, alpha]),
                    ] {
                        for (stored, expected) in stored[at..at + 4].iter().zip(expected) {
                            let apart = (f64::from(*stored) - expected * 255.0).abs();
                            assert!(apart < 0.51, "{size:?} to {sides:?} at {x}, {y}: {apart}");
                        }
                    }
                }
            }
        }
    }

    /// A colour that every texel has stays what it is in every storage, and a transparent texel
    /// darkens no straight one.
    #[test]
    fn an_even_colour_keeps_its_codes() {
        let size = [7, 5];
        let sides = level_sides(size, 1);
        let count = 35;
        let opaque = [201, 17, 255, 255].repeat(count);
        for mean in [Mean::Plain, Mean::Premultiplied, Mean::Straight] {
            let kept = reduced(&opaque, (TexelStorage::Rgba8, mean), size, sides);
            assert_eq!(kept, [201, 17, 255, 255].repeat(6), "{mean:?}");
        }
        let halves = [1.5_f32, 0.25, 2.0, 0.5]
            .map(|channel| half_float::encode(channel).to_le_bytes())
            .concat();
        for mean in [Mean::Plain, Mean::Straight] {
            let kept = reduced(
                &halves.repeat(count),
                (TexelStorage::Rgba16Float, mean),
                size,
                sides,
            );
            assert_eq!(kept, halves.repeat(6), "{mean:?}");
        }
        let kept = reduced(&[93; 35], (TexelStorage::R8, Mean::Plain), size, sides);
        assert_eq!(kept, [93; 6]);

        let holed = [[201, 17, 255, 255], [0, 0, 0, 0]].concat().repeat(8);
        let kept = reduced(
            &holed,
            (TexelStorage::Rgba8, Mean::Straight),
            [4, 4],
            [2, 2],
        );
        assert_eq!(kept, [201, 17, 255, 128].repeat(4));
    }

    #[test]
    fn the_first_level_is_the_largest_that_fits() {
        for (size, side, level) in [
            ([32, 8], 32, 0),
            ([33, 8], 32, 1),
            ([8, 66], 32, 2),
            ([20_000, 10_000], 8192, 2),
            ([u32::MAX, 1], 1, 31),
        ] {
            assert_eq!(first_level(size, side), level, "{size:?}");
        }
        assert_eq!(level_sides([20_000, 3], 2), [5000, 1]);
    }
}
