//! An image's ICC profile converted into the working encoding at decode
//! (ADR-0470 §3): extended-range sRGB, stored as RGBA8 where every channel lands
//! within half a code step of `0.0..=1.0` and as `Rgba16Float` otherwise.

use std::sync::Arc;

use moxcms::{
    CicpColorPrimaries, CicpProfile, ColorProfile, DataColorSpace, Layout, MatrixCoefficients,
    ToneReprCurve, TransferCharacteristics, TransformF32Executor, TransformOptions,
};

use image::{ImageBuffer, Rgba};

use super::ImageDecodeError;
use super::image::{Image, ImagePixels};
use super::image_channels::{self, BLOCK, Linear, Planes, RGBA8_TOLERANCE, Sample};
use super::image_hdr::Cicp;
use crate::styling::linear_to_srgb;

/// The largest ICC profile a decode parses: 1 MiB. A larger one decodes as sRGB.
const MAX_COLOUR_PROFILE_BYTES: usize = 1024 * 1024;

/// How far the curves read off a conversion may land from the conversion itself, in
/// linear light: rounding alone. sRGB's darkest code step is 300 millionths of light.
const CURVES_TOLERANCE: f32 = 1.0e-5;

/// A profile's conversion into linear sRGB, the step before the working encoding.
pub(super) struct WorkingConversion {
    transform: Arc<TransformF32Executor>,
    /// The layout the transform reads: `GrayAlpha` for a grey profile, which `moxcms`
    /// converts only from grey channels, `Rgba` otherwise.
    source: Layout,
}

/// Logs that a decode met a colour profile or code points it does not convert, and
/// decodes the image as sRGB: `image_profile_refused` at `warn` on `flui.painting`.
pub(super) fn refuse_profile(reason: &dyn std::fmt::Display) {
    tracing::warn!(target: "flui.painting", %reason, "image_profile_refused");
}

/// The profile `icc` holds, or `None`, logged by [`refuse_profile`], for one over
/// [`MAX_COLOUR_PROFILE_BYTES`] or one `moxcms` cannot read.
///
/// A PNG's `iCCP` reaches here inflated by [`inflate_profile`] under the same bound;
/// a JPEG's APP2 chunks are each under 64 KiB, and the bound keeps `moxcms` from
/// parsing the profile they join into past it.
pub(super) fn parse_profile(icc: &[u8]) -> Option<ColorProfile> {
    if icc.len() > MAX_COLOUR_PROFILE_BYTES {
        refuse_profile(&format_args!(
            "the profile takes {} bytes, more than the {MAX_COLOUR_PROFILE_BYTES} a decode parses",
            icc.len()
        ));
        return None;
    }
    match ColorProfile::new_from_slice(icc) {
        Ok(profile) => Some(profile),
        Err(error) => {
            refuse_profile(&error);
            None
        }
    }
}

/// A PNG `iCCP` chunk's profile inflated, or `None`, logged by [`refuse_profile`],
/// for a chunk that is not a named zlib stream or one that inflates past
/// [`MAX_COLOUR_PROFILE_BYTES`]. The inflation stops at that bound, so a small chunk
/// that would inflate large allocates no more than twice it.
pub(super) fn inflate_profile(chunk: &[u8]) -> Option<Vec<u8>> {
    // A name of 1 to 79 Latin-1 bytes, its NUL, then the compression method 0.
    let name_end = chunk.iter().take(80).position(|&byte| byte == 0);
    let Some(stream) = name_end
        .filter(|&end| end > 0)
        .and_then(|end| match chunk.get(end + 1) {
            Some(0) => chunk.get(end + 2..),
            _ => None,
        })
    else {
        refuse_profile(&"the iCCP chunk is not a named deflate stream");
        return None;
    };
    match fdeflate::decompress_to_vec_bounded(stream, MAX_COLOUR_PROFILE_BYTES) {
        Ok(profile) => Some(profile),
        Err(fdeflate::BoundedDecompressionError::OutputTooLarge { .. }) => {
            refuse_profile(&format_args!(
                "the profile inflates past the {MAX_COLOUR_PROFILE_BYTES} bytes a decode parses"
            ));
            None
        }
        Err(fdeflate::BoundedDecompressionError::DecompressionError { inner }) => {
            refuse_profile(&format_args!("the iCCP stream does not inflate: {inner:?}"));
            None
        }
    }
}

/// The code points an ICC profile's `cicp` tag names, its matrix and range as the
/// tag states them. ICC's `cicp` tag holds an RGB profile's matrix at zero and lets
/// its range be narrow, which a decode does not expand, so a tag with another matrix
/// or a narrow range is not read as HDR (`moxcms` writes a BT.709 matrix and a
/// narrow range into its own PQ and HLG profiles, which then decode through their
/// curves).
pub(super) fn profile_cicp(profile: &ColorProfile) -> Option<Cicp> {
    profile.cicp.map(|cicp| Cicp {
        primaries: cicp.color_primaries as u8,
        transfer: cicp.transfer_characteristics as u8,
        matrix: cicp.matrix_coefficients as u8,
        full_range: cicp.full_range,
    })
}

