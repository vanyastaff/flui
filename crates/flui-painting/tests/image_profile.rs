//! An image's ICC profile at decode (ADR-0470 §3): a wide profile converts into the
//! working encoding and keeps its gamut as `Rgba16Float`, an sRGB one or an image
//! within sRGB stays RGBA8, a refused profile decodes as sRGB and says so once, and
//! the float copy is bounded at its own depth before it is allocated.

use flui_foundation::testing::heap::largest_allocation_during;
use flui_painting::paint::{
    Image, ImageDataError, ImageDecodeError, ImagePixels, MAX_DECODED_IMAGE_BYTES,
};
use flui_painting::styling::Color;
use image::ImageEncoder as _;

use crate::painting_warnings::warnings_during;
use crate::png_chunks;

/// The decoded pixel bytes `image` holds, in the format its `pixels` names.
fn bytes(image: &Image) -> &[u8] {
    image
        .content()
        .pixel_bytes()
        .expect("a decoded image holds pixels")
}

/// `pixels` encoded as a PNG carrying `profile` in its `iCCP` chunk.
fn png_tagged(pixels: &image::RgbaImage, profile: Vec<u8>) -> Vec<u8> {
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder
        .set_icc_profile(profile)
        .expect("the PNG encoder writes a profile");
    encoder
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("an RGBA image encodes as PNG");
    png
}

/// A 16-bit RGBA PNG of `pixels`, carrying `profile` where there is one.
fn png16_tagged(
    pixels: &image::ImageBuffer<image::Rgba<u16>, Vec<u16>>,
    profile: Option<Vec<u8>>,
) -> Vec<u8> {
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    if let Some(profile) = profile {
        encoder
            .set_icc_profile(profile)
            .expect("the PNG encoder writes a profile");
    }
    let bytes: Vec<u8> = pixels
        .as_raw()
        .iter()
        // `image` takes 16-bit samples in native order and writes them big-endian.
        .flat_map(|word| word.to_ne_bytes())
        .collect();
    encoder
        .write_image(
            &bytes,
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba16,
        )
        .expect("a 16-bit RGBA image encodes as PNG");
    png
}

pub(crate) fn display_p3_profile() -> Vec<u8> {
    moxcms::ColorProfile::new_display_p3()
        .encode()
        .expect("moxcms encodes its Display P3 profile")
}

fn srgb_profile() -> Vec<u8> {
    moxcms::ColorProfile::new_srgb()
        .encode()
        .expect("moxcms encodes its sRGB profile")
}

/// The four channels of pixel `index` of a `Rgba16Float` image.
fn float_pixel(image: &Image, index: usize) -> [f32; 4] {
    assert_eq!(image.pixels(), ImagePixels::Rgba16Float);
    let at = index * 8;
    let data = bytes(image);
    std::array::from_fn(|channel| {
        half_to_f32(u16::from_le_bytes([
            data[at + channel * 2],
            data[at + channel * 2 + 1],
        ]))
    })
}

/// A finite binary16 value, read independently of the decoder's encoder.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1F);
    let mantissa = f32::from(bits & 0x03FF);
    assert!(exponent < 31, "a stored channel is finite: {bits:#06x}");
    sign * if exponent == 0 {
        mantissa * 2.0_f32.powi(-24)
    } else {
        (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15)
    }
}

