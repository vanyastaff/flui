//! `Image::decode` on bytes nobody vouches for: a header that asks for more
//! pixels than the limit is refused before a pixel buffer exists, and any
//! other bytes decode or come back as a typed error, never a panic.

use flui_painting::paint::{Image, ImageDecodeError, MAX_DECODED_IMAGE_BYTES};
use proptest::prelude::*;

use crate::foreign_image::decodes_within_the_limit_or_fails_typed;

/// A 4x2 PNG.
const TINY_PNG: &[u8] = include_bytes!("fixtures/tiny.png");

/// [`TINY_PNG`] with its header declaring `width` by `height` RGBA pixels of
/// `bit_depth` bits a channel, the header's checksum restated so the decoder
/// reads past it.
fn png_declaring(width: u32, height: u32, bit_depth: u8) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    let mut png = TINY_PNG.to_vec();
    // Signature (8), IHDR length (4), "IHDR" (4), then width and height.
    assert_eq!(&png[12..16], b"IHDR", "the fixture starts with its header");
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    png[24] = bit_depth;
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

/// A well-formed image of each format this build decodes comes out at its own
/// size, every pixel present. The same three files seed the fuzz target.
pub(crate) fn each_format_decodes_to_its_pixels() {
    let fixtures: [(&str, &[u8]); 3] = [
        ("PNG", TINY_PNG),
        ("JPEG", include_bytes!("fixtures/tiny.jpg")),
        ("GIF", include_bytes!("fixtures/tiny.gif")),
    ];
    for (format, bytes) in fixtures {
        let image = Image::decode(bytes).expect("the fixture decodes");
        assert_eq!((image.width(), image.height()), (4, 2), "{format}");
        assert_eq!(image.data().len(), 4 * 2 * 4, "{format}");
    }
}

/// A 75-byte PNG whose header declares 60000x60000 (14.4 GB of RGBA8) is
/// refused with the size its header asked for. That figure comes only from
/// the check of the header's dimensions, which runs before the decoder
/// allocates its pixels: a refusal from the decoder's own allocation limit
/// cannot name it.
pub(crate) fn a_header_past_the_limit_is_refused_before_decoding() {
    let refused = Image::decode(&png_declaring(60_000, 60_000, 8));
    assert_eq!(
        refused.expect_err("a 60000x60000 header is refused"),
        ImageDecodeError::TooLarge {
            requested: 60_000 * 60_000 * 4,
            limit: MAX_DECODED_IMAGE_BYTES,
        }
    );
    // The largest dimensions a header can write saturate rather than wrap.
    assert!(matches!(
        Image::decode(&png_declaring(u32::MAX >> 1, u32::MAX >> 1, 8)),
        Err(ImageDecodeError::TooLarge { .. } | ImageDecodeError::Malformed(_))
    ));
}

/// An RGBA8 header that declares exactly [`MAX_DECODED_IMAGE_BYTES`] is
/// within the limit: its decoder asks for one block of that size, and the
/// property takes it. The fuzzer reaches this header in a few bytes, so a
/// bound off by one at the limit would fail every night on a legal image.
pub(crate) fn a_header_at_the_limit_asks_for_one_block_of_the_limit() {
    let width = 8192_u32;
    let height = u32::try_from(MAX_DECODED_IMAGE_BYTES / (4 * u64::from(width)))
        .expect("BUG: the limit's rows fit u32");
    assert_eq!(
        u64::from(width) * u64::from(height) * 4,
        MAX_DECODED_IMAGE_BYTES
    );
    let largest = decodes_within_the_limit_or_fails_typed(&png_declaring(width, height, 8));
    assert_eq!(
        largest, MAX_DECODED_IMAGE_BYTES,
        "the header at the limit is decoded up to its pixel buffer"
    );
}

/// A 16-bit RGBA header is measured at its own depth, eight bytes a pixel,
/// since the decoder fills a buffer of that size before the RGBA8 copy exists:
/// one row under the limit and the row at it decode up to that buffer, and
/// one or two rows over are refused with what the buffer would take. The
/// fuzzer found the last row as `fixtures/rgba16-png-at-the-limit.png`, whose
/// RGBA8 copy is half the limit and whose 16-bit buffer is 64 bytes past it.
pub(crate) fn a_sixteen_bit_header_is_measured_at_its_own_depth() {
    const WIDTH: u32 = 4;
    const ROW: u64 = 8 * WIDTH as u64;
    let rows_at_the_limit =
        u32::try_from(MAX_DECODED_IMAGE_BYTES / ROW).expect("BUG: the limit's rows fit u32");

    for rows in [rows_at_the_limit - 1, rows_at_the_limit] {
        let largest = decodes_within_the_limit_or_fails_typed(&png_declaring(WIDTH, rows, 16));
        assert_eq!(
            largest,
            u64::from(rows) * ROW,
            "{rows} rows are decoded up to their 16-bit buffer"
        );
    }
    for rows in [rows_at_the_limit + 1, rows_at_the_limit + 2] {
        let png = png_declaring(WIDTH, rows, 16);
        decodes_within_the_limit_or_fails_typed(&png);
        assert_eq!(
            Image::decode(&png),
            Err(ImageDecodeError::TooLarge {
                requested: u64::from(rows) * ROW,
                limit: MAX_DECODED_IMAGE_BYTES,
            }),
            "{rows} rows"
        );
    }
    decodes_within_the_limit_or_fails_typed(include_bytes!("fixtures/rgba16-png-at-the-limit.png"));
}

