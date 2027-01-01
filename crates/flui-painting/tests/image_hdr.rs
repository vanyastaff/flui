//! A PQ or HLG PNG at decode (ADR-0477 §1): named by its `cICP` chunk or by its
//! profile's `cicp` tag, it decodes scene-referred into the working encoding, `1.0`
//! at 203 nits, as an `ImageRange::Hdr` image stored as `Rgba16Float`; other code
//! points convert like a profile, and ones a decode does not convert leave the
//! profile to decide.
//!
//! The expected values are computed here from SMPTE ST 2084 and ITU-R BT.2100, apart
//! from the decoder's own curves.

use flui_painting::paint::{
    Image, ImageDecodeError, ImagePixels, ImageRange, MAX_DECODED_IMAGE_BYTES,
};
use flui_painting::styling::srgb_to_linear;

use crate::painting_warnings::warnings_during;
use crate::png_chunks;

/// `cICP` of BT.2020 primaries and PQ, full-range RGB.
const BT2020_PQ: [u8; 4] = [9, 16, 0, 1];
/// `cICP` of BT.2020 primaries and HLG, full-range RGB.
const BT2020_HLG: [u8; 4] = [9, 18, 0, 1];

/// BT.2020's linear RGB in BT.709's, from ITU-R BT.2087 (to four places, which the
/// tolerance below covers).
const BT2020_TO_BT709: [[f64; 3]; 3] = [
    [1.6605, -0.5876, -0.0728],
    [-0.1246, 1.1329, -0.0083],
    [-0.0182, -0.1006, 1.1187],
];

/// SMPTE ST 2084's inverse EOTF: nits as a code in `0..=1`.
fn pq_encode(nits: f64) -> f64 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let y = (nits / 10_000.0).powf(m1);
    ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2)
}

/// A code in `0..=1` as a 16-bit sample.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a code in 0..=1 rounds into 0..=65535"
)]
fn sample(code: f64) -> u16 {
    (code.clamp(0.0, 1.0) * 65_535.0).round() as u16
}

/// A sample as the code it holds.
fn code(sample: u16) -> f64 {
    f64::from(sample) / 65_535.0
}

/// The decoded pixel bytes `image` holds, in the format its `pixels` names.
fn bytes(image: &Image) -> &[u8] {
    image
        .content()
        .pixel_bytes()
        .expect("a decoded image holds pixels")
}

/// The colour channels of pixel `index` of an HDR image, as linear light.
fn linear_pixel(image: &Image, index: usize) -> [f64; 3] {
    assert_eq!(image.range(), &ImageRange::Hdr);
    assert_eq!(image.pixels(), ImagePixels::Rgba16Float);
    assert_eq!(
        image.srgb8_pixels(),
        None,
        "HDR light is not clamped to sRGB"
    );
    let at = index * 8;
    let data = bytes(image);
    std::array::from_fn(|channel| {
        let bits = u16::from_le_bytes([data[at + channel * 2], data[at + channel * 2 + 1]]);
        f64::from(srgb_to_linear(half_to_f32(bits)))
    })
}

/// A half float's value.
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1F);
    let mantissa = f32::from(bits & 0x3FF);
    sign * if exponent == 0 {
        mantissa * 2.0_f32.powi(-24)
    } else {
        (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15)
    }
}

/// Whether `actual` is within half a percent of `expected`, or within `1e-4` of it
/// near zero.
fn within_half_a_percent(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 0.005 * expected.abs() + 1e-4
}