/// A Display P3 PNG converts at decode: its pure red, outside sRGB, comes out as
/// `Rgba16Float` holding the extended-range sRGB `Color::display_p3` gives for it, and
/// its white stays white. A P3 image whose colours all lie within sRGB, an sRGB-tagged
/// image and a 16-bit sRGB-tagged image stay RGBA8.
pub(crate) fn an_icc_tagged_png_converts_at_decode() {
    let wide = image::RgbaImage::from_fn(2, 1, |x, _| {
        if x == 0 {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([255, 255, 255, 128])
        }
    });
    let decoded = Image::decode(&png_tagged(&wide, display_p3_profile())).expect("the PNG decodes");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba16Float);
    assert_eq!(bytes(&decoded).len(), 2 * 8);
    let expected = Color::display_p3(1.0, 0.0, 0.0, 1.0).to_rgba_f32_array();
    let red = float_pixel(&decoded, 0);
    for (channel, (got, want)) in red.into_iter().zip(expected).enumerate() {
        assert!(
            (got - want).abs() < 4e-3,
            "channel {channel}: {got} against {want}"
        );
    }
    assert!(red[1] < -0.2, "P3 red keeps its negative green: {red:?}");
    let white = float_pixel(&decoded, 1);
    for channel in &white[..3] {
        assert!((channel - 1.0).abs() < 4e-3, "white stays white: {white:?}");
    }
    assert!(
        (white[3] - 128.0 / 255.0).abs() < 1e-3,
        "alpha is not converted"
    );

    // A P3 grey ramp lies within sRGB: it converts, then stays RGBA8 at the sRGB bytes.
    let greys = image::RgbaImage::from_fn(5, 1, |x, _| {
        let level = u8::try_from(x * 60).expect("the ramp fits a byte");
        image::Rgba([level, level, level, 255])
    });
    let decoded =
        Image::decode(&png_tagged(&greys, display_p3_profile())).expect("the PNG decodes");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba8);
    for (got, want) in bytes(&decoded).iter().zip(greys.as_raw()) {
        assert!(got.abs_diff(*want) <= 1, "{got} against {want}");
    }

    // An sRGB profile, whatever its bytes, is no conversion: the bytes come out as they went in.
    let colours = image::RgbaImage::from_fn(4, 4, |x, y| {
        image::Rgba([
            u8::try_from(x * 80).expect("fits"),
            u8::try_from(y * 80).expect("fits"),
            200,
            255,
        ])
    });
    let decoded = Image::decode(&png_tagged(&colours, srgb_profile())).expect("the PNG decodes");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba8);
    assert_eq!(bytes(&decoded), colours.as_raw().as_slice());

    // A 16-bit P3 source converts from its own depth: a red of 32768/65535, half way
    // between two 8-bit codes, keeps the value no RGBA8 copy holds (127 or 128 land
    // about 0.002 away once converted).
    let deep = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_pixel(
        1,
        1,
        image::Rgba([32_768, 0, 0, 65_535]),
    );
    let decoded =
        Image::decode(&png16_tagged(&deep, Some(display_p3_profile()))).expect("the PNG decodes");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba16Float);
    let want = Color::display_p3(32_768.0 / 65_535.0, 0.0, 0.0, 1.0).red_f32();
    let red = float_pixel(&decoded, 0);
    assert!((red[0] - want).abs() < 1e-3, "{red:?} against {want}");

    // A 16-bit image with an sRGB profile or none is no conversion: RGBA8, as before.
    let ramp = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(4, 1, |x, _| {
        let level = u16::try_from(x * 20_000).expect("fits");
        image::Rgba([level, 65_535 - level, 32_768, 65_535])
    });
    for (what, profile) in [("sRGB", Some(srgb_profile())), ("untagged", None)] {
        let decoded = Image::decode(&png16_tagged(&ramp, profile)).expect("the PNG decodes");
        assert_eq!(decoded.pixels(), ImagePixels::Rgba8, "{what}");
        let narrowed: Vec<u8> = ramp
            .as_raw()
            .iter()
            .map(|&word| u8::try_from((u32::from(word) + 128) / 257).expect("fits"))
            .collect();
        for (got, want) in bytes(&decoded).iter().zip(&narrowed) {
            assert!(got.abs_diff(*want) <= 1, "{what}: {got} against {want}");
        }
    }
}

/// A profile converts at the size `decode_at` reduces to: a Display P3 red image, 8-bit
/// or 16-bit, reduced to half its size still holds the extended red as `Rgba16Float`.
pub(crate) fn a_reduced_icc_tagged_png_converts_at_its_size() {
    let expected = Color::display_p3(1.0, 0.0, 0.0, 1.0).to_rgba_f32_array();
    let narrow = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let deep = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_pixel(
        4,
        4,
        image::Rgba([65_535, 0, 0, 65_535]),
    );
    for (what, png) in [
        ("8-bit", png_tagged(&narrow, display_p3_profile())),
        ("16-bit", png16_tagged(&deep, Some(display_p3_profile()))),
    ] {
        let decoded = Image::decode_at(&png, |_| (2, 2)).expect("the PNG decodes");
        assert_eq!(decoded.source_size, (4, 4), "{what}");
        let image = decoded.pixels;
        assert_eq!((image.width(), image.height()), (2, 2), "{what}");
        assert_eq!(image.pixels(), ImagePixels::Rgba16Float, "{what}");
        for index in 0..4 {
            let red = float_pixel(&image, index);
            for (channel, (got, want)) in red.into_iter().zip(expected).enumerate() {
                assert!(
                    (got - want).abs() < 4e-3,
                    "{what} pixel {index} channel {channel}: {got} against {want}"
                );
            }
        }
    }
}

