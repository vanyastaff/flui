//! A PQ or HLG image decoded scene-referred into the working encoding (ADR-0477 §1):
//! linear light over the 203-nit reference white of ITU-R BT.2408, in sRGB's
//! primaries, encoded as extended-range sRGB and stored as `Rgba16Float`.
//!
//! The curves are written here from their standards rather than taken from
//! `moxcms`, whose PQ and HLG curves from code points are 1024-entry tables and whose
//! HLG raises each channel to the system gamma instead of applying the OOTF to the
//! luminance.

use std::convert::Infallible;

use super::ImageDecodeError;
use super::image::{Image, ImagePixels};
use super::image_channels::{self, Linear, Planes, Sample};
use super::image_profile::SourcePixels;
use super::image_range::ImageRange;

/// The nits SDR white sits at in an HDR image: the HDR reference white of ITU-R
/// BT.2408.
pub(super) const HDR_REFERENCE_WHITE_NITS: f32 = 203.0;

/// The nominal peak HLG's OOTF is applied for, in nits (ITU-R BT.2100, Table 5).
const HLG_NOMINAL_PEAK_NITS: f32 = 1000.0;

/// The system gamma of HLG's OOTF at a 1000-nit peak (ITU-R BT.2100, Table 5).
const HLG_SYSTEM_GAMMA: f32 = 1.2;

/// BT.2020's linear RGB in BT.709's (sRGB's) primaries, both D65 (ITU-R BT.2087,
/// equation 3, the inverse of its M2 matrix to six places).
const BT2020_TO_BT709: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641, -0.072_850],
    [-0.124_550, 1.132_9, -0.008_349],
    [-0.018_151, -0.100_579, 1.118_73],
];

/// Display P3's linear RGB in sRGB's primaries, both D65 (SMPTE EG 432-1's
/// primaries with D65 white, through CIE XYZ).
const DISPLAY_P3_TO_BT709: [[f32; 3]; 3] = [
    [1.224_940_2, -0.224_940_4, 0.0],
    [-0.042_056_9, 1.042_057_1, 0.0],
    [-0.019_637_6, -0.078_636_1, 1.098_273_5],
];

/// The rows that leave a colour as it is.
const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// An image's coding-independent code points (ITU-T H.273), from a PNG's `cICP`
/// chunk or an ICC profile's `cicp` tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cicp {
    pub(super) primaries: u8,
    pub(super) transfer: u8,
    pub(super) matrix: u8,
    pub(super) full_range: bool,
}

/// The transfer function of an HDR image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HdrTransfer {
    /// SMPTE ST 2084 over an absolute 10 000-nit range.
    Pq,
    /// ARIB STD-B67, relative to the display's peak.
    Hlg,
}

/// The primaries of an HDR image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HdrPrimaries {
    Bt709,
    DisplayP3,
    Bt2020,
}

impl HdrPrimaries {
    /// The weights of a colour's luminance in these primaries.
    const fn luminance(self) -> [f32; 3] {
        match self {
            Self::Bt709 => [0.2126, 0.7152, 0.0722],
            Self::DisplayP3 => [0.228_974_6, 0.691_738_5, 0.079_286_9],
            Self::Bt2020 => [0.2627, 0.6780, 0.0593],
        }
    }

    /// The rows that take linear RGB in these primaries to linear RGB in sRGB's.
    const fn to_bt709(self) -> [[f32; 3]; 3] {
        match self {
            Self::Bt709 => IDENTITY,
            Self::DisplayP3 => DISPLAY_P3_TO_BT709,
            Self::Bt2020 => BT2020_TO_BT709,
        }
    }
}

/// The conversion of a PQ or HLG image into the working encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HdrConversion {
    transfer: HdrTransfer,
    primaries: HdrPrimaries,
}

impl HdrConversion {
    /// The conversion `cicp` names, or `None` where it is not a full-range RGB image
    /// in PQ or HLG with BT.709, Display P3 or BT.2020 primaries.
    pub(super) fn of(cicp: Cicp) -> Option<Self> {
        let transfer = match cicp.transfer {
            16 => HdrTransfer::Pq,
            18 => HdrTransfer::Hlg,
            _ => return None,
        };
        let primaries = match cicp.primaries {
            1 => HdrPrimaries::Bt709,
            9 => HdrPrimaries::Bt2020,
            12 => HdrPrimaries::DisplayP3,
            _ => return None,
        };
        (cicp.matrix == 0 && cicp.full_range).then_some(Self {
            transfer,
            primaries,
        })
    }