/// Arbitrary bytes, and the fixture with arbitrary bytes overwritten, decode
/// to an image within the limit or to a typed error; nothing panics. The fuzz
/// target `fuzz/image_decode.rs` holds the same property under libFuzzer.
pub(crate) fn arbitrary_bytes_decode_or_fail_typed() {
    proptest!(|(bytes in proptest::collection::vec(any::<u8>(), 0..512))| {
        decodes_within_the_limit_or_fails_typed(&bytes);
    });
    proptest!(|(
        edits in proptest::collection::vec((0..TINY_PNG.len(), any::<u8>()), 1..8),
        cut in 0..=TINY_PNG.len(),
    )| {
        let mut png = TINY_PNG.to_vec();
        for (at, byte) in edits {
            png[at] = byte;
        }
        png.truncate(cut);
        decodes_within_the_limit_or_fails_typed(&png);
    });
}

/// `pixels` encoded as a PNG.
fn png_of(pixels: &image::RgbaImage) -> Vec<u8> {
    let mut png = Vec::new();
    pixels
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("an RGBA image encodes as PNG");
    png
}

/// `Image::decode_at` asks for its size once, with the source's, keeps what
/// it is answered within `1..=source` on each axis, and reports the source's
/// size beside the kept pixels.
pub(crate) fn a_decode_at_a_size_keeps_it_and_reports_its_source() {
    let source = image::RgbaImage::from_fn(40, 30, |x, y| {
        image::Rgba([
            u8::try_from(x * 6).unwrap_or(255),
            u8::try_from(y * 8).unwrap_or(255),
            0,
            255,
        ])
    });
    let png = png_of(&source);

    let mut asked = Vec::new();
    let kept = Image::decode_at(&png, |size| {
        asked.push(size);
        (10, 8)
    })
    .expect("the source decodes");
    assert_eq!(
        asked,
        [(40, 30)],
        "the size is asked for once, with the source's"
    );
    assert_eq!((kept.pixels.width(), kept.pixels.height()), (10, 8));
    assert_eq!(kept.source_size, (40, 30));
    assert!(kept.covers((10, 8)) && !kept.covers((11, 8)) && !kept.covers((10, 9)));

    let clamped = Image::decode_at(&png, |_| (0, 1000)).expect("the source decodes");
    assert_eq!((clamped.pixels.width(), clamped.pixels.height()), (1, 30));

    let full = Image::decode_at(&png, |size| size).expect("the source decodes");
    assert_eq!(
        full.pixels.data(),
        Image::decode(&png).expect("decodes").data()
    );
}

/// Opaque white beside transparent black reduces to white at partial alpha,
/// not grey: the reduction averages in premultiplied alpha, by blocks where
/// both axes halve and by a triangle filter where one keeps more than half.
pub(crate) fn a_reduction_darkens_no_translucent_edge() {
    let checker = image::RgbaImage::from_fn(12, 12, |x, y| {
        if (x + y) % 2 == 0 {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    let png = png_of(&checker);
    for target in [(3, 3), (9, 9)] {
        let kept = Image::decode_at(&png, |_| target).expect("the checker decodes");
        for pixel in kept.pixels.data().as_chunks::<4>().0 {
            assert!(
                pixel[3] > 0,
                "{target:?}: every kept pixel covers some white"
            );
            assert!(
                pixel[..3].iter().all(|&channel| channel >= 250),
                "{target:?}: a straight colour of {pixel:?} was darkened by its transparent neighbours"
            );
        }
    }
}

/// A slight reduction of one-pixel stripes filters them instead of picking
/// whole source pixels: block averaging at 0.84 keeps most pixels pure black
/// or white, the triangle filter blends them.
pub(crate) fn a_slight_reduction_filters_instead_of_picking() {
    let stripes = image::RgbaImage::from_fn(100, 4, |x, _| {
        let level = if x % 2 == 0 { 0 } else { 255 };
        image::Rgba([level, level, level, 255])
    });
    let kept = Image::decode_at(&png_of(&stripes), |_| (84, 4)).expect("the stripes decode");
    let reds: Vec<u8> = kept
        .pixels
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect();
    let mean = reds.iter().map(|&red| f64::from(red)).sum::<f64>() / reds.len() as f64;
    assert!(
        (mean - 127.5).abs() < 8.0,
        "the stripes' mean is kept, got {mean}"
    );
    let picked = reds.iter().filter(|&&red| red == 0 || red == 255).count();
    assert!(
        picked * 4 < reds.len(),
        "{picked} of {} kept pixels are a whole source pixel",
        reds.len()
    );
}