/// A grey image tagged with a grey profile converts through it: a linear grey of
/// 128/255 is 0.502 in linear light and lands at the sRGB code of that light, 188,
/// in every channel.
pub(crate) fn a_grey_profile_converts_at_decode() {
    let linear_grey = moxcms::ColorProfile::new_gray_with_gamma(1.0)
        .encode()
        .expect("moxcms encodes a grey profile");
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder
        .set_icc_profile(linear_grey)
        .expect("the PNG encoder writes a profile");
    encoder
        .write_image(&[128, 128], 2, 1, image::ExtendedColorType::L8)
        .expect("a grey image encodes as PNG");
    let (warnings, decoded) = warnings_during(|| Image::decode(&png));
    let decoded = decoded.expect("the PNG decodes");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba8);
    for pixel in bytes(&decoded).as_chunks::<4>().0 {
        assert!(
            pixel[..3].iter().all(|channel| channel.abs_diff(188) <= 1) && pixel[3] == 255,
            "{pixel:?}"
        );
    }
    assert!(
        warnings.is_empty(),
        "a grey profile is not refused: {warnings:?}"
    );
}

/// `Image`'s serde form carries its pixel format and range: an `Rgba16Float` HDR
/// image and a gain-mapped one round-trip as themselves, a map larger than its base
/// is refused, and a form written before the format was carried reads as RGBA8.
#[cfg(feature = "serde")]
pub(crate) fn an_image_serde_form_carries_its_pixels() {
    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, ImageRange,
    };

    let half_white: Vec<u8> = [0x00, 0x3C].repeat(4 * 2);
    let wide = Image::try_from_pixels(2, 1, half_white, ImagePixels::Rgba16Float)
        .expect("finite half floats")
        .try_with_range(ImageRange::Hdr)
        .expect("an HDR image has no map");
    let json = serde_json::to_string(&wide).expect("an image serializes");
    let back: Image = serde_json::from_str(&json).expect("an image deserializes");
    assert_eq!(back.pixels(), ImagePixels::Rgba16Float);
    assert_eq!(back.range(), &ImageRange::Hdr);
    assert_eq!(bytes(&back), bytes(&wide));
    assert_eq!((back.width(), back.height()), (2, 1));

    let map =
        GainMapPixels::try_new(2, 1, GainMapChannels::One, vec![10, 250]).expect("two samples");
    let range = ImageRange::GainMapped(
        GainMap::try_new(map, GainMapMetadata::new(0.0, 1.5)).expect("metadata in range"),
    );
    let mapped = Image::from_rgba8(2, 1, vec![9; 8])
        .try_with_range(range.clone())
        .expect("the map fits its base");
    let json = serde_json::to_value(&mapped).expect("an image serializes");
    let back: Image = serde_json::from_value(json.clone()).expect("an image deserializes");
    assert_eq!(back.range(), &range);
    let mut larger = json;
    larger["width"] = serde_json::json!(1);
    larger["data"] = serde_json::json!([9, 9, 9, 9]);
    assert!(
        serde_json::from_value::<Image>(larger).is_err(),
        "a map larger than its base is refused"
    );

    let narrow = Image::from_rgba8(1, 1, vec![1, 2, 3, 4]);
    let mut value = serde_json::to_value(&narrow).expect("an image serializes");
    value
        .as_object_mut()
        .expect("an image serializes as a map")
        .remove("pixels")
        .expect("the form names its pixels");
    let older: Image = serde_json::from_value(value).expect("an older form deserializes");
    assert_eq!(older.pixels(), ImagePixels::Rgba8);
    assert_eq!(bytes(&older), [1, 2, 3, 4]);
}

