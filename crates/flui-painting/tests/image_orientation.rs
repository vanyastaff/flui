//! An image whose Exif names an orientation (CIPA DC-008 §4.6.4) decodes the way it
//! is to be shown: its pixels, its size, the size a caller is asked for, and its gain
//! map with it.

use flui_painting::paint::{
    GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImagePixels, ImageRange,
};
use flui_painting::scene3d::{Scene3d, SurfaceContent};
use flui_painting::testing::{GainMapForm, gain_mapped_jpeg};
use image::metadata::Orientation;
use image::{DynamicImage, RgbaImage};

use crate::image_profile::display_p3_profile;
use crate::png_chunks::{PngHeader, iccp, png_of_rows};
use crate::scene3d_contract::build_glb;

/// The byte order an Exif body is written in.
#[derive(Clone, Copy, Debug)]
enum ByteOrder {
    Little,
    Big,
}

/// An Exif body whose first directory holds a resolution unit, then `orientation`.
fn exif(orientation: u16, order: ByteOrder) -> Vec<u8> {
    let short = |value: u16| match order {
        ByteOrder::Little => value.to_le_bytes(),
        ByteOrder::Big => value.to_be_bytes(),
    };
    let long = |value: u32| match order {
        ByteOrder::Little => value.to_le_bytes(),
        ByteOrder::Big => value.to_be_bytes(),
    };
    let mut body = match order {
        ByteOrder::Little => b"II*\0".to_vec(),
        ByteOrder::Big => b"MM\0*".to_vec(),
    };
    body.extend_from_slice(&long(8));
    body.extend_from_slice(&short(2));
    // Each entry: tag, SHORT, one value, the value in the first two of four bytes.
    for (tag, value) in [(0x0128, 2), (0x0112, orientation)] {
        body.extend_from_slice(&short(tag));
        body.extend_from_slice(&short(3));
        body.extend_from_slice(&long(1));
        body.extend_from_slice(&short(value));
        body.extend_from_slice(&short(0));
    }
    body.extend_from_slice(&long(0));
    body
}

/// `jpeg` with an Exif segment that names `orientation` after its first marker.
fn jpeg_with(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut body = b"Exif\0\0".to_vec();
    body.extend_from_slice(&exif(orientation, ByteOrder::Little));
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    let length = u16::try_from(body.len() + 2).expect("a small segment");
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// `pixels` as an RGBA8 PNG, whose Exif is `exif` where given.
fn png_with(pixels: &RgbaImage, exif: Option<&[u8]>) -> Vec<u8> {
    let mut rows = Vec::new();
    for row in pixels.as_raw().chunks_exact(pixels.width() as usize * 4) {
        rows.push(0);
        rows.extend_from_slice(row);
    }
    let chunks: Vec<(&[u8; 4], &[u8])> = exif.iter().map(|&body| (b"eXIf", body)).collect();
    png_of_rows(
        pixels.dimensions(),
        PngHeader {
            bit_depth: 8,
            colour_type: 6,
            adam7: false,
        },
        &chunks,
        &rows,
    )
}

/// The RGBA8 pixels of `image`, at its size.
fn rgba8(image: &Image) -> RgbaImage {
    assert_eq!(image.pixels(), ImagePixels::Rgba8);
    let bytes = image.content().pixel_bytes().expect("decoded pixels");
    RgbaImage::from_raw(image.width(), image.height(), bytes.to_vec()).expect("whole pixels")
}

/// An image no two pixels of which are alike, with a translucent corner.
fn distinct(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let at = y * width + x;
        let [_, high, middle, low] = at.to_be_bytes();
        image::Rgba([low, middle, 200 - high, if at == 0 { 128 } else { 255 }])
    })
}

/// `pixels` turned as the `image` crate turns them.
fn turned(pixels: RgbaImage, orientation: u16) -> RgbaImage {
    let orientation = u8::try_from(orientation)
        .ok()
        .and_then(Orientation::from_exif)
        .expect("one of the eight orientations");
    let mut image = DynamicImage::ImageRgba8(pixels);
    image.apply_orientation(orientation);
    image.into_rgba8()
}

