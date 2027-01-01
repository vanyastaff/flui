//! `Image::decode` and `Image::decode_at` on bytes nobody vouches for: a
//! header that asks for more pixels than the limit is refused before a pixel
//! buffer exists, and any other bytes decode or come back as a typed error,
//! never a panic. The size a decode keeps (`ImageRequest::decode_size`,
//! `decode_step`) stays within the source.

use flui_foundation::testing::goals::Goals;
use flui_foundation::testing::heap::largest_allocation_during;
use flui_painting::paint::{
    Image, ImageDecodeError, ImageRequest, MAX_DECODED_IMAGE_BYTES, decode_step,
};
use proptest::prelude::*;

use crate::foreign_image::{
    decodes_within_the_limit_or_fails_typed, reduces_within_the_limit_or_fails_typed,
};

/// A 4x2 PNG.
const TINY_PNG: &[u8] = include_bytes!("fixtures/tiny.png");

/// The RGBA8 pixels a PNG, JPEG or GIF decodes to.
fn pixels(image: &Image) -> &[u8] {
    image
        .content()
        .pixel_bytes()
        .expect("an encoded raster image decodes to pixels")
}

/// [`TINY_PNG`] with its header declaring `width` by `height` RGBA pixels of
/// `bit_depth` bits a channel, the header's checksum restated so the decoder
/// reads past it.
fn png_declaring(width: u32, height: u32, bit_depth: u8) -> Vec<u8> {
    png_declaring_colour(width, height, bit_depth, 6)
}

/// [`png_declaring`] with the header's colour type set to `colour_type`
/// (2 is RGB, 6 is RGBA).
fn png_declaring_colour(width: u32, height: u32, bit_depth: u8, colour_type: u8) -> Vec<u8> {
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
    png[25] = colour_type;
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

/// A well-formed image of each format this build decodes comes out at its own
/// size, every pixel present. The same three files seed the fuzz target.
#[test]
pub(crate) fn each_format_decodes_to_its_pixels() {
    let fixtures: [(&str, &[u8]); 3] = [
        ("PNG", TINY_PNG),
        ("JPEG", include_bytes!("fixtures/tiny.jpg")),
        ("GIF", include_bytes!("fixtures/tiny.gif")),
    ];
    for (format, bytes) in fixtures {
        let image = Image::decode(bytes).expect("the fixture decodes");
        assert_eq!((image.width(), image.height()), (4, 2), "{format}");
        assert_eq!(pixels(&image).len(), 4 * 2 * 4, "{format}");
    }
}

/// A JPEG decodes to the pixels the `image` crate reads from it, opaque, at each width a
/// row of blocks may end in: colour, grey, colour at half the resolution in a progressive
/// file, and CMYK, which takes another route.
#[test]
pub(crate) fn a_jpeg_decodes_to_its_pixels_at_any_width() {
    let expected = |bytes: &[u8]| {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .expect("the image crate decodes it")
            .into_rgba8()
    };
    let check = |what: &str, bytes: &[u8]| {
        let decoded = Image::decode(bytes).expect("the JPEG decodes");
        let expected = expected(bytes);
        assert_eq!(
            (decoded.width(), decoded.height()),
            expected.dimensions(),
            "{what}"
        );
        assert!(
            pixels(&decoded) == expected.as_raw(),
            "{what}: its pixels differ"
        );
        assert!(
            pixels(&decoded)
                .iter()
                .skip(3)
                .step_by(4)
                .all(|&alpha| alpha == 255),
            "{what}: a JPEG is opaque"
        );
    };
    check(
        "half-resolution colour",
        include_bytes!("fixtures/subsampled.jpg"),
    );
    check("CMYK", include_bytes!("fixtures/cmyk.jpg"));
    for width in 1..=35 {
        for height in [1, 8, 17] {
            let photo = image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([x * 7, y * 14, (x * y) % 251].map(|level| level.to_le_bytes()[0]))
            });
            let grey = image::DynamicImage::ImageRgb8(photo.clone()).into_luma8();
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)
                .encode_image(&photo)
                .expect("a small JPEG encodes");
            check(&format!("{width}x{height} colour"), &bytes);
            bytes.clear();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)
                .encode_image(&grey)
                .expect("a small JPEG encodes");
            check(&format!("{width}x{height} grey"), &bytes);
        }
    }
}