    /// Whether `cicp` names PQ or HLG, whatever its primaries, matrix and range.
    pub(super) const fn names_hdr(cicp: Cicp) -> bool {
        matches!(cicp.transfer, 16 | 18)
    }

    /// `source` converted into the working encoding as an [`ImageRange::Hdr`] image
    /// stored as `Rgba16Float`, refused when that copy would take more than `limit`
    /// bytes, before it is allocated.
    pub(super) fn convert(
        self,
        source: &SourcePixels,
        limit: u64,
    ) -> Result<Image, ImageDecodeError> {
        let (width, height) = source.size();
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(8))
            .unwrap_or(u64::MAX);
        if bytes > limit {
            return Err(ImageDecodeError::TooLarge {
                requested: bytes,
                limit,
            });
        }
        let malformed =
            |error: &dyn std::fmt::Display| ImageDecodeError::Malformed(error.to_string());
        let data = match source {
            SourcePixels::Rgba8(pixels) => self.convert_samples(pixels.as_raw()),
            SourcePixels::Rgba16(pixels) => self.convert_samples(pixels.as_raw()),
        };
        Image::try_from_pixels(width, height, data, ImagePixels::Rgba16Float)
            .map_err(|error| malformed(&error))?
            .try_with_range(ImageRange::Hdr)
            .map_err(|error| malformed(&error))
    }

    /// The straight RGBA `samples` in the working encoding, as `Rgba16Float` bytes.
    fn convert_samples<S: Sample>(self, samples: &[S]) -> Vec<u8> {
        let pixels = samples.as_chunks::<4>().0;
        let to_srgb = self.primaries.to_bt709();
        let linear = match self.transfer {
            HdrTransfer::Pq => {
                Linear::of_curve::<S>(|code| pq_nits(code) / HDR_REFERENCE_WHITE_NITS, to_srgb)
            }
            HdrTransfer::Hlg => Linear::of_curve::<S>(hlg_scene_linear, IDENTITY),
        };
        let weights = self.primaries.luminance();
        let converted = image_channels::to_rgba16_float(pixels, |block, planes| {
            linear.read(block, planes);
            if self.transfer == HdrTransfer::Hlg {
                apply_ootf(planes, weights);
                image_channels::mix(planes, to_srgb, [0.0; 3]);
            }
            Ok::<(), Infallible>(())
        });
        match converted {
            Ok(bytes) => bytes,
            Err(never) => match never {},
        }
    }
}

/// Turns HLG's scene light into the light of a 1000-nit display, `1.0` at 203 nits, by
/// BT.2100's OOTF: F_D = L_W · Y_S^(γ−1) · E, zero where Y_S is. `weights` are the
/// luminance of the planes' primaries.
fn apply_ootf(planes: &mut Planes, weights: [f32; 3]) {
    let [red, green, blue] = planes;
    for ((red, green), blue) in red.iter_mut().zip(green).zip(blue) {
        let luminance = weights[0] * *red + weights[1] * *green + weights[2] * *blue;
        let gain = if luminance > 0.0 {
            HLG_NOMINAL_PEAK_NITS / HDR_REFERENCE_WHITE_NITS
                * luminance.powf(HLG_SYSTEM_GAMMA - 1.0)
        } else {
            0.0
        };
        for channel in [red, green, blue] {
            *channel *= gain;
        }
    }
}

/// SMPTE ST 2084's EOTF: an encoded value in `0..=1` as nits.
fn pq_nits(encoded: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let power = encoded.clamp(0.0, 1.0).powf(1.0 / M2);
    let normalized = ((power - C1).max(0.0) / (C2 - C3 * power)).powf(1.0 / M1);
    normalized * 10_000.0
}

/// HLG's inverse OETF (ITU-R BT.2100, Table 5): an encoded value in `0..=1` as
/// normalized scene light in `0..=1`.
fn hlg_scene_linear(encoded: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let encoded = encoded.clamp(0.0, 1.0);
    if encoded <= 0.5 {
        encoded * encoded / 3.0
    } else {
        (((encoded - C) / A).exp() + B) / 12.0
    }
}
