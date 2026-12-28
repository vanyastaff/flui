//! Resample filter descriptors and geometry helpers shared by recording,
//! lowering, and filter replay (ADR-0437, ADR-0458 §3 M9).

use flui_foundation::geometry::Rect;
use flui_painting::paint::{ImageSampling, ImageTransform};

pub(crate) use super::homography::Homography;
use crate::error::GeometryError;

/// How a resample reads between texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResampleFilter {
    /// The texel the sample point falls in.
    Nearest,
    /// Bilinear interpolation between the four texels around it.
    Linear,
    /// Bilinear interpolation where the map enlarges the source, and the mean of what the output
    /// pixel covers where it shrinks it.
    Mean,
    /// Separable 4x4 Mitchell-Netravali bicubic interpolation.
    Cubic(flui_painting::paint::CubicResampler),
}

impl ResampleFilter {
    /// The filter `sampling` asks for, if it has one.
    pub(crate) fn from_sampling(sampling: ImageSampling) -> Option<Self> {
        match sampling {
            ImageSampling::Nearest => Some(Self::Nearest),
            ImageSampling::Linear => Some(Self::Linear),
            ImageSampling::Cubic(cubic) => Some(Self::Cubic(cubic)),
            _ => None,
        }
    }

    /// How far past a sample point the texels it reads reach, as
    /// [`ImageSampling::reach`] gives it.
    pub(crate) fn reach(self) -> f64 {
        match self {
            Self::Nearest => ImageSampling::Nearest.reach(),
            Self::Linear | Self::Mean => ImageSampling::Linear.reach(),
            Self::Cubic(cubic) => ImageSampling::Cubic(cubic).reach(),
        }
    }

    /// How far past an output pixel the points it shows may lie, in output pixels: the grid of a
    /// [`Mean`](Self::Mean) is a pixel wide each way and turned, so its corners stand out of the
    /// pixel by less than a quarter of one.
    pub(crate) fn spill(self) -> f64 {
        match self {
            Self::Mean => 0.25,
            Self::Nearest | Self::Linear | Self::Cubic(_) => 0.0,
        }
    }

    /// The texels one sample reads.
    fn taps(self) -> usize {
        match self {
            Self::Nearest => 1,
            Self::Linear | Self::Mean => 4,
            Self::Cubic(_) => 16,
        }
    }

    /// The samples a pixel takes whose neighbours show points `steps` input texels away, along the
    /// direction the map shrinks the most and across it (`mean_over_pixel` in `resample.wgsl`).
    pub(crate) fn samples(self, steps: [f64; 2]) -> usize {
        match self {
            Self::Mean => steps
                .map(|texels| (texels - 0.25).ceil().clamp(1.0, 16.0) as usize)
                .iter()
                .product(),
            Self::Nearest | Self::Linear | Self::Cubic(_) => 1,
        }
    }

    /// The texels `samples` samples read.
    pub(crate) fn fetches(self, samples: usize) -> Option<usize> {
        samples.checked_mul(self.taps())
    }

    pub(crate) fn filter_mode(self) -> wgpu::FilterMode {
        match self {
            Self::Nearest => wgpu::FilterMode::Nearest,
            Self::Linear | Self::Mean | Self::Cubic(_) => wgpu::FilterMode::Linear,
        }
    }
}

/// `transform`, given in the space the 4x4 column-major `matrix` maps to
/// device pixels, as a map from a device output pixel to the device pixel
/// it shows: `matrix · transform^-1 · matrix^-1`.
pub(crate) fn device_map(
    transform: &ImageTransform,
    matrix: &[f64; 16],
) -> Result<glam::DAffine2, GeometryError> {
    let device = glam::DAffine2::from_cols_array(&[
        matrix[0], matrix[1], matrix[4], matrix[5], matrix[12], matrix[13],
    ]);
    let shown_to_source = glam::DAffine2::from_cols_array(&transform.inverse_coefficients());
    let map = device * shown_to_source * device.inverse();
    let determinant = map.matrix2.determinant();
    if !map.to_cols_array().iter().all(|value| value.is_finite()) || !determinant.is_normal() {
        return Err(GeometryError::NonFinite {
            context: "image transform",
        });
    }
    Ok(map)
}

/// The bounding box of `rect` mapped through `map`.
pub(crate) fn mapped_bounds(map: glam::DAffine2, rect: Rect<f64>) -> Rect<f64> {
    let corners = [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]
    .map(|(x, y)| map.transform_point2(glam::DVec2::new(x, y)));
    let low = corners
        .iter()
        .fold(glam::DVec2::INFINITY, |low, &corner| low.min(corner));
    let high = corners
        .iter()
        .fold(glam::DVec2::NEG_INFINITY, |high, &corner| high.max(corner));
    Rect::from_ltrb(low.x, low.y, high.x, high.y)
}