/// A JPEG cut short keeps the rows it has and shows the rest in an opaque grey.
#[test]
pub(crate) fn a_jpeg_cut_short_stays_opaque() {
    let photo = image::RgbImage::from_fn(40, 80, |x, y| {
        image::Rgb([x * 6, y * 3, (x * y) % 251].map(|level| level.to_le_bytes()[0]))
    });
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)
        .encode_image(&photo)
        .expect("a small JPEG encodes");
    bytes.truncate(bytes.len() * 2 / 3);
    let decoded = Image::decode(&bytes).expect("a JPEG cut short decodes");
    let last = pixels(&decoded).last_chunk::<4>().expect("it has pixels");
    assert_eq!(last, &[128, 128, 128, 255], "the last row was cut off");
    assert!(
        pixels(&decoded)
            .iter()
            .skip(3)
            .step_by(4)
            .all(|&alpha| alpha == 255),
        "a JPEG is opaque"
    );
}

/// Each PNG colour type and depth decodes to its straight RGBA8 pixels: a palette
/// with a `tRNS` alpha per entry, grey below eight bits scaled to eight, a `tRNS`
/// colour made transparent, sixteen-bit samples read big-endian (a sample whose
/// bytes swap reads as another), and Adam7's passes put back in place.
#[test]
pub(crate) fn each_png_form_decodes_to_its_pixels() {
    use crate::png_chunks::{PngHeader, png_of_rows};

    let header = |bit_depth, colour_type| PngHeader {
        bit_depth,
        colour_type,
        adam7: false,
    };
    let sixteen = |samples: &[u16]| {
        let mut row = vec![0_u8];
        for sample in samples {
            row.extend_from_slice(&sample.to_be_bytes());
        }
        row
    };
    let palette: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    /// What a case is, its PNG, and the RGBA8 pixels it decodes to.
    type Case<'a> = (&'a str, Vec<u8>, &'a [[u8; 4]]);
    let cases: [Case<'_>; 9] = [
        (
            "a two-bit palette with an alpha per entry",
            png_of_rows(
                (4, 1),
                header(2, 3),
                &[(b"PLTE", palette), (b"tRNS", &[255, 128])],
                &[0, 0b00_01_10_11],
            ),
            &[
                [255, 0, 0, 255],
                [0, 255, 0, 128],
                [0, 0, 255, 255],
                [255, 255, 255, 255],
            ],
        ),
        (
            "two-bit grey",
            png_of_rows((4, 1), header(2, 0), &[], &[0, 0b00_01_10_11]),
            &[
                [0, 0, 0, 255],
                [85, 85, 85, 255],
                [170, 170, 170, 255],
                [255, 255, 255, 255],
            ],
        ),
        (
            "eight-bit grey with a transparent grey",
            png_of_rows(
                (2, 1),
                header(8, 0),
                &[(b"tRNS", &[0, 0x80])],
                &[0, 0x80, 0x40],
            ),
            &[[128, 128, 128, 0], [64, 64, 64, 255]],
        ),
        (
            "eight-bit RGB with a transparent colour",
            png_of_rows(
                (2, 1),
                header(8, 2),
                &[(b"tRNS", &[0, 10, 0, 20, 0, 30])],
                &[0, 10, 20, 30, 10, 20, 31],
            ),
            &[[10, 20, 30, 0], [10, 20, 31, 255]],
        ),
        (
            "sixteen-bit grey",
            png_of_rows((2, 1), header(16, 0), &[], &sixteen(&[0x4000, 0xC000])),
            &[[64, 64, 64, 255], [191, 191, 191, 255]],
        ),
        (
            "sixteen-bit grey and alpha",
            png_of_rows(
                (2, 1),
                header(16, 4),
                &[],
                &sixteen(&[0x4000, 0xFFFF, 0xC000, 0x8000]),
            ),
            &[[64, 64, 64, 255], [191, 191, 191, 128]],
        ),
        (
            "sixteen-bit RGBA",
            png_of_rows(
                (1, 1),
                header(16, 6),
                &[],
                &sixteen(&[0x4000, 0x8000, 0xC000, 0xFFFF]),
            ),
            &[[64, 128, 191, 255]],
        ),
        (
            "sixteen-bit RGB",
            png_of_rows(
                (1, 1),
                header(16, 2),
                &[],
                &sixteen(&[0xC000, 0x4000, 0x0100]),
            ),
            &[[191, 64, 1, 255]],
        ),
        (
            // A 2x2 image keeps pass one's (0, 0), pass six's (1, 0) and pass seven's
            // whole second row.
            "Adam7 RGBA",
            png_of_rows(
                (2, 2),
                PngHeader {
                    adam7: true,
                    ..header(8, 6)
                },
                &[],
                &[
                    0, 255, 0, 0, 255, //
                    0, 0, 255, 0, 255, //
                    0, 0, 0, 255, 255, 255, 255, 255, 128,
                ],
            ),
            &[
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
                [255, 255, 255, 128],
            ],
        ),
    ];
    for (what, png, expected) in cases {
        let image = Image::decode(&png).unwrap_or_else(|error| panic!("{what}: {error}"));
        let decoded = pixels(&image).as_chunks::<4>().0;
        assert_eq!(decoded.len(), expected.len(), "{what}");
        for (pixel, wanted) in decoded.iter().zip(expected) {
            assert!(
                pixel
                    .iter()
                    .zip(wanted)
                    .all(|(got, want)| got.abs_diff(*want) <= 1),
                "{what}: decoded {decoded:?}, not {expected:?}"
            );
        }
    }
}

