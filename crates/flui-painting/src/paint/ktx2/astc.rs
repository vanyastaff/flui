//! The header of an `ASTC` block of 4 by 4 texels: how its weights and the ends of its lines of
//! colour are encoded (Khronos Data Format Specification, "ASTC Compressed Texture Image
//! Formats").

/// The `count` bits of `block` from bit `from` on.
pub(super) fn bits(block: u128, from: u32, count: u32) -> u32 {
    ((block >> from) & ((1 << count) - 1)) as u32
}

/// What a well-formed block holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AstcBlock {
    /// One colour, by its alpha.
    Colour { alpha: u16 },
    /// Lines of colour, one a partition: how the ends of the first `partitions` are encoded.
    Lines { ends: [u32; 4], partitions: usize },
}

impl AstcBlock {
    /// Reads `block`; `None` for one the format calls illegal, which a device shows as magenta.
    pub(super) fn read(block: &[u8; 16]) -> Option<Self> {
        let word = u128::from_le_bytes(*block);
        if bits(word, 0, 9) == 0x1FC {
            return Self::read_colour(word);
        }
        let Weights { count, bits: used } = Weights::of(bits(word, 0, 11))?;
        let partitions = bits(word, 11, 2) + 1;
        let is_dual = Weights::is_dual(bits(word, 0, 11));
        if count > 64 || !(24..=96).contains(&used) || (is_dual && partitions == 4) {
            return None;
        }
        // The bits that lie right below the weights: how the ends of later partitions are
        // encoded, and which channel the second plane of weights is for.
        let mut below = 128 - used;
        let mut ends = [0; 4];
        let head;
        if partitions == 1 {
            ends[0] = bits(word, 13, 4);
            head = 17;
        } else {
            head = 29;
            let class = bits(word, 23, 2);
            if class == 0 {
                ends = [bits(word, 25, 4); 4];
            } else {
                // A bit of class for each partition, then two for its encoding within it. Four
                // of these are in the head.
                let rest = 3 * partitions - 4;
                below = below.checked_sub(rest)?;
                let encodings = bits(word, 25, 4) | (bits(word, below, rest) << 4);
                for (at, ends) in (0..partitions).zip(&mut ends) {
                    let class = class - 1 + ((encodings >> at) & 1);
                    *ends = class * 4 + ((encodings >> (partitions + 2 * at)) & 3);
                }
            }
        }
        if is_dual {
            below = below.checked_sub(2)?;
        }
        let partitions = partitions as usize;
        let numbers: u32 = ends[..partitions]
            .iter()
            .map(|ends| (ends / 4 + 1) * 2)
            .sum();
        // The ends are numbers of six values at the least: thirteen bits for five.
        let room = below.checked_sub(head)?;
        (numbers <= 18 && room >= (numbers * 13).div_ceil(5))
            .then_some(Self::Lines { ends, partitions })
    }

    /// A block of one colour. Bit 9 marks half floats, which a format of `RGBA8` texels does not
    /// have. Its extent is four numbers of thirteen bits, in order or all ones.
    fn read_colour(word: u128) -> Option<Self> {
        let extent = [12, 25, 38, 51].map(|from| bits(word, from, 13));
        let is_in_order = extent[0] < extent[1] && extent[2] < extent[3];
        let is_everywhere = extent == [0x1FFF; 4];
        (bits(word, 9, 1) == 0 && bits(word, 10, 2) == 3 && (is_in_order || is_everywhere))
            .then_some(Self::Colour {
                alpha: bits(word, 112, 16) as u16,
            })
    }
}

/// The weights of a block.
struct Weights {
    count: u32,
    bits: u32,
}

impl Weights {
    /// By the eleven bits of block mode; `None` for a reserved one, and for a grid of weights
    /// larger than the block.
    fn of(mode: u32) -> Option<Self> {
        let field = |from: u32, count: u32| (mode >> from) & ((1 << count) - 1);
        let (a, b) = (field(5, 2), field(7, 2));
        let is_plain = field(0, 2) != 0;
        let (range, [columns, rows]) = if is_plain {
            let grid = match field(2, 2) {
                0 => [b + 4, a + 2],
                1 => [b + 8, a + 2],
                2 => [a + 2, b + 8],
                _ if b >= 2 => [b, a + 2],
                _ => [a + 2, b + 6],
            };
            (field(0, 2), grid)
        } else {
            let grid = match (b, a) {
                (0, _) => [12, a + 2],
                (1, _) => [a + 2, 12],
                (2, _) => [a + 6, field(9, 2) + 6],
                (_, 0) => [6, 10],
                (_, 1) => [10, 6],
                _ => return None,
            };
            (field(2, 2), grid)
        };
        if columns > 4 || rows > 4 {
            return None;
        }
        let range = (range * 2 + field(4, 1)).checked_sub(2)? + field(9, 1) * 6;
        let count = columns * rows * if Self::is_dual(mode) { 2 } else { 1 };
        // How many values a weight has: a power of two, times three or times five. Five values
        // of three share eight bits, and three values of five share seven.
        let (threes, fives) = ((count * 8).div_ceil(5), (count * 7).div_ceil(3));
        let bits = match range {
            0 => count,
            1 => threes,
            2 => count * 2,
            3 => fives,
            4 => count + threes,
            5 => count * 3,
            6 => count + fives,
            7 => count * 2 + threes,
            8 => count * 4,
            9 => count * 2 + fives,
            10 => count * 3 + threes,
            _ => count * 5,
        };
        Some(Self { count, bits })
    }

    /// Whether a texel has two weights. The modes without this bit have grids larger than the
    /// block.
    const fn is_dual(mode: u32) -> bool {
        (mode >> 10) & 1 == 1
    }
}

/// `blocks` with each illegal one replaced by the magenta a device shows for it: a decoder may
/// read past the end of such a block.
#[cfg(feature = "ktx2-software-decode")]
pub(super) fn with_errors_shown(blocks: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    /// One opaque magenta over the whole texture.
    const MAGENTA: [u8; 16] = [
        0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
    ];
    let mut shown = std::borrow::Cow::Borrowed(blocks);
    for (at, block) in blocks.as_chunks::<16>().0.iter().enumerate() {
        if AstcBlock::read(block).is_none() {
            shown.to_mut()[at * 16..][..16].copy_from_slice(&MAGENTA);
        }
    }
    shown
}
