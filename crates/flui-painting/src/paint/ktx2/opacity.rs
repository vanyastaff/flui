//! Whether the blocks of a texture hold an opaque image, read from how each block is encoded.
//!
//! An answer of `false` may be wrong (a translucent colour a block defines and no texel uses, a
//! block past the image's edge); an answer of `true` never is, to eight bits: a device that keeps
//! more of an interpolated `BC3` alpha may read one under half a code from opaque. No block is
//! decoded to texels.

use super::{
    Ktx2Format,
    astc::{AstcBlock, bits},
};

/// Whether every texel of `level`, whole blocks or texels of `format`, is opaque.
pub(super) fn is_opaque(format: Ktx2Format, level: &[u8]) -> bool {
    match format {
        Ktx2Format::Bc1RgbUnorm | Ktx2Format::Bc1RgbSrgb | Ktx2Format::Bc5RgUnorm => true,
        Ktx2Format::Rgba8Unorm | Ktx2Format::Rgba8Srgb => {
            level.as_chunks::<4>().0.iter().all(|texel| texel[3] == 255)
        }
        Ktx2Format::Bc1RgbaUnorm | Ktx2Format::Bc1RgbaSrgb => {
            level.as_chunks::<8>().0.iter().all(bc1_is_opaque)
        }
        Ktx2Format::Bc3RgbaUnorm | Ktx2Format::Bc3RgbaSrgb => every_block(level, bc3_is_opaque),
        Ktx2Format::Bc7RgbaUnorm | Ktx2Format::Bc7RgbaSrgb => every_block(level, bc7_is_opaque),
        Ktx2Format::Etc2Rgba8Unorm | Ktx2Format::Etc2Rgba8Srgb => {
            every_block(level, etc2_is_opaque)
        }
        Ktx2Format::Astc4x4RgbaUnorm | Ktx2Format::Astc4x4RgbaSrgb => {
            every_block(level, astc_is_opaque)
        }
    }
}

fn every_block(level: &[u8], is_opaque: fn(&[u8; 16]) -> bool) -> bool {
    level.as_chunks::<16>().0.iter().all(is_opaque)
}

/// Whether the bits of `block` from `from` on are `count` ones: the largest value of a field.
fn all_ones(block: u128, from: u32, count: u32) -> bool {
    bits(block, from, count) == (1 << count) - 1
}

/// Index 3 of a block of three colours is its transparent black.
fn bc1_is_opaque(block: &[u8; 8]) -> bool {
    let [c0, c1, c2, c3, indices @ ..] = *block;
    let indices = u32::from_le_bytes(indices);
    u16::from_le_bytes([c0, c1]) > u16::from_le_bytes([c2, c3])
        || indices & (indices >> 1) & 0x5555_5555 == 0
}

fn bc3_is_opaque(block: &[u8; 16]) -> bool {
    match (block[0], block[1]) {
        (255, 255) => {
            // Six values: index 6 is zero, whatever the ends are.
            (0..16).all(|at| bits(u128::from_le_bytes(*block), 16 + at * 3, 3) != 6)
        }
        (255, _) | (_, 255) => super::decode_bc4_channel(&block[..8])
            .iter()
            .all(|alpha| *alpha == 255),
        (first, second) => {
            // Index 7 of six values is one.
            first <= second
                && (0..16).all(|at| all_ones(u128::from_le_bytes(*block), 16 + at * 3, 3))
        }
    }
}

/// Modes 0 to 3 have no alpha. In the others the two ends of every line of alpha are one, and so
/// is all between them. Modes 4 and 5 may exchange alpha with a colour channel, whose ends it is
/// then read from.
fn bc7_is_opaque(block: &[u8; 16]) -> bool {
    let word = u128::from_le_bytes(*block);
    match word.trailing_zeros() {
        0..=3 => true,
        4 => match bits(word, 5, 2) {
            0 => all_ones(word, 38, 12),
            channel => all_ones(word, 8 + (channel - 1) * 10, 10),
        },
        5 => match bits(word, 6, 2) {
            0 => all_ones(word, 50, 16),
            channel => all_ones(word, 8 + (channel - 1) * 14, 14),
        },
        // Seven bits of alpha an end, then the lowest bit each end shares among its channels.
        6 => all_ones(word, 49, 16),
        7 => all_ones(word, 74, 24),
        // Reserved: transparent black.
        _ => false,
    }
}