/// A 75-byte PNG whose header declares 60000x60000 (14.4 GB of RGBA8) is
/// refused with the size its header asked for. That figure comes only from
/// the check of the header's dimensions, which runs before the decoder
/// allocates its pixels: a refusal from the decoder's own allocation limit
/// cannot name it.
#[test]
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
#[test]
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
#[test]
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
#[test]
pub(crate) fn arbitrary_bytes_decode_or_fail_typed() {
    proptest!(|(bytes in proptest::collection::vec(any::<u8>(), 0..512))| {
        decodes_within_the_limit_or_fails_typed(&bytes);
        reduces_within_the_limit_or_fails_typed(&bytes);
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
        reduces_within_the_limit_or_fails_typed(&png);
    });
    // An edit above breaks a chunk's checksum, which ends the decode; here the header alone
    // is edited and its checksum restated, so the decode goes on into the pixels.
    let goals = Goals::new();
    let decoded = goals.must("an image decoded");
    let refused = goals.must("the pixels were refused under a header that reads");
    let side = || prop_oneof![3 => 1_u32..=4, 1 => any::<u32>()];
    let depth = proptest::sample::select(vec![1_u8, 2, 4, 8, 16]);
    let colour = proptest::sample::select(vec![0_u8, 2, 3, 4, 6]);
    proptest!(|(width in side(), height in side(), depth in depth, colour in colour)| {
        let png = png_declaring_colour(width, height, depth, colour);
        decodes_within_the_limit_or_fails_typed(&png);
        reduces_within_the_limit_or_fails_typed(&png);
        let image = Image::decode(&png);
        decoded.reach_if(image.is_ok());
        refused.reach_if(image.is_err());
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
#[test]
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
        pixels(&full.pixels),
        pixels(&Image::decode(&png).expect("decodes"))
    );

    let dot = png_of(&image::RgbaImage::from_pixel(
        1,
        1,
        image::Rgba([9, 9, 9, 255]),
    ));
    let kept = Image::decode_at(&dot, |_| (5, 0)).expect("the dot decodes");
    assert_eq!(
        (kept.pixels.width(), kept.pixels.height()),
        (1, 1),
        "a one-pixel source keeps one pixel, asked for more or for none"
    );
    let kept = Image::decode_at(&dot, |_| (0, 5)).expect("the dot decodes");
    assert_eq!((kept.pixels.width(), kept.pixels.height()), (1, 1));
}

/// Opaque red beside transparent green reduces to red at partial alpha, not
/// to a darker or greener red: the reduction averages in premultiplied alpha,
/// where a transparent pixel's colour weighs nothing, by blocks where both
/// axes halve and by a triangle filter where one keeps more than half.
#[test]
pub(crate) fn a_reduction_weighs_each_colour_by_its_alpha() {
    let checker = image::RgbaImage::from_fn(12, 12, |x, y| {
        if (x + y).is_multiple_of(2) {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([0, 255, 0, 0])
        }
    });
    let png = png_of(&checker);
    for target in [(3, 3), (9, 9)] {
        let kept = Image::decode_at(&png, |_| target).expect("the checker decodes");
        for pixel in pixels(&kept.pixels).as_chunks::<4>().0 {
            assert!(pixel[3] > 0, "{target:?}: every kept pixel covers some red");
            assert!(
                pixel[0] >= 250 && pixel[1] <= 2 && pixel[2] == 0,
                "{target:?}: {pixel:?} took colour from its transparent neighbours"
            );
        }
    }
}

/// A slight reduction of one-pixel stripes filters them instead of picking
/// whole source pixels: block averaging at 0.84 keeps most pixels pure black
/// or white, the triangle filter blends them. One axis keeping more than
/// half is enough, whichever axis it is and though the other halves.
#[test]
pub(crate) fn a_slight_reduction_filters_instead_of_picking() {
    let across = |x: u32| {
        let level = if x.is_multiple_of(2) { 0 } else { 255 };
        image::Rgba([level, level, level, 255])
    };
    let columns = image::RgbaImage::from_fn(100, 8, |x, _| across(x));
    let rows = image::RgbaImage::from_fn(8, 100, |_, y| across(y));
    for (stripes, target) in [(&columns, (84, 8)), (&columns, (84, 4)), (&rows, (4, 84))] {
        let kept = Image::decode_at(&png_of(stripes), |_| target).expect("the stripes decode");
        let reds: Vec<u8> = pixels(&kept.pixels)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect();
        let mean = reds.iter().map(|&red| f64::from(red)).sum::<f64>() / reds.len() as f64;
        assert!(
            (mean - 127.5).abs() < 8.0,
            "{target:?}: the stripes' mean is kept, got {mean}"
        );
        let picked = reds.iter().filter(|&&red| red == 0 || red == 255).count();
        assert!(
            picked * 4 < reds.len(),
            "{target:?}: {picked} of {} kept pixels are a whole source pixel",
            reds.len()
        );
    }
}

/// An RGB header is measured as the RGBA8 copy it becomes, four bytes a
/// pixel, not as its own three: one row past the RGBA8 limit is refused
/// though its RGB buffer fits.
#[test]
pub(crate) fn an_rgb_header_is_measured_as_its_rgba8_copy() {
    const WIDTH: u32 = 8192;
    let rows = u32::try_from(MAX_DECODED_IMAGE_BYTES / (4 * u64::from(WIDTH)))
        .expect("BUG: the limit's rows fit u32")
        + 1;
    assert!(u64::from(WIDTH) * u64::from(rows) * 3 <= MAX_DECODED_IMAGE_BYTES);
    assert_eq!(
        Image::decode(&png_declaring_colour(WIDTH, rows, 8, 2)),
        Err(ImageDecodeError::TooLarge {
            requested: u64::from(WIDTH) * u64::from(rows) * 4,
            limit: MAX_DECODED_IMAGE_BYTES,
        })
    );
}

/// Bytes that are not an image fail `decode_at` as they fail `decode`,
/// before the size is asked for.
#[test]
pub(crate) fn a_decode_at_of_malformed_bytes_fails_before_asking_a_size() {
    let mut asked = false;
    let failed = Image::decode_at(b"not an image", |size| {
        asked = true;
        size
    });
    assert!(
        matches!(failed, Err(ImageDecodeError::Malformed(_))),
        "{failed:?}"
    );
    assert!(!asked, "the size is not asked for bytes with no header");
}

/// Each translucent colour comes back from a reduction within one step of
/// itself, its alpha kept: the premultiplied round trip rounds to nearest
/// both ways. A transparent pixel in a block with translucent ones leaves
/// their colour straight.
#[test]
pub(crate) fn a_translucent_colour_survives_a_reduction() {
    for level in 0..=255_u8 {
        let colour = image::Rgba([level, 255 - level, level / 2, 128]);
        let png = png_of(&image::RgbaImage::from_pixel(4, 4, colour));
        for target in [(2, 2), (3, 3)] {
            let kept = Image::decode_at(&png, |_| target).expect("the image decodes");
            assert_eq!((kept.pixels.width(), kept.pixels.height()), target);
            for pixel in pixels(&kept.pixels).as_chunks::<4>().0 {
                assert_eq!(pixel[3], 128, "{colour:?} at {target:?}: alpha kept");
                for (channel, (&got, &wanted)) in pixel[..3].iter().zip(&colour.0[..3]).enumerate()
                {
                    assert!(
                        got.abs_diff(wanted) <= 1,
                        "{colour:?} at {target:?}: channel {channel} came back as {got}"
                    );
                }
            }
        }
    }

    // The first block mixes a transparent column with a translucent one.
    let half = image::RgbaImage::from_fn(4, 2, |x, _| {
        if x == 0 {
            image::Rgba([0, 0, 0, 0])
        } else {
            image::Rgba([200, 100, 50, 128])
        }
    });
    let kept = Image::decode_at(&png_of(&half), |_| (2, 1)).expect("the image decodes");
    let texels = pixels(&kept.pixels).as_chunks::<4>().0;
    assert_eq!(texels[0][3], 64, "the mixed block covers half as much");
    for pixel in texels {
        assert!(
            pixel[..3]
                .iter()
                .zip([200_u8, 100, 50])
                .all(|(&got, wanted)| got.abs_diff(wanted) <= 3),
            "a block keeps its translucent pixels' straight colour, got {pixel:?}"
        );
    }
    assert_eq!(texels[1][3], 128);
}

/// A reduction by two or more on both axes averages whole blocks: an edge on
/// a block boundary stays sharp, where a filter wider than a block would
/// blend across it.
#[test]
pub(crate) fn a_halving_averages_whole_blocks() {
    let edge = image::RgbaImage::from_fn(8, 8, |x, _| {
        let level = if x < 4 { 0 } else { 255 };
        image::Rgba([level, level, level, 255])
    });
    let kept = Image::decode_at(&png_of(&edge), |_| (4, 4)).expect("the edge decodes");
    for row in pixels(&kept.pixels).as_chunks::<4>().0.chunks(4) {
        let reds: Vec<u8> = row.iter().map(|pixel| pixel[0]).collect();
        assert_eq!(
            reds,
            [0, 0, 255, 255],
            "the edge stays on its block boundary"
        );
    }
}

/// A reduction whose blocks span more source pixels than a `u32` sum of
/// `u8` channels holds (`255 × 16 843 010` overflows it) keeps the colour:
/// 4200 × 4200 white, 17.6 million pixels, reduced to one. A slight
/// reduction of the same source asks for no block of twice the source's
/// RGBA8 pixels, where a filter through `f32` would take four times them.
#[test]
pub(crate) fn a_reduction_of_a_large_block_keeps_its_colour() {
    let white = image::RgbaImage::from_pixel(4200, 4200, image::Rgba([255, 255, 255, 255]));
    let png = png_of(&white);
    let kept = Image::decode_at(&png, |_| (1, 1)).expect("the image decodes");
    assert_eq!(pixels(&kept.pixels), [255, 255, 255, 255]);

    let (largest, kept) = largest_allocation_during(|| Image::decode_at(&png, |_| (4000, 4000)));
    let kept = kept.expect("the image decodes");
    assert_eq!((kept.pixels.width(), kept.pixels.height()), (4000, 4000));
    assert!(
        largest < 2 * 4200 * 4200 * 4,
        "the reduction asked for a block of {largest} bytes"
    );
}

/// `decode_step` keeps the smallest step of `2^(-1/4)` of the source that
/// covers the drawn size, and the source or one pixel at the edges.
#[test]
pub(crate) fn a_step_is_the_smallest_power_of_the_fourth_root_of_a_half_that_covers() {
    // 400 × 2^(-8/4) = 100 exactly; 400 × 2^(-6/4) = 141.4 covers 133.3
    // where 400 × 2^(-7/4) = 118.9 does not.
    assert_eq!(decode_step(400, 100.0), 100);
    assert_eq!(decode_step(400, 133.3), 142);
    // The first step down: 400 × 2^(-1/4) = 336.4.
    assert_eq!(decode_step(400, 300.0), 337);
    assert_eq!(decode_step(400, 399.0), 400);
    assert_eq!(decode_step(2, 1.0), 1);
    assert_eq!(decode_step(1, 0.5), 1);
    assert_eq!(decode_step(400, -5.0), 1);
    assert_eq!(decode_step(400, f64::NEG_INFINITY), 1);
    assert_eq!(decode_step(300, 100.0), 107);
    assert_eq!(decode_step(400, 400.0), 400);
    assert_eq!(decode_step(400, 1e9), 400);
    assert_eq!(decode_step(400, f64::INFINITY), 400);
    assert_eq!(decode_step(400, f64::NAN), 400);
    assert_eq!(decode_step(400, 0.0), 1);
    assert_eq!(decode_step(0, 10.0), 0);
    assert_eq!(decode_step(u32::MAX, 1.0), 1);
}

/// `ImageRequest::decode_size` keeps each axis in `1..=source`, `1` for an
/// axis of zero, whatever the size function answers; a request prints which
/// kind it is.
///
/// Red-check: clamp an axis into `0..=source` and the answers of zero stay zero.
/// ```diff
/// src/paint/image_request.rs
/// -            width.clamp(1, source.0.max(1)),
/// -            height.clamp(1, source.1.max(1)),
/// +            width.clamp(0, source.0.max(1)),
/// +            height.clamp(0, source.1.max(1)),
/// ```
///
/// Red-check: leave a source axis of zero at zero where the request names no size.
/// ```diff
/// src/paint/image_request.rs
/// -            return (source.0.max(1), source.1.max(1));
/// +            return source;
/// ```
///
/// Red-check: leave a source axis of zero at zero under an answered size and the clamp panics.
/// ```diff
/// src/paint/image_request.rs
/// -            width.clamp(1, source.0.max(1)),
/// +            width.clamp(1, source.0),
/// ```
#[test]
pub(crate) fn a_request_size_stays_within_the_source() {
    let answering = |size: (u32, u32)| ImageRequest::new(move |_source| size);
    for (request, source, kept) in [
        (ImageRequest::full(), (400, 300), (400, 300)),
        (ImageRequest::full(), (1, 1), (1, 1)),
        (ImageRequest::full(), (0, 0), (1, 1)),
        (answering((500, 20)), (400, 300), (400, 20)),
        (answering((1, 1)), (400, 300), (1, 1)),
        (answering((0, 0)), (400, 300), (1, 1)),
        (answering((9, 9)), (1, 1), (1, 1)),
        (answering((9, 9)), (0, 0), (1, 1)),
    ] {
        assert_eq!(
            request.decode_size(source),
            kept,
            "{request:?} of a {source:?} source"
        );
    }
    assert_eq!(
        format!("{:?}", ImageRequest::full()),
        "ImageRequest::full()"
    );
    assert_eq!(format!("{:?}", answering((1, 1))), "ImageRequest::new(..)");
}
