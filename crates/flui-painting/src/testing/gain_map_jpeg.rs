//! Gain-mapped JPEGs written for a test (ADR-0477 §1): a base and its map, each
//! encoded at quality 100, joined by a Multi-Picture Format index, with the map's
//! metadata as an ISO 21496-1 payload or as Ultra HDR's XMP.

#![expect(
    clippy::expect_used,
    reason = "a test JPEG that cannot be built fails its test where it is built"
)]

use image::ImageEncoder as _;

use crate::paint::{GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImagePixels};

/// How a test JPEG states its gain map's metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GainMapForm {
    /// ISO 21496-1: a version payload in the base, the metadata in the map's APP2,
    /// with a channel per colour where the metadata's channels differ.
    Iso21496,
    /// Android's Ultra HDR 1.0: `hdrgm` attributes in each image's XMP packet.
    UltraHdr,
}

/// The URN an ISO 21496-1 APP2 segment opens with.
const ISO_URN: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

/// The denominator every ISO 21496-1 fraction is written over.
const ISO_DENOMINATOR: u32 = 1_000_000;

/// `base` (RGBA8; its alpha is dropped) as a JPEG whose gain map is `map`, read
/// through `metadata` and stated as `form` says.
///
/// # Panics
///
/// When `base` is not RGBA8 or an image does not encode.
#[must_use]
pub fn gain_mapped_jpeg(
    base: &Image,
    map: &GainMapPixels,
    metadata: &GainMapMetadata,
    form: GainMapForm,
) -> Vec<u8> {
    assert_eq!(base.pixels(), ImagePixels::Rgba8, "a test base is RGBA8");
    let rgb: Vec<u8> = base
        .content()
        .pixel_bytes()
        .expect("a test base is pixels")
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[red, green, blue, _]| [red, green, blue])
        .collect();
    let base_jpeg = encode(
        &rgb,
        base.width(),
        base.height(),
        image::ExtendedColorType::Rgb8,
    );
    let (map_samples, map_colour) = match map.channels() {
        GainMapChannels::Three => (
            map.data()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[red, green, blue, _]| [red, green, blue])
                .collect(),
            image::ExtendedColorType::Rgb8,
        ),
        _ => (map.data().to_vec(), image::ExtendedColorType::L8),
    };
    let map_jpeg = encode(&map_samples, map.width(), map.height(), map_colour);

    let (base_segments, map_segments) = match form {
        GainMapForm::Iso21496 => {
            let mut version = ISO_URN.to_vec();
            version.extend_from_slice(&[0, 0, 0, 0]);
            let mut payload = ISO_URN.to_vec();
            payload.extend_from_slice(&iso_payload(metadata));
            (vec![(0xE2, version)], vec![(0xE2, payload)])
        }
        GainMapForm::UltraHdr => (
            vec![(0xE1, xmp(b"<rdf:Description hdrgm:Version=\"1.0\"/>"))],
            vec![(0xE1, xmp(ultra_hdr_description(metadata).as_bytes()))],
        ),
    };
    let map_jpeg = with_segments(&map_jpeg, &map_segments);
    let base_without_index = with_segments(&base_jpeg, &base_segments);

    // The index follows the base's other segments; its TIFF header starts after its
    // marker, length and `MPF\0`.
    let index_length = mpf_index(0, 0, 0).len();
    let tiff_start = 2
        + base_segments
            .iter()
            .map(|(_, body)| 4 + body.len())
            .sum::<usize>()
        + 4
        + 4;
    let base_length = base_without_index.len() + 4 + index_length;
    let index = mpf_index(base_length, map_jpeg.len(), base_length - tiff_start);
    let mut segments = base_segments;
    segments.push((0xE2, index));
    let mut file = with_segments(&base_jpeg, &segments);
    assert_eq!(
        file.len(),
        base_length,
        "BUG: the index's offsets count its own bytes"
    );
    file.extend_from_slice(&map_jpeg);
    file
}

/// `samples` of `colour` encoded as a JPEG at quality 100.
fn encode(samples: &[u8], width: u32, height: u32, colour: image::ExtendedColorType) -> Vec<u8> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
        .write_image(samples, width, height, colour)
        .expect("a test image encodes as JPEG");
    jpeg
}

