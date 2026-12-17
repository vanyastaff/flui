//! An image's ICC profile converted into the working encoding at decode
//! (ADR-0470 §3): extended-range sRGB, stored as RGBA8 where every channel lands
//! within half a code step of `0.0..=1.0` and as `Rgba16Float` otherwise.

use std::sync::Arc;

use moxcms::{
    ColorProfile, DataColorSpace, Layout, ToneReprCurve, TransformF32Executor, TransformOptions,
};

use super::ImageDecodeError;
use super::half_float;
use super::image::{Image, ImagePixels};
use crate::styling::linear_to_srgb;

/// The largest ICC profile a decode parses: 1 MiB. A larger one decodes as sRGB.
const MAX_COLOUR_PROFILE_BYTES: usize = 1024 * 1024;

/// How far past `0.0..=1.0` a converted channel may land and still store as RGBA8,
/// clipped: half a code step.
const RGBA8_TOLERANCE: f32 = 1.0 / 510.0;

/// A profile's conversion into linear sRGB, the step before the working encoding.
pub(super) struct WorkingConversion {
    transform: Arc<TransformF32Executor>,
    /// The layout the transform reads: `GrayAlpha` for a grey profile, which `moxcms`
    /// converts only from grey channels, `Rgba` otherwise.
    source: Layout,
}

impl WorkingConversion {
    /// The conversion `icc` asks for, or `None` where the image decodes as sRGB: no
    /// profile, a profile that converts sRGB to itself within half a code step, and a
    /// profile refused for its size or by `moxcms`, which logs `image_profile_refused`
    /// at `warn` on `flui.painting`.
    pub(super) fn of(icc: Option<Vec<u8>>) -> Option<Self> {
        let icc = icc?;
        let refused = |reason: &dyn std::fmt::Display| {
            tracing::warn!(target: "flui.painting", %reason, "image_profile_refused");
        };
        // `png` has already inflated the profile by now; the bound keeps `moxcms`
        // from parsing it (docs/gaps.md, "Images decode on the UI thread").
        if icc.len() > MAX_COLOUR_PROFILE_BYTES {
            refused(&format_args!(
                "the profile takes {} bytes, more than the {MAX_COLOUR_PROFILE_BYTES} a decode parses",
                icc.len()
            ));
            return None;
        }
        let profile = match ColorProfile::new_from_slice(&icc) {
            Ok(profile) => profile,
            Err(error) => {
                refused(&error);
                return None;
            }
        };
        let options = TransformOptions {
            allow_extended_range_rgb_xyz: true,
            ..TransformOptions::default()
        };
        // A grey image decodes with equal colour channels, so its grey is the red.
        let source = if profile.color_space == DataColorSpace::Gray {
            Layout::GrayAlpha
        } else {
            Layout::Rgba
        };
        let transform = match profile.create_transform_f32(
            source,
            &linear_srgb_profile(),
            Layout::Rgba,
            options,
        ) {
            Ok(transform) => transform,
            Err(error) => {
                refused(&error);
                return None;
            }
        };
        let conversion = Self { transform, source };
        match conversion.is_identity() {
            Ok(true) => None,
            Ok(false) => Some(conversion),
            Err(error) => {
                refused(&error);
                None
            }
        }
    }

    /// Whether this conversion takes every sRGB primary ramp, grey ramp and secondary
    /// to itself within half a code step: an sRGB profile, whatever its bytes.
    fn is_identity(&self) -> Result<bool, moxcms::CmsError> {
        let mut probe = Vec::new();
        for step in 0_u8..=16 {
            let level = f32::from(step) / 16.0;
            for rgb in [
                [level, 0.0, 0.0],
                [0.0, level, 0.0],
                [0.0, 0.0, level],
                [level, level, level],
                [level, level, 0.0],
                [0.0, level, level],
                [level, 0.0, level],
            ] {
                probe.extend_from_slice(&rgb);
                probe.push(1.0);
            }
        }
        let mut converted = vec![0.0; probe.len()];
        self.transform
            .transform(&self.source_channels(&probe), &mut converted)?;
        Ok(probe
            .as_chunks::<4>()
            .0
            .iter()
            .zip(converted.as_chunks::<4>().0)
            .all(|(source, linear)| {
                // A grey profile reads the red as the grey and writes it to every channel.
                let expected = if self.source == Layout::GrayAlpha {
                    [source[0]; 3]
                } else {
                    [source[0], source[1], source[2]]
                };
                expected.iter().zip(&linear[..3]).all(|(&source, &linear)| {
                    (linear_to_srgb(linear) - source).abs() <= RGBA8_TOLERANCE
                })
            }))
    }