/// A profile over 1 MiB and a profile `moxcms` cannot read decode as sRGB, the bytes
/// unconverted, and each decode says so once on `flui.painting`. A profile that
/// inflates far past 1 MiB stops inflating there: its decode asks for no block much
/// over twice the bound, where inflating under the decode's limit would ask for all
/// 8 MiB.
pub(crate) fn a_refused_profile_decodes_as_srgb() {
    let pixels = image::RgbaImage::from_fn(3, 2, |x, y| {
        image::Rgba([
            u8::try_from(x * 100).expect("fits"),
            u8::try_from(y * 200).expect("fits"),
            7,
            255,
        ])
    });
    // A Display P3 profile padded past 1 MiB: it would convert were it read.
    let mut oversize = display_p3_profile();
    oversize.resize(1024 * 1024 + 1, 0);
    let malformed = b"not an ICC profile, just forty bytes of it".to_vec();
    // 8 MiB of profile that the PNG encoder deflates to about 8 KiB.
    let mut inflating = display_p3_profile();
    inflating.resize(8 * 1024 * 1024, 0);
    for (what, profile) in [
        ("over 1 MiB", oversize),
        ("malformed", malformed),
        ("inflating to 8 MiB", inflating),
    ] {
        let png = png_tagged(&pixels, profile);
        let (warnings, (largest, decoded)) =
            warnings_during(|| largest_allocation_during(|| Image::decode(&png)));
        let decoded = decoded.expect("a refused profile still decodes");
        assert_eq!(decoded.pixels(), ImagePixels::Rgba8, "{what}");
        assert_eq!(bytes(&decoded), pixels.as_raw().as_slice(), "{what}");
        assert_eq!(
            warnings,
            ["image_profile_refused"],
            "{what}: one warning, image_profile_refused"
        );
        assert!(
            largest <= 2 * 1024 * 1024 + 64 * 1024,
            "{what}: the profile stops inflating at its bound, asking for {largest} bytes"
        );
    }
}

/// `pixels` rows of `width` pixels in one colour, as a 1-bit palette PNG carrying
/// `profile`, written with stored deflate blocks so a large image stays a few MiB.
fn palette_png(width: u32, height: u32, colour: [u8; 3], profile: &[u8]) -> Vec<u8> {
    png_chunks::palette_png(
        width,
        height,
        colour,
        &[(b"iCCP", png_chunks::iccp(profile).as_slice())],
    )
}

/// An image its profile makes wider than sRGB is bounded as its `Rgba16Float` copy,
/// eight bytes a pixel: a Display P3 red image whose RGBA8 copy fits the limit and
/// whose float copy does not is refused with what the float copy would take, and that
/// copy is never allocated. The same image within sRGB decodes as RGBA8.
pub(crate) fn a_float_image_is_bounded_at_its_stored_depth() {
    const WIDTH: u32 = 8192;
    let height = u32::try_from(MAX_DECODED_IMAGE_BYTES / (8 * u64::from(WIDTH)) + 1)
        .expect("BUG: the limit's rows fit u32");
    let pixels = u64::from(WIDTH) * u64::from(height);
    assert!(pixels * 4 <= MAX_DECODED_IMAGE_BYTES, "the RGBA8 copy fits");
    assert!(
        pixels * 8 > MAX_DECODED_IMAGE_BYTES,
        "the float copy does not"
    );

    let red = palette_png(WIDTH, height, [255, 0, 0], &display_p3_profile());
    let (largest, refused) = largest_allocation_during(|| Image::decode(&red));
    assert_eq!(
        refused,
        Err(ImageDecodeError::TooLarge {
            requested: pixels * 8,
            limit: MAX_DECODED_IMAGE_BYTES,
        })
    );
    assert!(
        largest <= MAX_DECODED_IMAGE_BYTES,
        "the float copy is refused before it is allocated: {largest} bytes"
    );

    // A P3 grey of the same size lies within sRGB and decodes as RGBA8.
    let grey = palette_png(WIDTH, height, [128, 128, 128], &display_p3_profile());
    let decoded = Image::decode(&grey).expect("an image within sRGB fits as RGBA8");
    assert_eq!(decoded.pixels(), ImagePixels::Rgba8);
    assert_eq!(bytes(&decoded).len() as u64, pixels * 4);

    // A small P3 red image fits as its float copy.
    let small = Image::decode(&palette_png(16, 16, [255, 0, 0], &display_p3_profile()))
        .expect("a small wide image decodes");
    assert_eq!(small.pixels(), ImagePixels::Rgba16Float);
    assert_eq!(bytes(&small).len(), 16 * 16 * 8);
}