/// The eight orientations, in both byte orders, over an image three pixels wide and
/// two high: the letters below are where the standard puts each stored pixel. A value
/// outside them, and a body that is no Exif, show the image as it is stored.
#[test]
pub(crate) fn each_orientation_shows_its_pixels_in_place() {
    let letter = |letter: u8| image::Rgba([letter, 0, 0, 255]);
    let picture = |rows: &str| {
        let rows: Vec<&[u8]> = rows.split('/').map(str::as_bytes).collect();
        let size = (rows[0].len() as u32, rows.len() as u32);
        RgbaImage::from_fn(size.0, size.1, |x, y| letter(rows[y as usize][x as usize]))
    };
    let stored = picture("abc/def");
    for order in [ByteOrder::Little, ByteOrder::Big] {
        for (orientation, shown) in [
            (1, "abc/def"),
            (2, "cba/fed"),
            (3, "fed/cba"),
            (4, "def/abc"),
            (5, "ad/be/cf"),
            (6, "da/eb/fc"),
            (7, "fc/eb/da"),
            (8, "cf/be/ad"),
            (0, "abc/def"),
            (9, "abc/def"),
        ] {
            let png = png_with(&stored, Some(&exif(orientation, order)));
            let image = Image::decode(&png).expect("the image decodes");
            assert_eq!(
                rgba8(&image),
                picture(shown),
                "orientation {orientation}, {order:?}"
            );
        }
    }
    for body in [&b""[..], b"II*\0", b"not an Exif body"] {
        let image = Image::decode(&png_with(&stored, Some(body))).expect("the image decodes");
        assert_eq!(rgba8(&image), stored, "Exif {body:?}");
    }
}

/// An image of many of the squares a turn copies, whose sides are no multiple of
/// theirs, turns as the `image` crate turns it pixel by pixel; a JPEG's Exif counts as
/// a PNG's does.
#[test]
pub(crate) fn a_large_image_turns_whole() {
    let stored = distinct(131, 77);
    let jpeg = {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&DynamicImage::ImageRgba8(stored.clone()).into_rgb8())
            .expect("a small JPEG encodes");
        jpeg
    };
    let plain = rgba8(&Image::decode(&jpeg).expect("the JPEG decodes"));
    for orientation in 1..=8 {
        let png = png_with(&stored, Some(&exif(orientation, ByteOrder::Big)));
        let shown = rgba8(&Image::decode(&png).expect("the PNG decodes"));
        assert!(
            shown == turned(stored.clone(), orientation),
            "a PNG at orientation {orientation}"
        );
        let shown = rgba8(&Image::decode(&jpeg_with(&jpeg, orientation)).expect("it decodes"));
        assert!(
            shown == turned(plain.clone(), orientation),
            "a JPEG at orientation {orientation}"
        );
    }
    // Each segment goes in before the ones the file has.
    let twice = jpeg_with(&jpeg_with(&jpeg, 6), 3);
    assert!(
        rgba8(&Image::decode(&twice).expect("it decodes")) == turned(plain, 6),
        "of two Exif segments the last is read"
    );
}

/// A decode at a size asks for it with the size the image is shown at, and keeps the
/// answer on the axes it was given for: the pixels are those of the stored image
/// reduced to the answer with its axes traded, then turned.
#[test]
pub(crate) fn a_turned_image_reduces_to_the_size_it_is_shown_at() {
    let stored = distinct(40, 24);
    let asked = |png: &[u8], answer: (u32, u32)| {
        let mut asked = None;
        let kept = Image::decode_at(png, |size| {
            asked = Some(size);
            answer
        })
        .expect("the image decodes");
        assert_eq!(asked, Some(kept.source_size), "the size asked with");
        kept
    };
    let plain = png_with(&stored, None);
    for orientation in 1..=8 {
        let png = png_with(&stored, Some(&exif(orientation, ByteOrder::Little)));
        let traded = orientation >= 5;
        let shown = |size: (u32, u32)| if traded { (size.1, size.0) } else { size };
        // Halved on both axes, on one alone, and past the source on one.
        for reduced in [(20, 12), (40, 12), (13, 24), (13, 90)] {
            let kept = asked(&png, shown(reduced));
            assert_eq!(kept.source_size, shown((40, 24)), "{orientation}");
            let as_stored = asked(&plain, reduced);
            assert!(
                rgba8(&kept.pixels) == turned(rgba8(&as_stored.pixels), orientation),
                "orientation {orientation} at {reduced:?}"
            );
        }
    }
}