/// The profile `cicp` names, for code points that are not PQ or HLG: `None`, logged
/// by [`refuse_profile`], for a matrix other than RGB's, a narrow range, or a
/// primaries or transfer `moxcms` has no curve or chromaticities for.
pub(super) fn cicp_profile(cicp: Cicp) -> Option<ColorProfile> {
    let refused = |what: &str| {
        refuse_profile(&format_args!(
            "the cICP {what} is not one a decode converts: {cicp:?}"
        ));
        None
    };
    if cicp.matrix != 0 || !cicp.full_range {
        return refused("matrix or range");
    }
    let (Ok(color_primaries), Ok(transfer_characteristics)) = (
        CicpColorPrimaries::try_from(cicp.primaries),
        TransferCharacteristics::try_from(cicp.transfer),
    ) else {
        return refused("code point");
    };
    let profile = ColorProfile::new_from_cicp(CicpProfile {
        color_primaries,
        transfer_characteristics,
        matrix_coefficients: MatrixCoefficients::Identity,
        full_range: true,
    });
    if profile.red_trc.is_none() {
        return refused("primaries or transfer");
    }
    Some(profile)
}

impl WorkingConversion {
    /// The conversion `profile` asks for, or `None` where the image decodes as sRGB: a
    /// profile that converts sRGB to itself within half a code step, and one `moxcms`
    /// refuses, which logs `image_profile_refused` at `warn` on `flui.painting`.
    pub(super) fn of(profile: &ColorProfile) -> Option<Self> {
        let refused = refuse_profile;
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
        self.transform(&probe, &mut converted)?;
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

    /// Writes the linear RGBA of straight RGBA `pixels`.
    fn transform(&self, pixels: &[f32], linear: &mut [f32]) -> Result<(), moxcms::CmsError> {
        self.transform
            .transform(&self.source_channels(pixels), linear)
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
    /// decode holds the source, then one of the two copies.
    pub(super) fn convert(
        &self,
        source: &SourcePixels,
        limit: u64,
    ) -> Result<Image, ImageDecodeError> {
        match source {
            SourcePixels::Rgba8(pixels) => self.convert_samples(pixels, limit),
            SourcePixels::Rgba16(pixels) => self.convert_samples(pixels, limit),
        }
    }

    fn convert_samples<S>(
        &self,
        source: &ImageBuffer<Rgba<S>, Vec<S>>,
        limit: u64,
    ) -> Result<Image, ImageDecodeError>
    where
        S: Sample,
        Rgba<S>: image::Pixel<Subpixel = S>,
    {
        let malformed =
            |error: &dyn std::fmt::Display| ImageDecodeError::Malformed(error.to_string());
        let (width, height) = source.dimensions();
        let pixels = source.as_raw().as_chunks::<4>().0;
        let curves = self
            .curves::<S>(pixels.len())
            .map_err(|error| malformed(&error))?;
        let mut encoded = [[0.0; 4]; BLOCK];
        let mut linear = [[0.0; 4]; BLOCK];
        let mut read = |block: &[[S; 4]], planes: &mut Planes| -> Result<(), moxcms::CmsError> {
            if let Some(curves) = &curves {
                curves.read(block, planes);
                return Ok(());
            }
            for (encoded, pixel) in encoded.iter_mut().zip(block) {
                *encoded = pixel.map(Sample::unit);
            }
            let linear = &mut linear[..block.len()];
            self.transform(
                encoded[..block.len()].as_flattened(),
                linear.as_flattened_mut(),
            )?;
            for (channel, plane) in planes.iter_mut().enumerate() {
                for (light, pixel) in plane.iter_mut().zip(&*linear) {
                    *light = pixel[channel];
                }
            }
            Ok(())
        };

        if let Some(rgba8) =
            image_channels::to_rgba8(pixels, &mut read).map_err(|error| malformed(&error))?
        {
            return Image::try_from_rgba8(width, height, rgba8).map_err(|error| malformed(&error));
        }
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
        let data =
            image_channels::to_rgba16_float(pixels, read).map_err(|error| malformed(&error))?;
        Image::try_from_pixels(width, height, data, ImagePixels::Rgba16Float)
            .map_err(|error| malformed(&error))
    }

    /// This conversion as curves and a matrix over the codes of `S`, or `None` where an
    /// image of `pixels` pixels costs less without them, and for a profile whose channels
    /// act on each other before they are mixed (a table over all three).
    fn curves<S: Sample>(&self, pixels: usize) -> Result<Option<Linear>, moxcms::CmsError> {
        // The curves take a ramp of every code for each channel.
        if pixels < 3 * S::CODES {
            return Ok(None);
        }
        let curves = Linear::of_ramps::<S, _>(|encoded, linear| self.transform(encoded, linear))?;
        // Colours that fill sRGB's cube, not its edges alone.
        const SIDE: usize = 6;
        let colours: Vec<[S; 4]> = (0..SIDE * SIDE * SIDE)
            .map(|at| {
                [at, at / SIDE, at / (SIDE * SIDE), SIDE - 1]
                    .map(|level| S::from_code(level % SIDE * (S::CODES - 1) / (SIDE - 1)))
            })
            .collect();
        let encoded: Vec<[f32; 4]> = colours
            .iter()
            .map(|pixel| pixel.map(Sample::unit))
            .collect();
        let mut linear = vec![[0.0; 4]; colours.len()];
        self.transform(encoded.as_flattened(), linear.as_flattened_mut())?;
        Ok(curves
            .agrees(&colours, &linear, CURVES_TOLERANCE)
            .then_some(curves))
    }
}

/// A decoded image's straight RGBA pixels in its own encoding, before conversion.
pub(super) enum SourcePixels {
    Rgba8(image::RgbaImage),
    Rgba16(ImageBuffer<Rgba<u16>, Vec<u16>>),
}

impl SourcePixels {
    pub(super) fn size(&self) -> (u32, u32) {
        match self {
            Self::Rgba8(pixels) => pixels.dimensions(),
            Self::Rgba16(pixels) => pixels.dimensions(),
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