/// An `Rgba16Float` image holds finite channels and an alpha in `0.0..=1.0`: a
/// buffer with an infinity, a NaN or an alpha past one is refused at the first such
/// pixel, and a buffer of the wrong length by its byte count.
pub(crate) fn a_float_image_refuses_a_channel_that_is_not_finite() {
    let image_of = |pixels: &[[u16; 4]]| {
        let data: Vec<u8> = pixels
            .iter()
            .flatten()
            .flat_map(|channel| channel.to_le_bytes())
            .collect();
        let width = u32::try_from(pixels.len()).expect("a short row");
        Image::try_from_pixels(width, 1, data, ImagePixels::Rgba16Float)
    };
    // 1.25, -0.25, 65504 and 1.0 are finite; 0x7C00 is infinity, 0x7E00 NaN, 0x4000 2.0.
    let wide = [0x3D00, 0xB400, 0x7BFF, 0x3C00];
    let image = image_of(&[wide, wide]).expect("finite channels");
    assert_eq!(image.pixels(), ImagePixels::Rgba16Float);
    assert_eq!(bytes(&image).len(), 16);
    for (what, bad) in [
        ("an infinite red", [0x7C00, 0, 0, 0x3C00]),
        ("a NaN blue", [0, 0, 0x7E00, 0x3C00]),
        ("an alpha of two", [0, 0, 0, 0x4000]),
        ("a negative alpha", [0, 0, 0, 0xBC00]),
    ] {
        assert_eq!(
            image_of(&[wide, bad]).map(|image| image.pixels()),
            Err(ImageDataError::ChannelOutOfRange { pixel: 1 }),
            "{what}"
        );
    }
    assert_eq!(
        Image::try_from_pixels(2, 1, vec![0; 8], ImagePixels::Rgba16Float)
            .map(|image| image.pixels()),
        Err(ImageDataError::LengthMismatch {
            width: 2,
            height: 1,
            expected: 16,
            actual: 8,
        })
    );
}

/// An `Rgba16Float` sky projects through its own half floats: a uniform sky of
/// sRGB-encoded 0.5 projects as its RGBA8 twin of code 128 does within the byte's
/// rounding, and one of 1.25 per channel, which no RGBA8 sky holds, projects
/// `L(0,0) = 4π Y(0,0)` times its linear radiance.
pub(crate) fn a_float_sky_projects_its_own_radiance() {
    use flui_painting::scene3d::RadianceSh9;
    /// `Y(0,0)`, the constant spherical harmonic.
    const Y00: f64 = 0.282_094_791_773_878_14;
    let sky = |bits: u16| {
        let data: Vec<u8> = std::iter::repeat_n([bits, bits, bits, 0x3C00], 32 * 16)
            .flatten()
            .flat_map(u16::to_le_bytes)
            .collect();
        let image = Image::try_from_pixels(32, 16, data, ImagePixels::Rgba16Float)
            .expect("finite half floats");
        *RadianceSh9::try_from_equirect(&image)
            .expect("the image has pixels")
            .coefficients()
    };
    let encoded_to_linear = |encoded: f64| ((encoded + 0.055) / 1.055).powf(2.4);

    let half = sky(0x3800);
    let twin = *RadianceSh9::try_from_equirect(&Image::from_rgba8(
        32,
        16,
        [128, 128, 128, 255].repeat(32 * 16),
    ))
    .expect("the image has pixels")
    .coefficients();
    for (index, (float, bytes)) in half.iter().zip(&twin).enumerate() {
        for (float, bytes) in float.iter().zip(bytes) {
            assert!(
                (float - bytes).abs() < 0.02 * bytes.abs().max(1e-3),
                "coefficient {index}: {float} against {bytes}"
            );
        }
    }

    let bright = sky(0x3D00);
    let want = 4.0 * std::f64::consts::PI * Y00 * encoded_to_linear(1.25);
    for value in bright[0] {
        assert!(
            (f64::from(value) - want).abs() < 5e-3 * want,
            "L(0,0) {value} against {want}"
        );
    }
}
