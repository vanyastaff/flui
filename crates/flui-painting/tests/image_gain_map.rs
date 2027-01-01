//! A gain-mapped JPEG at decode (ADR-0477 §1): the map its Multi-Picture Format
//! index names, read through its ISO 21496-1 payload or its Ultra HDR XMP, is kept
//! beside the base as `ImageRange::GainMapped`, reduced with it; a map the decode
//! refuses keeps the base as an SDR image and says so once.

use flui_painting::paint::{
    GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
};
use flui_painting::styling::Color;
use flui_painting::testing::{GainMapForm, gain_mapped_jpeg};

use crate::painting_warnings::warnings_during;

/// A 64x48 base with a horizontal ramp, which a JPEG keeps within a few codes.
fn base() -> Image {
    let data: Vec<u8> = (0..48)
        .flat_map(|_| (0..64_u8).flat_map(|x| [x * 3, 90, 200 - x * 2, 255]))
        .collect();
    Image::from_rgba8(64, 48, data)
}

/// A 32x24 map of one sample, of `channels`.
fn map(channels: GainMapChannels, sample: u8) -> GainMapPixels {
    let data = match channels {
        GainMapChannels::Three => [sample, sample / 2, sample / 4, 255].repeat(32 * 24),
        _ => vec![sample; 32 * 24],
    };
    GainMapPixels::try_new(32, 24, channels, data).expect("a whole map")
}

/// The gain map a decode kept.
fn gain_map(image: &Image) -> &GainMap {
    match image.range() {
        ImageRange::GainMapped(gain_map) => gain_map,
        other => panic!("the image is {other:?}, not gain-mapped"),
    }
}

fn assert_close(actual: [f32; 3], expected: [f32; 3], what: &str) {
    for (actual, expected) in actual.iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 1e-4,
            "{what}: {actual} against {expected}"
        );
    }
}

/// An ISO 21496-1 JPEG with a one-channel map and one with a map per colour, and an
/// Ultra HDR JPEG whose XMP gives one field as a sequence of three, keep their map
/// at its size and samples and their metadata within the payload's fractions. The
/// base is the JPEG's own decode. A reduced decode reduces the map by the base's
/// factor.
#[test]
pub(crate) fn a_gain_mapped_jpeg_keeps_its_map_and_metadata() {
    let one = GainMapMetadata::new(0.0, 2.0)
        .gain_min([-0.5; 3])
        .gain_max([2.0; 3])
        .gamma([1.5; 3])
        .offsets([0.01; 3], [0.02; 3]);
    let per_colour = one.gain_max([2.0, 1.5, 1.0]);
    for (what, form, channels, metadata) in [
        (
            "ISO 21496-1, one channel",
            GainMapForm::Iso21496,
            GainMapChannels::One,
            one,
        ),
        (
            "ISO 21496-1, a channel per colour",
            GainMapForm::Iso21496,
            GainMapChannels::Three,
            per_colour,
        ),
        (
            "Ultra HDR",
            GainMapForm::UltraHdr,
            GainMapChannels::One,
            per_colour,
        ),
    ] {
        let jpeg = gain_mapped_jpeg(&base(), &map(channels, 200), &metadata, form);
        let (warnings, decoded) = warnings_during(|| Image::decode(&jpeg));
        let image = decoded.expect("a gain-mapped JPEG decodes");
        assert!(warnings.is_empty(), "{what}: {warnings:?}");
        let plain = Image::decode(&jpeg[..jpeg_end(&jpeg)]).expect("the base alone decodes");
        assert_eq!(
            image.content().pixel_bytes(),
            plain.content().pixel_bytes(),
            "{what}: the base is the JPEG's own decode"
        );

        let kept = gain_map(&image);
        let pixels = kept.pixels();
        assert_eq!(
            (pixels.width(), pixels.height(), pixels.channels()),
            (32, 24, channels),
            "{what}"
        );
        let first = pixels.data()[0];
        assert!(
            first.abs_diff(200) <= 2,
            "{what}: the map's sample reads {first}"
        );
        let kept = kept.metadata();
        assert_close(kept.gain_min, metadata.gain_min, what);
        assert_close(kept.gain_max, metadata.gain_max, what);
        assert_close(kept.gamma, metadata.gamma, what);
        assert_close(kept.offset_base, metadata.offset_base, what);
        assert_close(kept.offset_alternate, metadata.offset_alternate, what);
        assert_close(
            [kept.headroom_base, kept.headroom_alternate, 0.0],
            [metadata.headroom_base, metadata.headroom_alternate, 0.0],
            what,
        );
    }

    // A reduced decode reduces the map by the base's factor, rounded up where it is
    // not whole, and keeps each channel's samples.
    for (channels, form, base_size, map_size, sample) in [
        (
            GainMapChannels::One,
            GainMapForm::UltraHdr,
            (16, 12),
            (8, 6),
            &[200][..],
        ),
        (
            GainMapChannels::Three,
            GainMapForm::Iso21496,
            (24, 18),
            (12, 9),
            &[200, 100, 50, 255][..],
        ),
    ] {
        let jpeg = gain_mapped_jpeg(&base(), &map(channels, 200), &one, form);
        let reduced =
            Image::decode_at(&jpeg, |_| base_size).expect("a reduced gain-mapped JPEG decodes");
        assert_eq!((reduced.pixels.width(), reduced.pixels.height()), base_size);
        let pixels = gain_map(&reduced.pixels).pixels();
        assert_eq!(
            (pixels.width(), pixels.height(), pixels.channels()),
            (map_size.0, map_size.1, channels),
            "the map reduces by the base's factor"
        );
        for texel in pixels.data().chunks(sample.len()) {
            for (actual, expected) in texel.iter().zip(sample) {
                assert!(
                    actual.abs_diff(*expected) <= 3,
                    "{channels:?}: a reduced sample reads {texel:?}, not {sample:?}"
                );
            }
        }
    }
}