/// The alpha of a texel is `base + modifier * multiplier`, held within a byte.
fn etc2_is_opaque(block: &[u8; 16]) -> bool {
    /// The modifiers of each table, by a texel's index.
    const MODIFIERS: [[i32; 8]; 16] = [
        [-3, -6, -9, -15, 2, 5, 8, 14],
        [-3, -7, -10, -13, 2, 6, 9, 12],
        [-2, -5, -8, -13, 1, 4, 7, 12],
        [-2, -4, -6, -13, 1, 3, 5, 12],
        [-3, -6, -8, -12, 2, 5, 7, 11],
        [-3, -7, -9, -11, 2, 6, 8, 10],
        [-4, -7, -8, -11, 3, 6, 7, 10],
        [-3, -5, -8, -11, 2, 4, 7, 10],
        [-2, -6, -8, -10, 1, 5, 7, 9],
        [-2, -5, -8, -10, 1, 4, 7, 9],
        [-2, -4, -8, -10, 1, 3, 7, 9],
        [-2, -5, -7, -10, 1, 4, 6, 9],
        [-3, -4, -7, -10, 2, 3, 6, 9],
        [-1, -2, -3, -10, 0, 1, 2, 9],
        [-4, -6, -8, -9, 3, 5, 7, 8],
        [-3, -5, -7, -9, 2, 4, 6, 8],
    ];
    let base = i32::from(block[0]);
    let multiplier = i32::from(block[1] >> 4);
    let modifiers = &MODIFIERS[usize::from(block[1] & 0xF)];
    let indices = u128::from_be_bytes(*block) >> 64;
    (0..16).all(|at| {
        let modifier = modifiers[bits(indices, at * 3, 3) as usize];
        base + modifier * multiplier >= 255
    })
}