/// The texels of `image`, whatever their depth, in rows.
fn texels(image: &Image) -> Vec<Vec<u8>> {
    let bytes = image.content().pixel_bytes().expect("decoded pixels");
    let texel = bytes.len() / (image.width() * image.height()) as usize;
    bytes.chunks_exact(texel).map(<[u8]>::to_vec).collect()
}

/// An image that converts on its way to the working encoding turns as one that does
/// not: eight bits of a Display P3 profile, within sRGB and past it, and sixteen bits
/// of a PQ one, whole and reduced.
#[test]
pub(crate) fn a_converted_image_turns_too() {
    const SIZE: (u32, u32) = (12, 8);
    let header = |bit_depth| PngHeader {
        bit_depth,
        colour_type: 2,
        adam7: false,
    };
    // Rows of one RGB triple per pixel, its samples given by `sample`.
    let rows = |sample: &dyn Fn(u32, u32) -> [Vec<u8>; 3]| -> Vec<u8> {
        (0..SIZE.1)
            .flat_map(|y| {
                std::iter::once(0).chain((0..SIZE.0).flat_map(move |x| sample(x, y).concat()))
            })
            .collect()
    };
    let near_grey = rows(&|x, y| [vec![90 + x as u8], vec![90 + y as u8 * 3], vec![100]]);
    let wide = rows(&|x, y| [vec![255 - x as u8 * 4], vec![y as u8 * 5], vec![0]]);
    let deep = rows(&|x, y| {
        [0x4000 + x * 0x700, 0x4000 + y * 0x900, 0x8000].map(|code| {
            u16::try_from(code)
                .expect("a 16-bit code")
                .to_be_bytes()
                .to_vec()
        })
    });
    let profile = iccp(&display_p3_profile());
    // BT.2020 primaries, PQ, RGB, full range.
    let pq = [9, 16, 0, 1];
    for (name, bit_depth, colour, rows, stored_as) in [
        (
            "P3 within sRGB",
            8,
            (b"iCCP", &profile[..]),
            &near_grey,
            ImagePixels::Rgba8,
        ),
        (
            "P3 past sRGB",
            8,
            (b"iCCP", &profile[..]),
            &wide,
            ImagePixels::Rgba16Float,
        ),
        (
            "PQ",
            16,
            (b"cICP", &pq[..]),
            &deep,
            ImagePixels::Rgba16Float,
        ),
    ] {
        for reduced in [SIZE, (6, 4), (5, 8)] {
            let plain = Image::decode_at(
                &png_of_rows(SIZE, header(bit_depth), &[colour], rows),
                |_| reduced,
            )
            .expect("the image decodes")
            .pixels;
            assert_eq!(plain.pixels(), stored_as, "{name}");
            let stored = texels(&plain);
            for orientation in 1..=8 {
                let body = exif(orientation, ByteOrder::Big);
                let shown = if orientation >= 5 {
                    (reduced.1, reduced.0)
                } else {
                    reduced
                };
                let kept = Image::decode_at(
                    &png_of_rows(SIZE, header(bit_depth), &[colour, (b"eXIf", &body)], rows),
                    |_| shown,
                )
                .expect("the image decodes")
                .pixels;
                assert_eq!(
                    (kept.width(), kept.height()),
                    shown,
                    "{name}, {orientation}"
                );
                // Each texel of the turned image by the place it is stored at.
                let places = turned(distinct(reduced.0, reduced.1), orientation);
                let expected: Vec<Vec<u8>> = places
                    .pixels()
                    .map(|place| stored[usize::from(place[0])].clone())
                    .collect();
                assert!(
                    texels(&kept) == expected,
                    "{name} at orientation {orientation}, {reduced:?}"
                );
            }
        }
    }
}