/// A PQ ramp from 0 to 1000 nits decodes as `nits / 203` in linear light within
/// 0.5%, whether its `cICP` chunk names it or its ICC profile's `cicp` tag does; a
/// BT.2020 red keeps the negative green and blue it has in sRGB's primaries, and
/// the `cICP` chunk wins over an sRGB profile beside it. A reduced decode stays HDR.
#[test]
pub(crate) fn a_pq_image_decodes_relative_to_203_nits() {
    let ramp: Vec<f64> = (0..=20).map(|step| f64::from(step) * 50.0).collect();
    let mut pixels: Vec<[u16; 3]> = ramp
        .iter()
        .map(|&nits| [sample(pq_encode(nits)); 3])
        .collect();
    // BT.2020 red at the reference white.
    let red = sample(pq_encode(203.0));
    pixels.push([red, 0, 0]);

    // ICC's `cicp` tag holds an RGB profile's matrix at zero, and a decode does not
    // expand a narrow range; `moxcms` writes a BT.709 matrix and a narrow range into
    // its own PQ profile.
    let narrow_pq_profile = moxcms::ColorProfile::new_bt2020_pq();
    let mut pq_profile = narrow_pq_profile.clone();
    pq_profile.cicp = pq_profile.cicp.map(|mut cicp| {
        cicp.matrix_coefficients = moxcms::MatrixCoefficients::Identity;
        cicp.full_range = true;
        cicp
    });
    let pq_profile = pq_profile
        .encode()
        .expect("moxcms encodes a BT.2020 PQ profile");
    let narrow_pq_profile = narrow_pq_profile
        .encode()
        .expect("moxcms encodes its BT.2020 PQ profile");
    let (warnings, narrow) = warnings_during(|| {
        Image::decode(&png_chunks::rgb16_png(
            &pixels,
            None,
            Some(&narrow_pq_profile),
        ))
    });
    assert_eq!(
        narrow.expect("its curves decide").range(),
        &ImageRange::Sdr,
        "a tag of a narrow range and a BT.709 matrix is not read as HDR"
    );
    assert_eq!(warnings, ["image_profile_refused"]);
    let srgb_profile = moxcms::ColorProfile::new_srgb()
        .encode()
        .expect("moxcms encodes its sRGB profile");
    for (what, png) in [
        (
            "cICP",
            png_chunks::rgb16_png(&pixels, Some(BT2020_PQ), None),
        ),
        (
            "a profile's cicp tag",
            png_chunks::rgb16_png(&pixels, None, Some(&pq_profile)),
        ),
        (
            "cICP beside an sRGB profile",
            png_chunks::rgb16_png(&pixels, Some(BT2020_PQ), Some(&srgb_profile)),
        ),
    ] {
        let image = Image::decode(&png).expect("a PQ PNG decodes");
        for (index, &nits) in ramp.iter().enumerate() {
            // The code the 16-bit sample holds, decoded exactly.
            let expected = nits_of(code(sample(pq_encode(nits)))) / 203.0;
            for channel in linear_pixel(&image, index) {
                assert!(
                    within_half_a_percent(channel, expected),
                    "{what}: {nits} nits read {channel}, not {expected}"
                );
            }
        }
        let relative = nits_of(code(red)) / 203.0;
        let red_pixel = linear_pixel(&image, ramp.len());
        for (channel, row) in red_pixel.iter().zip(BT2020_TO_BT709) {
            let expected = row[0] * relative;
            assert!(
                (channel - expected).abs() <= 0.005 * relative,
                "{what}: BT.2020 red reads {red_pixel:?} in sRGB's primaries"
            );
        }
        assert!(
            red_pixel[1] < 0.0 && red_pixel[2] < 0.0,
            "{what}: the negative channels are kept"
        );
    }

    // A reduced decode filters the 16-bit codes, not an 8-bit copy of them: 1000
    // nits lies between two 8-bit codes, the nearer of which is over 1% away in light.
    let bright = sample(pq_encode(1000.0));
    let reduced = Image::decode_at(
        &png_chunks::rgb16_png(&[[bright; 3]; 4], Some(BT2020_PQ), None),
        |(width, height)| (width / 2, height),
    )
    .expect("a reduced PQ PNG decodes");
    assert_eq!(reduced.pixels.range(), &ImageRange::Hdr);
    assert_eq!(reduced.pixels.width(), 2);
    let expected = nits_of(code(bright)) / 203.0;
    for index in 0..2 {
        for channel in linear_pixel(&reduced.pixels, index) {
            assert!(
                within_half_a_percent(channel, expected),
                "a reduced 1000 nits reads {channel}, not {expected}"
            );
        }
    }
}

/// Linear RGB in BT.709's, Display P3's or BT.2020's primaries, each as BT.2020's
/// and as BT.709's (ITU-R BT.2087 and SMPTE EG 432-1 with D65, to four places or
/// more, which the tolerance covers).
struct Primaries {
    cicp: u8,
    to_bt2020: [[f64; 3]; 3],
    to_bt709: [[f64; 3]; 3],
}

