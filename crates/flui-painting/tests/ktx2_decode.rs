//! A `KTX 2.0` container decodes through `Image::decode` and `Image::decode_at` like any
//! encoded image, at its own size, holding its blocks for the GPU and no pixels (ADR-0474);
//! with the `ktx2-software-decode` feature its `BC7`, `ETC2` and `ASTC 4x4` levels decode to
//! RGBA8 on the CPU when a reader asks (ADR-0431).

use flui_foundation::testing::heap::HeapCounts;
use flui_painting::paint::{
    Image, ImageContent, ImageDecodeError, Ktx2DecodeError, Ktx2Format, Ktx2Image,
    MAX_DECODED_IMAGE_BYTES,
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
        let ImageContent::Ktx2(ktx2) = image.content() else {
            panic!("{case}: the image holds its blocks, not pixels");
        };
        assert_eq!(ktx2.format(), format, "{case}");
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

/// A `KTX 2.0` image holds its blocks and nothing decoded from them: what a load keeps of a
/// 64 by 64 `BC1` container is its 2048 bytes of blocks and their bookkeeping, not the
/// 16 KiB its first level takes as RGBA8, and building the image from parsed blocks allocates
/// only the shared handle.
#[test]
fn a_ktx2_image_holds_no_pixels() {
    const SIDE: u32 = 64;
    let red = [255_u8, 0, 0, 255].repeat((SIDE * SIDE) as usize);
    let blocks = Ktx2Image::compress_rgba8_to_bc1(SIDE, SIDE, &red);
    let block_bytes = blocks.len() as u64;
    assert_eq!(block_bytes, 2048);
    let container =
        Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, SIDE, SIDE, &[blocks]).expect("encodes");

    let (loaded, image) = HeapCounts::during(|| Image::decode(&container));
    let image = image.expect("the container decodes");
    assert!(
        matches!(image.content(), ImageContent::Ktx2(_)),
        "the image holds blocks"
    );
    assert_eq!(image.srgb8_pixels(), None, "blocks are not decoded for it");
    let pixel_bytes = u64::from(SIDE * SIDE * 4);
    assert!(
        loaded.live_bytes < block_bytes + 512,
        "a load keeps {} bytes for {block_bytes} bytes of blocks ({pixel_bytes} as RGBA8)",
        loaded.live_bytes
    );

    let parsed = Ktx2Image::parse(&container).expect("parses");
    let (built, image) = HeapCounts::during(|| Image::from_ktx2(parsed));
    assert_eq!(
        built.allocations, 1,
        "the shared handle alone: {} bytes",
        built.allocated_bytes
    );
    assert!(built.allocated_bytes < 512, "{built:?}");
    drop(image);
}

/// A display list's fingerprint reads a `KTX 2.0` image's blocks: two images parsed from
/// equal containers fingerprint alike, one changed block or another format changes it, and a
/// level's blocks equal to an RGBA8 image's pixels do not make the two images alike.
#[test]
fn a_ktx2_fingerprint_follows_its_blocks() {
    use flui_foundation::geometry::Rect;
    use flui_painting::Canvas;

    let fingerprint = |image: Image| {
        let mut canvas = Canvas::new();
        canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
        canvas.finish().fingerprint()
    };
    let image = |format: Ktx2Format, blocks: &[u8]| {
        Image::from_ktx2_bytes(&Ktx2Image::encode(format, 4, 4, &[blocks]).expect("encodes"))
            .expect("parses")
    };
    let block = bc7_red_block();
    let mut changed = block.clone();
    changed[15] ^= 1;

    let base = fingerprint(image(Ktx2Format::Bc7RgbaUnorm, &block));
    assert_eq!(
        base,
        fingerprint(image(Ktx2Format::Bc7RgbaUnorm, &block)),
        "equal blocks in two allocations"
    );
    assert_ne!(
        base,
        fingerprint(image(Ktx2Format::Bc7RgbaUnorm, &changed)),
        "one changed block"
    );
    assert_ne!(
        base,
        fingerprint(image(Ktx2Format::Bc7RgbaSrgb, &block)),
        "the same blocks in another format"
    );
    let texels = [7_u8; 64];
    assert_ne!(
        fingerprint(image(Ktx2Format::Rgba8Unorm, &texels)),
        fingerprint(Image::from_rgba8(4, 4, texels.to_vec())),
        "RGBA8 blocks and equal pixels are two images"
    );
}