/// A model's texture is read where the file stores it, whatever its Exif says: its
/// texture coordinates address the stored pixels.
#[test]
pub(crate) fn a_models_texture_stays_as_it_is_stored() {
    let stored = distinct(3, 2);
    let png = png_with(&stored, Some(&exif(6, ByteOrder::Little)));
    assert_eq!(
        rgba8(&Image::decode(&png).expect("the image decodes")).dimensions(),
        (2, 3),
        "the same bytes turn as an image"
    );
    let mut bin: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|coordinate| coordinate.to_le_bytes())
        .collect();
    let positions = bin.len();
    bin.extend_from_slice(&png);
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{total}}}],
"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{positions}}},
{{"buffer":0,"byteOffset":{positions},"byteLength":{image}}}],
"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
"images":[{{"bufferView":1,"mimeType":"image/png"}}],"textures":[{{"source":0}}],
"materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
"nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        total = bin.len(),
        image = png.len(),
    );
    let scene = Scene3d::from_glb_bytes(&build_glb(&json, &bin)).expect("the model reads");
    let Some(SurfaceContent::Image(texture)) = &scene.instances()[0].material.base_color_texture
    else {
        panic!("the model's material has its image");
    };
    assert_eq!(rgba8(texture), stored);
}

/// A JPEG's gain map is stored as its base is, so it turns with it, in one channel and
/// in three, whole and reduced.
#[test]
pub(crate) fn a_gain_map_turns_with_its_base() {
    let base = Image::from_rgba8(64, 48, [90, 120, 60, 255].repeat(64 * 48));
    let map = |image: &Image| -> GainMap {
        match image.range() {
            ImageRange::GainMapped(map) => map.clone(),
            other => panic!("the image is {other:?}, not gain-mapped"),
        }
    };
    // The map's samples as RGBA8, so one rule turns either form.
    let samples = |map: &GainMap| {
        let pixels = map.pixels();
        let data = match pixels.channels() {
            GainMapChannels::Three => pixels.data().to_vec(),
            _ => pixels
                .data()
                .iter()
                .flat_map(|&gain| [gain, gain, gain, 255])
                .collect(),
        };
        RgbaImage::from_raw(pixels.width(), pixels.height(), data).expect("a whole map")
    };
    for channels in [GainMapChannels::One, GainMapChannels::Three] {
        let data: Vec<u8> = (0..24_u8)
            .flat_map(|y| (0..32_u8).map(move |x| x * 5 + y * 3))
            .flat_map(|gain| match channels {
                GainMapChannels::Three => vec![gain, gain / 2, gain / 4, 255],
                _ => vec![gain],
            })
            .collect();
        let gains = GainMapPixels::try_new(32, 24, channels, data).expect("a whole map");
        let jpeg = gain_mapped_jpeg(
            &base,
            &gains,
            &GainMapMetadata::new(0.0, 2.0),
            GainMapForm::Iso21496,
        );
        for orientation in 1..=8 {
            let sideways = jpeg_with(&jpeg, orientation);
            let traded = orientation >= 5;
            for (width, height) in [(64, 48), (32, 24)] {
                let shown = if traded {
                    (height, width)
                } else {
                    (width, height)
                };
                let kept = Image::decode_at(&sideways, |_| shown).expect("it decodes");
                let stored = Image::decode_at(&jpeg, |_| (width, height)).expect("it decodes");
                assert_eq!((kept.pixels.width(), kept.pixels.height()), shown);
                assert!(
                    samples(&map(&kept.pixels))
                        == turned(samples(&map(&stored.pixels)), orientation),
                    "{channels:?} at orientation {orientation}, {width}x{height}"
                );
            }
        }
    }
}