const PRIMARIES: [(&str, Primaries); 3] = [
    (
        "BT.709",
        Primaries {
            cicp: 1,
            to_bt2020: [
                [0.627_404, 0.329_283, 0.043_313],
                [0.069_097, 0.919_540, 0.011_362],
                [0.016_391, 0.088_013, 0.895_595],
            ],
            to_bt709: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        },
    ),
    (
        "Display P3",
        Primaries {
            cicp: 12,
            to_bt2020: [
                [0.753_833, 0.198_597, 0.047_570],
                [0.045_744, 0.941_777, 0.012_479],
                [-0.001_210, 0.017_601, 0.983_609],
            ],
            to_bt709: [
                [1.224_9, -0.224_9, 0.0],
                [-0.042_1, 1.042_1, 0.0],
                [-0.019_6, -0.078_6, 1.098_3],
            ],
        },
    ),
    (
        "BT.2020",
        Primaries {
            cicp: 9,
            to_bt2020: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            to_bt709: BT2020_TO_BT709,
        },
    ),
];

/// `matrix` applied to `rgb`.
fn times(matrix: [[f64; 3]; 3], rgb: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2])
}

/// A saturated PQ and HLG colour in each primaries `HdrConversion` takes reads in
/// sRGB's primaries within 0.5%. HLG's OOTF lights the colour by its luminance as
/// BT.2100 defines it on BT.2020 RGB, so a BT.709 or Display P3 colour is lit as
/// the same colour expressed in BT.2020: weighting the source's own channels by
/// BT.2020's coefficients lights this colour about 2% to 3% apart.
#[test]
pub(crate) fn pq_and_hlg_convert_from_each_primaries() {
    let pq_colour = [400.0, 60.0, 15.0].map(|nits| sample(pq_encode(nits)));
    let hlg_colour = [sample(0.8), sample(0.35), sample(0.25)];
    for (name, primaries) in PRIMARIES {
        let pixels = [pq_colour, hlg_colour];
        let pq = Image::decode(&png_chunks::rgb16_png(
            &pixels,
            Some([primaries.cicp, 16, 0, 1]),
            None,
        ))
        .expect("a PQ PNG decodes");
        let hlg = Image::decode(&png_chunks::rgb16_png(
            &pixels,
            Some([primaries.cicp, 18, 0, 1]),
            None,
        ))
        .expect("an HLG PNG decodes");

        let pq_expected = times(
            primaries.to_bt709,
            pq_colour.map(|sample| nits_of(code(sample)) / 203.0),
        );
        let scene = times(
            primaries.to_bt2020,
            hlg_colour.map(|sample| hlg_scene(code(sample))),
        );
        let luminance = 0.2627 * scene[0] + 0.6780 * scene[1] + 0.0593 * scene[2];
        let gain = 1000.0 * luminance.powf(0.2) / 203.0;
        let hlg_expected = times(BT2020_TO_BT709, scene.map(|channel| gain * channel));

        for (what, actual, expected) in [
            ("PQ", linear_pixel(&pq, 0), pq_expected),
            ("HLG", linear_pixel(&hlg, 1), hlg_expected),
        ] {
            for (actual, expected) in actual.iter().zip(expected) {
                assert!(
                    (actual - expected).abs() <= 0.005 * expected.abs().max(0.2),
                    "{name} {what}: {actual} against {expected}"
                );
            }
        }
    }
}

/// SMPTE ST 2084's EOTF: a code as nits.
fn nits_of(code: f64) -> f64 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let power = code.powf(1.0 / m2);
    ((power - c1).max(0.0) / (c2 - c3 * power)).powf(1.0 / m1) * 10_000.0
}

/// HLG's inverse OETF (ITU-R BT.2100, Table 5).
fn hlg_scene(code: f64) -> f64 {
    let (a, b, c) = (0.178_832_77, 0.284_668_92, 0.559_910_73);
    if code <= 0.5 {
        code * code / 3.0
    } else {
        (((code - c) / a).exp() + b) / 12.0
    }
}

