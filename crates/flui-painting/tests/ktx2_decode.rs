//! A `KTX 2.0` container decodes through `Image::decode` and `Image::decode_at` like any
//! encoded image, at its own size, with its blocks kept for the GPU; with the
//! `ktx2-software-decode` feature its `BC7`, `ETC2` and `ASTC 4x4` levels decode to RGBA8 on the
//! CPU too (ADR-0431).

use flui_painting::paint::{
    Image, ImageDecodeError, Ktx2Format, Ktx2Image, MAX_DECODED_IMAGE_BYTES,
};

/// One `BC7` block in mode 6: both endpoints `(127, 0, 0, 127)` with p-bits set, so every
/// texel decodes `(255, 1, 1, 255)`.
fn bc7_red_block() -> Vec<u8> {
    let bits: u128 =
        (1 << 6) | (127 << 7) | (127 << 14) | (127 << 49) | (127 << 56) | (1 << 63) | (1 << 64);
    bits.to_le_bytes().to_vec()
}

/// One `ETC2` RGBA8 block: an `EAC` alpha block of base 255 and multiplier 0, then an individual
/// mode colour block of base `(255, 0, 0)` and table 0, every texel selecting the modifier -2,
/// so every texel decodes `(253, 0, 0, 255)`.
fn etc2_red_block() -> Vec<u8> {
    vec![
        255, 0, 0, 0, 0, 0, 0, 0, // alpha
        0xFF, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, // colour
    ]
}

/// One `ASTC` void-extent block of the UNORM16 colour `(0xFFFF, 0, 0, 0xFFFF)`: every texel
/// decodes `(255, 0, 0, 255)`.
fn astc_red_block() -> Vec<u8> {
    let mut block = vec![0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    for channel in [0xFFFF_u16, 0, 0, 0xFFFF] {
        block.extend_from_slice(&channel.to_le_bytes());
    }
    block
}

/// A 4 by 4 container of `format` holding `block`.
fn container(format: Ktx2Format, block: Vec<u8>) -> Vec<u8> {
    Ktx2Image::encode(format, 4, 4, &[block]).expect("a block-sized level encodes")
}

#[test]
fn a_ktx2_container_decodes_at_its_own_size_with_its_blocks_kept() {
    let cases = [
        ("BC7", Ktx2Format::Bc7RgbaSrgb, bc7_red_block()),
        ("ETC2", Ktx2Format::Etc2Rgba8Unorm, etc2_red_block()),
        ("ASTC", Ktx2Format::Astc4x4RgbaUnorm, astc_red_block()),
    ];
    for (case, format, block) in cases {
        let bytes = container(format, block);
        let image = Image::decode(&bytes).expect("a KTX2 container decodes");
        assert_eq!(image.ktx2().map(Ktx2Image::format), Some(format), "{case}");
        assert_eq!((image.width(), image.height()), (4, 4), "{case}");

        let mut asked = Vec::new();
        let decoded = Image::decode_at(&bytes, |source| {
            asked.push(source);
            (1, 1)
        })
        .expect("a KTX2 container decodes at a size");
        assert_eq!(
            asked,
            [(4, 4)],
            "{case}: the size is asked once, of the source"
        );
        assert_eq!(decoded.source_size, (4, 4), "{case}");
        assert_eq!(
            (decoded.pixels.width(), decoded.pixels.height()),
            (4, 4),
            "{case}: blocks keep the source size whatever is asked"
        );
    }
}

#[test]
fn a_ktx2_header_past_the_decoded_limit_is_refused_before_its_levels_are_read() {
    let mut bytes = container(Ktx2Format::Bc7RgbaUnorm, bc7_red_block());
    // 65 536 by 65 536 RGBA8 is 16 GiB, past every target's limit; the level index still
    // describes 4 by 4, so a parse would refuse it as corrupt instead.
    bytes[20..24].copy_from_slice(&65_536_u32.to_le_bytes());
    bytes[24..28].copy_from_slice(&65_536_u32.to_le_bytes());
    assert_eq!(
        Image::decode(&bytes).err(),
        Some(ImageDecodeError::TooLarge {
            requested: 65_536 * 65_536 * 4,
            limit: MAX_DECODED_IMAGE_BYTES,
        })
    );
    // 2^31 x 2^31 x 4 overflows u64; checked arithmetic must saturate to u64::MAX
    // instead of panicking in debug or wrapping to 0 in release.
    bytes[20..24].copy_from_slice(&0x8000_0000_u32.to_le_bytes());
    bytes[24..28].copy_from_slice(&0x8000_0000_u32.to_le_bytes());
    assert_eq!(
        Image::decode(&bytes).err(),
        Some(ImageDecodeError::TooLarge {
            requested: u64::MAX,
            limit: MAX_DECODED_IMAGE_BYTES,
        })
    );
    let truncated = &container(Ktx2Format::Bc7RgbaUnorm, bc7_red_block())[..22];
    assert!(matches!(
        Image::decode(truncated),
        Err(ImageDecodeError::Malformed(_))
    ));
}

/// Every format decodes on the CPU with the feature; without it `BC7`, `ETC2` and `ASTC` are
/// left to the GPU.
#[test]
fn block_formats_decode_on_the_cpu_as_the_feature_says() {
    let cases = [
        (
            "BC7",
            Ktx2Format::Bc7RgbaUnorm,
            bc7_red_block(),
            [255, 1, 1, 255],
        ),
        (
            "BC7 sRGB",
            Ktx2Format::Bc7RgbaSrgb,
            bc7_red_block(),
            [255, 1, 1, 255],
        ),
        (
            "ETC2",
            Ktx2Format::Etc2Rgba8Unorm,
            etc2_red_block(),
            [253, 0, 0, 255],
        ),
        (
            "ETC2 sRGB",
            Ktx2Format::Etc2Rgba8Srgb,
            etc2_red_block(),
            [253, 0, 0, 255],
        ),
        (
            "ASTC",
            Ktx2Format::Astc4x4RgbaUnorm,
            astc_red_block(),
            [255, 0, 0, 255],
        ),
        (
            "ASTC sRGB",
            Ktx2Format::Astc4x4RgbaSrgb,
            astc_red_block(),
            [255, 0, 0, 255],
        ),
    ];
    for (case, format, block, texel) in cases {
        let ktx2 = Ktx2Image::parse(&container(format, block)).expect("parses");
        let decoded = ktx2.decode_level_rgba8(0);
        assert_eq!(
            format.supports_cpu_decode(),
            cfg!(feature = "ktx2-software-decode"),
            "{case}"
        );
        if cfg!(feature = "ktx2-software-decode") {
            assert_eq!(decoded, Some(texel.repeat(16)), "{case}");
        } else {
            assert_eq!(decoded, None, "{case}");
        }
    }
}