    /// RGBA `pixels` in the layout the transform reads: grey and alpha pairs for a grey
    /// profile, the pixels as they are otherwise.
    fn source_channels<'a>(&self, pixels: &'a [f32]) -> std::borrow::Cow<'a, [f32]> {
        if self.source == Layout::GrayAlpha {
            std::borrow::Cow::Owned(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[grey, _, _, alpha]| [grey, alpha])
                    .collect::<Vec<f32>>(),
            )
        } else {
            std::borrow::Cow::Borrowed(pixels)
        }
    }

    /// `source` converted into the working encoding: RGBA8 where every channel lands
    /// within half a code step of `0.0..=1.0`, clipped there, else `Rgba16Float`, which
    /// is refused when it would take more than `limit` bytes.
    ///
    /// The RGBA8 copy is written first and dropped at the first channel outside it, so a
    /// decode holds the source, then one of the two copies, and one row of each step.
    pub(super) fn convert(
        &self,
        source: &SourcePixels,
        limit: u64,
    ) -> Result<Image, ImageDecodeError> {
        let malformed =
            |error: &dyn std::fmt::Display| ImageDecodeError::Malformed(error.to_string());
        let (width, height) = source.size();
        let row_channels = width as usize * 4;
        let mut row = vec![0.0_f32; row_channels];
        let mut encoded = vec![0.0_f32; row_channels];
        let mut convert_row = |y: u32, encoded: &mut [f32]| -> Result<(), ImageDecodeError> {
            source.read_row(y, &mut row);
            self.transform
                .transform(&self.source_channels(&row), encoded)
                .map_err(|error| malformed(&error))?;
            for pixel in encoded.as_chunks_mut::<4>().0 {
                for channel in &mut pixel[..3] {
                    let value = linear_to_srgb(*channel);
                    // A conversion that leaves a number publishes no NaN.
                    *channel = if value.is_nan() { 0.0 } else { value };
                }
            }
            Ok(())
        };

        let mut rgba8 = Vec::with_capacity(row_channels * height as usize);
        let mut wide = false;
        'rows: for y in 0..height {
            convert_row(y, &mut encoded)?;
            for pixel in encoded.as_chunks::<4>().0 {
                if pixel[..3]
                    .iter()
                    .any(|&channel| !(-RGBA8_TOLERANCE..=1.0 + RGBA8_TOLERANCE).contains(&channel))
                {
                    wide = true;
                    break 'rows;
                }
                rgba8.extend(pixel.iter().map(|&channel| unit_byte(channel)));
            }
        }
        if !wide {
            return Image::try_from_rgba8(width, height, rgba8).map_err(|error| malformed(&error));
        }
        drop(rgba8);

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
        let mut data = Vec::with_capacity(row_channels * 2 * height as usize);
        for y in 0..height {
            convert_row(y, &mut encoded)?;
            for &channel in &encoded {
                data.extend_from_slice(&half_float::encode(channel).to_le_bytes());
            }
        }
        Image::try_from_pixels(width, height, data, ImagePixels::Rgba16Float)
            .map_err(|error| malformed(&error))
    }
}

/// A decoded image's straight RGBA pixels in its own encoding, before conversion.
pub(super) enum SourcePixels {
    Rgba8(image::RgbaImage),
    Rgba16(image::ImageBuffer<image::Rgba<u16>, Vec<u16>>),
}

impl SourcePixels {
    fn size(&self) -> (u32, u32) {
        match self {
            Self::Rgba8(pixels) => pixels.dimensions(),
            Self::Rgba16(pixels) => pixels.dimensions(),
        }
    }

    /// Row `y` as channels in `0.0..=1.0`.
    fn read_row(&self, y: u32, row: &mut [f32]) {
        match self {
            Self::Rgba8(pixels) => {
                let width = pixels.width() as usize * 4;
                let start = y as usize * width;
                for (channel, &byte) in row.iter_mut().zip(&pixels.as_raw()[start..start + width]) {
                    *channel = f32::from(byte) / 255.0;
                }
            }
            Self::Rgba16(pixels) => {
                let width = pixels.width() as usize * 4;
                let start = y as usize * width;
                for (channel, &word) in row.iter_mut().zip(&pixels.as_raw()[start..start + width]) {
                    *channel = f32::from(word) / 65_535.0;
                }
            }
        }
    }
}

/// sRGB's primaries and white with a linear transfer: the conversion's destination,
/// encoded by [`linear_to_srgb`], which keeps a negative channel's sign where the
/// profile's own sRGB curve would continue its linear segment below zero.
fn linear_srgb_profile() -> ColorProfile {
    let mut profile = ColorProfile::new_srgb();
    let linear = ToneReprCurve::Lut(Vec::new());
    profile.red_trc = Some(linear.clone());
    profile.green_trc = Some(linear.clone());
    profile.blue_trc = Some(linear);
    // A CICP tag would name sRGB's transfer, which the conversion would take over the
    // linear curves.
    profile.cicp = None;
    profile
}

/// A channel clipped to `0.0..=1.0` and rounded to a byte.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a channel clipped to 0..=1 rounds into 0..=255"
)]
fn unit_byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}