/// Where the base's JPEG ends: the end of image marker before the map's start.
fn jpeg_end(jpeg: &[u8]) -> usize {
    jpeg.windows(4)
        .position(|window| window == [0xFF, 0xD9, 0xFF, 0xD8])
        .expect("the map follows its base")
        + 2
}

/// A map the decode refuses keeps the base as an SDR image, and the decode says so
/// once with `image_gain_map_refused`: an index entry past the file's end, a map
/// larger than its base, a value out of range, a map applied in the alternate's
/// colour space, and an Ultra HDR base that is the HDR rendition. A JPEG that names
/// no map decodes SDR with nothing said.
#[test]
pub(crate) fn a_gain_map_outside_its_ranges_is_refused() {
    use flui_painting::paint::InvalidGainMap;

    let valid = GainMapMetadata::new(0.0, 2.0);
    let out_of_range = |field| Err(InvalidGainMap::OutOfRange { field });
    let try_metadata =
        |metadata| GainMap::try_new(map(GainMapChannels::One, 200), metadata).map(|_| ());
    assert_eq!(try_metadata(valid), Ok(()));
    let cases: [(&str, GainMapMetadata, &'static str); 14] = [
        (
            "an equal headroom",
            GainMapMetadata::new(1.5, 1.5),
            "headroom_alternate",
        ),
        (
            "a negative base headroom",
            GainMapMetadata::new(-0.5, 2.0),
            "headroom_base",
        ),
        (
            "a negative alternate headroom",
            GainMapMetadata::new(0.0, -2.0),
            "headroom_alternate",
        ),
        (
            "an alternate past 16 stops",
            GainMapMetadata::new(0.0, 16.5).gain_max([2.0; 3]),
            "headroom_alternate",
        ),
        (
            "a non-finite headroom",
            GainMapMetadata::new(f32::NAN, 2.0),
            "headroom_base",
        ),
        (
            "a minimum above the maximum",
            valid.gain_min([0.0, 2.5, 0.0]),
            "gain_min",
        ),
        (
            "a gain past 16 stops",
            valid.gain_max([2.0, 16.5, 2.0]),
            "gain_max",
        ),
        (
            "an infinite gain",
            valid.gain_min([f32::NEG_INFINITY, 0.0, 0.0]),
            "gain_min",
        ),
        ("a gamma of zero", valid.gamma([1.0, 1.0, 0.0]), "gamma"),
        ("a gamma past 16", valid.gamma([16.5, 1.0, 1.0]), "gamma"),
        ("a NaN gamma", valid.gamma([f32::NAN, 1.0, 1.0]), "gamma"),
        (
            "a base offset past one",
            valid.offsets([0.0, 1.5, 0.0], [0.0; 3]),
            "offset_base",
        ),
        (
            "an alternate offset past minus one",
            valid.offsets([0.0; 3], [0.0, 0.0, -1.5]),
            "offset_alternate",
        ),
        (
            "a NaN offset",
            valid.offsets([f32::NAN, 0.0, 0.0], [0.0; 3]),
            "offset_base",
        ),
    ];
    for (what, metadata, field) in cases {
        assert_eq!(try_metadata(metadata), out_of_range(field), "{what}");
    }
    // The bounds themselves are values a map can mean.
    let at_bounds = GainMapMetadata::new(0.0, 16.0)
        .gain_min([-16.0; 3])
        .gamma([16.0; 3])
        .offsets([1.0; 3], [-1.0; 3]);
    assert_eq!(try_metadata(at_bounds), Ok(()));

    let pixels = |width, height, channels, len| {
        GainMapPixels::try_new(width, height, channels, vec![0; len]).map(|_| ())
    };
    assert_eq!(
        pixels(0, 4, GainMapChannels::One, 0),
        Err(InvalidGainMap::Empty)
    );
    assert_eq!(
        pixels(4, 0, GainMapChannels::Three, 0),
        Err(InvalidGainMap::Empty)
    );
    assert_eq!(
        pixels(4, 4, GainMapChannels::Three, 4 * 4 * 3),
        Err(InvalidGainMap::LengthMismatch {
            width: 4,
            height: 4,
            actual: 48
        }),
        "a Three map holds four bytes a sample"
    );
    assert_eq!(
        pixels(4, 4, GainMapChannels::One, 15),
        Err(InvalidGainMap::LengthMismatch {
            width: 4,
            height: 4,
            actual: 15
        })
    );
    assert_eq!(pixels(4, 4, GainMapChannels::Three, 64), Ok(()));
    // A size whose sample count does not fit `usize` is refused, not wrapped.
    assert_eq!(
        pixels(u32::MAX, u32::MAX, GainMapChannels::Three, 0),
        Err(InvalidGainMap::LengthMismatch {
            width: u32::MAX,
            height: u32::MAX,
            actual: 0
        })
    );

    // A map wider or taller than the base it describes.
    let larger = |width, height| {
        let pixels = GainMapPixels::try_new(width, height, GainMapChannels::One, vec![0; 64 * 49])
            .expect("a whole map");
        base()
            .try_with_range(ImageRange::GainMapped(
                GainMap::try_new(pixels, valid).expect("metadata in range"),
            ))
            .map(|_| ())
    };
    assert_eq!(
        larger(64, 49),
        Err(InvalidGainMap::LargerThanBase {
            map_width: 64,
            map_height: 49,
            width: 64,
            height: 48
        })
    );
    assert_eq!(
        larger(49, 64),
        Err(InvalidGainMap::LargerThanBase {
            map_width: 49,
            map_height: 64,
            width: 64,
            height: 48
        })
    );
}

#[test]
pub(crate) fn an_image_with_a_range_is_a_new_image_of_pixels() {
    use flui_painting::paint::{InvalidGainMap, Ktx2Format, Ktx2Image};

    // The only handle, given a range: its allocation is freed after the new one
    // exists, so the two identities differ even when the pixels move.
    let sdr = base();
    let before = sdr.data_ptr();
    let gain_mapped = sdr
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(
                map(GainMapChannels::One, 200),
                GainMapMetadata::new(0.0, 2.0),
            )
            .expect("metadata in range"),
        ))
        .expect("the map fits its base");
    assert_ne!(gain_mapped.data_ptr(), before, "a new identity");

    // A KTX2 container's blocks take no range: a ranged image is pixels.
    let blocks = vec![0_u8; 8];
    let ktx2 = Image::from_ktx2(
        Ktx2Image::parse(
            &Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 4, 4, &[&blocks]).expect("encodes"),
        )
        .expect("parses"),
    );
    assert_eq!(ktx2.range(), &ImageRange::Sdr);
    for range in [ImageRange::Hdr, ImageRange::Sdr] {
        assert_eq!(
            ktx2.clone()
                .try_with_range(range)
                .map(|image| image.data_ptr()),
            Err(InvalidGainMap::NotPixels)
        );
    }
}