/// `jpeg` with `segments` (marker, body) written after its start-of-image marker.
fn with_segments(jpeg: &[u8], segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    for (marker, body) in segments {
        out.extend_from_slice(&[0xFF, *marker]);
        let length = u16::try_from(body.len() + 2).expect("a test segment fits a JPEG segment");
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(body);
    }
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// A Multi-Picture Format APP2 body naming a base of `base_length` bytes and a map
/// of `map_length` at `map_offset` from the index's TIFF header (CIPA DC-007).
fn mpf_index(base_length: usize, map_length: usize, map_offset: usize) -> Vec<u8> {
    let long = |value: usize| {
        u32::try_from(value)
            .expect("a test file fits u32")
            .to_be_bytes()
    };
    let mut body = b"MPF\0MM\0*".to_vec();
    body.extend_from_slice(&8_u32.to_be_bytes());
    // Three fields: the version, the number of images, the MP entries.
    body.extend_from_slice(&3_u16.to_be_bytes());
    body.extend_from_slice(&[0xB0, 0x00, 0, 7, 0, 0, 0, 4]);
    body.extend_from_slice(b"0100");
    body.extend_from_slice(&[0xB0, 0x01, 0, 4, 0, 0, 0, 1]);
    body.extend_from_slice(&2_u32.to_be_bytes());
    // The entries follow the fields and the next-IFD offset: 8 + 2 + 3 × 12 + 4.
    body.extend_from_slice(&[0xB0, 0x02, 0, 7, 0, 0, 0, 32]);
    body.extend_from_slice(&50_u32.to_be_bytes());
    body.extend_from_slice(&0_u32.to_be_bytes());
    // The base: a primary image, at offset zero.
    body.extend_from_slice(&0x0003_0000_u32.to_be_bytes());
    body.extend_from_slice(&long(base_length));
    body.extend_from_slice(&0_u32.to_be_bytes());
    body.extend_from_slice(&[0, 0, 0, 0]);
    body.extend_from_slice(&0_u32.to_be_bytes());
    body.extend_from_slice(&long(map_length));
    body.extend_from_slice(&long(map_offset));
    body.extend_from_slice(&[0, 0, 0, 0]);
    body
}

/// ISO 21496-1's binary metadata over one denominator, in the base's colour space,
/// with a channel per colour where the channels differ.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a test value scaled to the fraction ISO 21496-1 writes"
)]
fn iso_payload(metadata: &GainMapMetadata) -> Vec<u8> {
    let channels = [
        metadata.gain_min,
        metadata.gain_max,
        metadata.gamma,
        metadata.offset_base,
        metadata.offset_alternate,
    ];
    let multichannel = channels
        .iter()
        .any(|values| values[0] != values[1] || values[0] != values[2]);
    let numerator = |value: f32| (f64::from(value) * f64::from(ISO_DENOMINATOR)).round() as i32;
    let mut payload = vec![0, 0, 0, 0];
    payload.push(0x40 | 0x08 | if multichannel { 0x80 } else { 0 });
    payload.extend_from_slice(&ISO_DENOMINATOR.to_be_bytes());
    payload.extend_from_slice(&numerator(metadata.headroom_base).to_be_bytes());
    payload.extend_from_slice(&numerator(metadata.headroom_alternate).to_be_bytes());
    for channel in 0..if multichannel { 3 } else { 1 } {
        for values in channels {
            payload.extend_from_slice(&numerator(values[channel]).to_be_bytes());
        }
    }
    payload
}

/// The `hdrgm` attributes of Ultra HDR's XMP for `metadata`, one value per field
/// where the channels agree and an `rdf:Seq` of three where they differ.
fn ultra_hdr_description(metadata: &GainMapMetadata) -> String {
    let field = |name: &str, values: [f32; 3]| {
        if values[0] == values[1] && values[0] == values[2] {
            format!(" hdrgm:{name}=\"{}\"", values[0])
        } else {
            String::new()
        }
    };
    let sequence = |name: &str, values: [f32; 3]| {
        if values[0] == values[1] && values[0] == values[2] {
            String::new()
        } else {
            format!(
                "<hdrgm:{name}><rdf:Seq><rdf:li>{}</rdf:li><rdf:li>{}</rdf:li><rdf:li>{}</rdf:li></rdf:Seq></hdrgm:{name}>",
                values[0], values[1], values[2]
            )
        }
    };
    let triples = [
        ("GainMapMin", metadata.gain_min),
        ("GainMapMax", metadata.gain_max),
        ("Gamma", metadata.gamma),
        ("OffsetSDR", metadata.offset_base),
        ("OffsetHDR", metadata.offset_alternate),
    ];
    let mut attributes = format!(
        "hdrgm:Version=\"1.0\" hdrgm:BaseRenditionIsHDR=\"False\" hdrgm:HDRCapacityMin=\"{}\" hdrgm:HDRCapacityMax=\"{}\"",
        metadata.headroom_base, metadata.headroom_alternate
    );
    let mut elements = String::new();
    for (name, values) in triples {
        attributes.push_str(&field(name, values));
        elements.push_str(&sequence(name, values));
    }
    format!("<rdf:Description {attributes}>{elements}</rdf:Description>")
}

/// An XMP APP1 body wrapping `description`.
fn xmp(description: &[u8]) -> Vec<u8> {
    let mut body = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    body.extend_from_slice(
        b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\">",
    );
    body.extend_from_slice(description);
    body.extend_from_slice(b"</rdf:RDF></x:xmpmeta>");
    body
}