/// `Ktx2Image::encode`, which `Image`'s `Serialize` writes a `KTX2` image with, starts each
/// level on a 16-byte boundary past the header and the level index, zero-filling the gap, and
/// indexes each level at its blocks. Levels of 32, 8 and 8 bytes after a 152-byte header and
/// index fall off that boundary unless the encoder pads them.
///
/// Red-check: write each level where the previous one ends and the first two offsets are no
/// longer multiples of 16.
/// ```diff
/// src/paint/ktx2.rs
/// -            let offset = end.next_multiple_of(16);
/// +            let offset = end;
/// ```
#[test]
fn an_encoded_ktx2_level_starts_on_a_16_byte_boundary() {
    let levels = [vec![1_u8; 32], vec![2_u8; 8], vec![3_u8; 8]];
    let encoded = Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 8, 8, &levels).expect("encodes");
    let word = |at: usize| {
        let bytes: [u8; 8] = encoded[at..at + 8].try_into().expect("eight bytes");
        usize::try_from(u64::from_le_bytes(bytes)).expect("an offset in memory")
    };
    let mut written_to = 80 + 24 * levels.len();
    for (level, blocks) in levels.iter().enumerate() {
        let (offset, length) = (word(80 + 24 * level), word(80 + 24 * level + 8));
        assert_eq!(offset % 16, 0, "level {level} starts at {offset}");
        assert_eq!(
            &encoded[offset..offset + length],
            blocks.as_slice(),
            "level {level}"
        );
        assert!(
            encoded[written_to..offset].iter().all(|&byte| byte == 0),
            "the gap before level {level} is zeros"
        );
        written_to = offset + length;
    }
    assert_eq!(encoded.len(), written_to);
    let parsed = Ktx2Image::parse(&encoded).expect("the container parses");
    assert_eq!(parsed.levels().len(), levels.len());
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
            assert_eq!(decoded, Ok(texel.repeat(16)), "{case}");
        } else {
            assert_eq!(
                decoded,
                Err(Ktx2DecodeError::NoDecoder { format }),
                "{case}"
            );
        }
        assert_eq!(
            ktx2.decode_level_rgba8(1),
            Err(Ktx2DecodeError::NoLevel {
                level: 1,
                levels: 1
            }),
            "{case}: a level the image does not carry"
        );
    }
}

/// An `ASTC` block that breaks the format decodes to opaque magenta, as the format asks, and not to
/// a panic, and the block beside it to its own colour.
///
/// Red-check: hand the blocks to the `ASTC` decoder as they are and a block of them panics or
/// decodes to another colour.
/// ```diff
/// src/paint/ktx2.rs
/// -            let blocks = astc::with_errors_shown(blocks);
/// +            let blocks = std::borrow::Cow::Borrowed(blocks);
/// ```
#[cfg(feature = "ktx2-software-decode")]
#[test]
fn an_astc_block_that_breaks_the_format_decodes_to_magenta() {
    let mut dual_plane_of_four_partitions = [0xFF; 16];
    // A 4x4 grid of two planes beside four partitions, which no block may have.
    dual_plane_of_four_partitions[0] = 0x42;
    dual_plane_of_four_partitions[1] = 0x1C;
    for broken in [[0; 16], dual_plane_of_four_partitions] {
        let blocks = [broken.to_vec(), astc_red_block()].concat();
        let encoded = Ktx2Image::encode(Ktx2Format::Astc4x4RgbaUnorm, 8, 4, &[blocks])
            .expect("the container holds any blocks");
        let image = Ktx2Image::parse(&encoded).expect("parses");
        assert!(!image.is_opaque());
        let texels = image.decode_level_rgba8(0).expect("decodes");
        for (at, texel) in texels.as_chunks::<4>().0.iter().enumerate() {
            let expected = if at % 8 < 4 {
                [255, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert_eq!(*texel, expected, "texel {at} of {broken:02x?}");
        }
    }
}

/// Whether an image shows what is under it is read from its texels and its blocks, on every level.
///
/// Red-check: read only the first level as the image is parsed.
/// ```diff
/// src/paint/ktx2.rs
/// -            .iter()
/// -            .all(|level| opacity::is_opaque(format, &level.bytes));
/// +            .iter()
/// +            .take(1)
/// +            .all(|level| opacity::is_opaque(format, &level.bytes));
/// ```
#[test]
fn an_image_is_opaque_where_every_level_of_it_is() {
    let solid = [9, 80, 200, 255];
    let opaque_level = |side: usize| solid.repeat(side * side);
    let seen_through = |side: usize| {
        let mut level = opaque_level(side);
        level[3] = 254;
        level
    };
    let is_opaque = |format, levels: &[Vec<u8>]| {
        let encoded = Ktx2Image::encode(format, 4, 4, levels).expect("encodes");
        Ktx2Image::parse(&encoded).expect("parses").is_opaque()
    };
    let plain = Ktx2Format::Rgba8Unorm;
    assert!(is_opaque(plain, &[opaque_level(4), opaque_level(2)]));
    assert!(!is_opaque(plain, &[seen_through(4), opaque_level(2)]));
    assert!(!is_opaque(plain, &[opaque_level(4), seen_through(2)]));

    assert!(is_opaque(Ktx2Format::Etc2Rgba8Unorm, &[etc2_red_block()]));
    let mut faded = etc2_red_block();
    faded[0] = 200;
    assert!(!is_opaque(Ktx2Format::Etc2Rgba8Unorm, &[faded]));
}