/// A block of one colour says its alpha. Any other names how the ends of each of its partitions
/// are encoded: as luminance or as `RGB`, whose alpha is one, or with an alpha of their own.
fn astc_is_opaque(block: &[u8; 16]) -> bool {
    match AstcBlock::read(block) {
        Some(AstcBlock::Colour { alpha }) => alpha == u16::MAX,
        // Luminance and `RGB`, each direct or as a base and an offset, and `RGB` with a scale.
        Some(AstcBlock::Lines { ends, partitions }) => ends[..partitions]
            .iter()
            .all(|ends| matches!(ends, 0 | 1 | 6 | 8 | 9)),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream of blocks, the same at each run (SplitMix64).
    struct Blocks(u64);

    impl Blocks {
        fn word(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            mixed ^ (mixed >> 31)
        }

        /// Any block, and as often one with a run of ones, where the ends of alpha may lie.
        fn block(&mut self) -> [u8; 16] {
            let any = u128::from(self.word()) << 64 | u128::from(self.word());
            let from = self.word() % 100;
            let ones = (1_u128 << (self.word() % 50)) - 1;
            let block = if self.word().is_multiple_of(2) {
                any
            } else {
                any | (ones << from)
            };
            block.to_le_bytes()
        }
    }

    /// Reads `count` blocks both ways. `true` may only be answered for a block whose sixteen
    /// texels all decode opaque, and at least `share` of those are found.
    fn agrees_with_the_decoder(
        format: Ktx2Format,
        mut next: impl FnMut() -> [u8; 16],
        count: usize,
        share: f64,
    ) {
        let (mut opaque, mut found) = (0_u32, 0_u32);
        for _ in 0..count {
            let block = next();
            let bytes = &block[..format.block_bytes() as usize];
            let image = super::super::Ktx2Image::encode(format, 4, 4, &[bytes]).expect("encodes");
            let image = super::super::Ktx2Image::parse(&image).expect("parses");
            let texels = image.decode_level_rgba8(0).expect("decodes");
            let decoded = texels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|texel| texel[3] == 255);
            let read = is_opaque(format, bytes);
            assert!(decoded || !read, "{format:?} {block:02x?} is translucent");
            opaque += u32::from(decoded);
            found += u32::from(read);
        }
        assert!(opaque > 100, "{format:?}: {opaque} opaque blocks only");
        assert!(
            f64::from(found) >= f64::from(opaque) * share,
            "{format:?}: {found} of {opaque} opaque blocks found"
        );
    }

    /// Red-check: compare the two colours of a `BC1` block the other way.
    /// ```diff
    /// src/paint/ktx2/opacity.rs
    /// -    u16::from_le_bytes([c0, c1]) > u16::from_le_bytes([c2, c3])
    /// +    u16::from_le_bytes([c0, c1]) < u16::from_le_bytes([c2, c3])
    /// ```
    ///
    /// Red-check: take index 6 of a `BC3` block of two ends of 255 for opaque.
    /// ```diff
    /// src/paint/ktx2/opacity.rs
    /// -            (0..16).all(|at| bits(u128::from_le_bytes(*block), 16 + at * 3, 3) != 6)
    /// +            true
    /// ```
    #[test]
    fn bc1_and_bc3_blocks_are_opaque_as_they_decode() {
        let mut blocks = Blocks(1);
        agrees_with_the_decoder(Ktx2Format::Bc1RgbaUnorm, || blocks.block(), 20_000, 1.0);
        // Alpha blocks whose ends are near one, with indices of few kinds.
        let near_one = move || {
            let mut block = blocks.block();
            let word = blocks.word();
            for end in 0..2 {
                block[end] = [255, 255, 254, 0][(word >> (end * 2)) as usize & 3];
            }
            let kind = [0, 1, 6, 7][(word >> 8) as usize & 3];
            let other = [kind, 0, 7, 7][(word >> 10) as usize & 3];
            let indices = (0..16).fold(0_u64, |all, at| {
                let index = if word >> (16 + at) & 1 == 1 {
                    kind
                } else {
                    other
                };
                all | index << (at * 3)
            });
            block[2..8].copy_from_slice(&indices.to_le_bytes()[..6]);
            block
        };
        agrees_with_the_decoder(Ktx2Format::Bc3RgbaUnorm, near_one, 20_000, 1.0);
    }

    /// Red-check: read a field of `bc7_is_opaque` one bit low.
    /// ```diff
    /// src/paint/ktx2/opacity.rs
    /// -        6 => all_ones(word, 49, 16),
    /// +        6 => all_ones(word, 48, 16),
    /// ```
    ///
    /// Red-check: turn a row of the modifiers by one place.
    /// ```diff
    /// src/paint/ktx2/opacity.rs
    /// -        [-3, -6, -9, -15, 2, 5, 8, 14],
    /// +        [14, -3, -6, -9, -15, 2, 5, 8],
    /// ```
    ///
    /// Red-check: read the encoding of the ends of one partition a bit off.
    /// ```diff
    /// src/paint/ktx2/astc.rs
    /// -            ends[0] = bits(word, 13, 4);
    /// +            ends[0] = bits(word, 14, 4);
    /// ```
    #[cfg(feature = "ktx2-software-decode")]
    #[test]
    fn bc7_etc2_and_astc_blocks_are_opaque_as_they_decode() {
        let mut blocks = Blocks(2);
        // Every mode as often as another, and the ends of alpha often one.
        let of_a_mode = || {
            let mode = (blocks.word() % 8) as u32;
            let any = u128::from_le_bytes(blocks.block());
            let ends = [(38, 12), (8, 40), (49, 17), (74, 24), (8, 0)];
            let (from, count) = ends[(blocks.word() % 5) as usize];
            let word = any | (((1_u128 << count) - 1) << from);
            (word >> (mode + 1) << (mode + 1) | 1 << mode).to_le_bytes()
        };
        agrees_with_the_decoder(Ktx2Format::Bc7RgbaUnorm, of_a_mode, 40_000, 0.9);
        let near_one = || {
            let mut block = blocks.block();
            let word = blocks.word();
            block[0] = [255, 254, 240, 200][word as usize & 3];
            // One index over the whole block, or any.
            if word & 4 == 0 {
                let index = word >> 3 & 7;
                let indices = (0..16).fold(0, |all, at| all | index << (at * 3));
                block[2..8].copy_from_slice(&indices.to_be_bytes()[2..]);
            }
            block
        };
        agrees_with_the_decoder(Ktx2Format::Etc2Rgba8Unorm, near_one, 40_000, 1.0);
        agrees_with_the_decoder(
            Ktx2Format::Astc4x4RgbaUnorm,
            || blocks.block(),
            200_000,
            0.0,
        );
        // Six of the sixteen encodings are of half floats, whose alpha the decoder clamps to one
        // and a device shows as an error.
        let well_formed = || {
            std::iter::repeat_with(|| blocks.block())
                .find(|block| AstcBlock::read(block).is_some())
                .expect("the stream does not end")
        };
        agrees_with_the_decoder(Ktx2Format::Astc4x4RgbaUnorm, well_formed, 100_000, 0.35);
    }
}