/// An HLG image applies BT.2100's OOTF for a 1000-nit display (system gamma 1.2) to
/// its scene light, through its BT.2020 luminance, then reads as nits over 203
/// within 0.5%: the reference white, 75% of the signal, lands at `1.0`, and a
/// coloured pixel is lit by its luminance, not channel by channel.
#[test]
pub(crate) fn an_hlg_image_applies_its_ootf() {
    let signals = [0.1, 0.3, 0.5, 0.6, 0.75, 0.9, 1.0];
    let mut pixels: Vec<[u16; 3]> = signals.iter().map(|&signal| [sample(signal); 3]).collect();
    let colour = [sample(0.8), sample(0.5), sample(0.2)];
    pixels.push(colour);
    let image = Image::decode(&png_chunks::rgb16_png(&pixels, Some(BT2020_HLG), None))
        .expect("an HLG PNG decodes");

    let display = |scene: [f64; 3]| -> [f64; 3] {
        let luminance = 0.2627 * scene[0] + 0.6780 * scene[1] + 0.0593 * scene[2];
        let gain = 1000.0 * luminance.powf(0.2) / 203.0;
        let nits = scene.map(|channel| gain * channel);
        BT2020_TO_BT709.map(|row| row[0] * nits[0] + row[1] * nits[1] + row[2] * nits[2])
    };
    for (index, &signal) in signals.iter().enumerate() {
        let expected = display([hlg_scene(code(sample(signal))); 3]);
        let actual = linear_pixel(&image, index);
        for (actual, expected) in actual.iter().zip(expected) {
            assert!(
                within_half_a_percent(*actual, expected),
                "signal {signal}: {actual} against {expected}"
            );
        }
    }
    let white = linear_pixel(&image, 4);
    assert!(
        (white[0] - 1.0).abs() < 0.005,
        "75% HLG is the reference white: {white:?}"
    );
    let expected = display(colour.map(|sample| hlg_scene(code(sample))));
    let actual = linear_pixel(&image, signals.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert!(
            (actual - expected).abs() <= 0.005 * expected.abs().max(0.1),
            "a coloured pixel: {actual} against {expected}"
        );
    }
}

/// A `cICP` chunk that is not PQ or HLG converts like a profile: Display P3 with
/// sRGB's curve keeps a red no sRGB image holds. One a decode does not convert (a
/// narrow range) is refused once and leaves the profile beside it, or sRGB, to
/// decide. An HDR image is bounded at its stored depth before its float copy exists.
#[test]
pub(crate) fn a_cicp_tagged_png_converts_at_decode() {
    let full = u16::MAX;
    let pixels = [[full, 0, 0], [full / 2, full / 2, full / 2]];

    let p3 = Image::decode(&png_chunks::rgb16_png(&pixels, Some([12, 13, 0, 1]), None))
        .expect("a Display P3 PNG decodes");
    assert_eq!(p3.range(), &ImageRange::Sdr);
    assert_eq!(p3.pixels(), ImagePixels::Rgba16Float);
    let red: [f64; 3] = std::array::from_fn(|channel| {
        let bits = u16::from_le_bytes([bytes(&p3)[channel * 2], bytes(&p3)[channel * 2 + 1]]);
        f64::from(srgb_to_linear(half_to_f32(bits)))
    });
    let expected = PRIMARIES[1].1.to_bt709.map(|row| row[0]);
    for (actual, expected) in red.iter().zip(expected) {
        assert!(
            (actual - expected).abs() <= 0.005,
            "Display P3 red reads {red:?} in sRGB's primaries, not {expected}"
        );
    }

    let narrow = png_chunks::rgb16_png(&pixels, Some([9, 16, 0, 0]), None);
    let (warnings, decoded) = warnings_during(|| Image::decode(&narrow));
    let decoded = decoded.expect("a refused cICP still decodes");
    assert_eq!(decoded.range(), &ImageRange::Sdr);
    assert_eq!(decoded.pixels(), ImagePixels::Rgba8);
    assert_eq!(&bytes(&decoded)[..4], &[255, 0, 0, 255], "decoded as sRGB");
    assert_eq!(warnings, ["image_profile_refused"]);

    let p3_profile = moxcms::ColorProfile::new_display_p3()
        .encode()
        .expect("moxcms encodes its Display P3 profile");
    let narrow_beside_p3 = png_chunks::rgb16_png(&pixels, Some([9, 16, 0, 0]), Some(&p3_profile));
    let (_, decoded) = warnings_during(|| Image::decode(&narrow_beside_p3));
    assert_eq!(
        decoded.expect("the profile decides").pixels(),
        ImagePixels::Rgba16Float,
        "the Display P3 profile converts"
    );

    const WIDTH: u32 = 8192;
    let height = u32::try_from(MAX_DECODED_IMAGE_BYTES / (8 * u64::from(WIDTH)) + 1)
        .expect("BUG: the limit's rows fit u32");
    let large =
        png_chunks::palette_png(WIDTH, height, [128, 128, 128], &[(b"cICP", &BT2020_PQ[..])]);
    assert_eq!(
        Image::decode(&large).map(|image| image.pixels()),
        Err(ImageDecodeError::TooLarge {
            requested: u64::from(WIDTH) * u64::from(height) * 8,
            limit: MAX_DECODED_IMAGE_BYTES,
        })
    );
}