#[test]
pub(crate) fn a_refused_gain_map_keeps_its_base() {
    let metadata = GainMapMetadata::new(0.0, 2.0);
    let iso = gain_mapped_jpeg(
        &base(),
        &map(GainMapChannels::One, 200),
        &metadata,
        GainMapForm::Iso21496,
    );
    let ultra_hdr = gain_mapped_jpeg(
        &base(),
        &map(GainMapChannels::One, 200),
        &metadata,
        GainMapForm::UltraHdr,
    );

    let past_the_end = iso[..iso.len() - 16].to_vec();
    let larger = gain_mapped_jpeg(
        &Image::solid_color(16, 16, Color::WHITE),
        &map(GainMapChannels::One, 200),
        &metadata,
        GainMapForm::Iso21496,
    );
    let mut out_of_range = metadata;
    out_of_range.gamma = [0.0; 3];
    let out_of_range = gain_mapped_jpeg(
        &base(),
        &map(GainMapChannels::One, 200),
        &out_of_range,
        GainMapForm::Iso21496,
    );
    // The map's payload follows the second URN: its versions, then its flags.
    let urn = b"urn:iso:std:iso:ts:21496:-1\0";
    let mut alternate_space = iso.clone();
    let payload = alternate_space
        .windows(urn.len())
        .enumerate()
        .filter(|(_, window)| *window == urn)
        .nth(1)
        .map(|(at, _)| at + urn.len())
        .expect("the map's payload");
    alternate_space[payload + 4] &= !0x40;
    let hdr_base = replace(
        &ultra_hdr,
        b"BaseRenditionIsHDR=\"False\"",
        b"BaseRenditionIsHDR=\"True\" ",
    );

    for (what, jpeg) in [
        ("an index entry past the end", &past_the_end),
        ("a map larger than its base", &larger),
        ("a gamma of zero", &out_of_range),
        ("the alternate's colour space", &alternate_space),
        ("an HDR base", &hdr_base),
    ] {
        let (warnings, decoded) = warnings_during(|| Image::decode(jpeg));
        let image = decoded.expect("the base decodes");
        assert_eq!(image.range(), &ImageRange::Sdr, "{what}");
        assert_eq!(warnings, ["image_gain_map_refused"], "{what}");
    }

    let plain = &iso[..jpeg_end(&iso)];
    let plain = replace(plain, urn, b"urn:example:not-a-gain-map\0\0");
    let (warnings, decoded) = warnings_during(|| Image::decode(&plain));
    assert_eq!(
        decoded.expect("a plain JPEG decodes").range(),
        &ImageRange::Sdr
    );
    assert!(
        warnings.is_empty(),
        "a JPEG naming no map says nothing: {warnings:?}"
    );

    // A whole Multi-Picture file whose second image is no gain map (a camera's
    // preview or depth map): neither image names one, so the base decodes silently.
    let not_a_map = b"urn:example:not-a-gain-map\0\0";
    let preview = replace(&replace(&iso, urn, not_a_map), urn, not_a_map);
    assert_eq!(preview.len(), iso.len(), "the second image is whole");
    let (warnings, decoded) = warnings_during(|| Image::decode(&preview));
    let image = decoded.expect("a Multi-Picture JPEG decodes");
    assert_eq!(image.range(), &ImageRange::Sdr);
    assert_eq!((image.width(), image.height()), (64, 48));
    assert!(
        warnings.is_empty(),
        "a second image that is no map says nothing: {warnings:?}"
    );
}

/// `bytes` with the first `from` replaced by `to`, of the same length.
fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len(), "a replacement keeps every offset");
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .expect("the bytes hold the text replaced");
    let mut out = bytes.to_vec();
    out[at..at + to.len()].copy_from_slice(to);
    out
}
