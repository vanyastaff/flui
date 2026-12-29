//! A scene's environment radiance as nine spherical-harmonic coefficients
//! (bands 0 to 2), from which the engine shades diffuse and rough specular
//! image-based lighting (ADR-0435 §3; Ramamoorthi and Hanrahan 2001).

use std::borrow::Cow;

use crate::paint::{Image, ImageContent, ImagePixels, Ktx2DecodeError};
use crate::styling::srgb_to_linear;
use flui_foundation::half_float;

/// The real SH basis constants of bands 0 to 2, in the order of
/// [`RadianceSh9::coefficients`].
const BASIS: [f64; 9] = [
    0.282_094_791_773_878,
    0.488_602_511_902_919,
    0.488_602_511_902_919,
    0.488_602_511_902_919,
    1.092_548_430_592_079,
    1.092_548_430_592_079,
    0.315_391_565_252_520,
    1.092_548_430_592_079,
    0.546_274_215_296_039,
];

/// The nine basis functions at a unit direction.
fn basis_at([x, y, z]: [f64; 3]) -> [f64; 9] {
    [
        BASIS[0],
        BASIS[1] * y,
        BASIS[2] * z,
        BASIS[3] * x,
        BASIS[4] * x * y,
        BASIS[5] * y * z,
        BASIS[6] * (3.0 * z * z - 1.0),
        BASIS[7] * x * z,
        BASIS[8] * (x * x - y * y),
    ]
}

/// Error returned when an image cannot be projected as an environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EnvironmentMapError {
    /// The image has no pixels, or fewer bytes than its size names.
    #[error("environment map has no RGBA8 pixels")]
    Empty,
    /// The image holds `KTX 2.0` blocks whose first level does not decode
    /// on the CPU.
    #[error("environment map: {0}")]
    Undecodable(#[from] Ktx2DecodeError),
    /// The process made every environment map it can name.
    #[error("environment map: the process ran out of ids")]
    IdExhausted,
}

/// An equirectangular image read as linear radiance, whatever its pixels are.
pub(super) struct Equirect<'a> {
    pub(super) width: usize,
    pub(super) height: usize,
    data: Cow<'a, [u8]>,
    pixels: ImagePixels,
    decode: [f64; 256],
}

impl<'a> Equirect<'a> {
    pub(super) fn try_new(image: &'a Image) -> Result<Self, EnvironmentMapError> {
        let (width, height) = (image.width() as usize, image.height() as usize);
        let texels = width
            .checked_mul(height)
            .filter(|&texels| texels > 0)
            .ok_or(EnvironmentMapError::Empty)?;
        // A `KTX 2.0` image's level decodes to RGBA8, the format `pixels` names for it.
        let data: Cow<'_, [u8]> = match image.content() {
            ImageContent::Pixels { bytes, .. } => Cow::Borrowed(bytes),
            ImageContent::Ktx2(ktx2) => Cow::Owned(ktx2.decode_level_rgba8(0)?),
        };
        let pixels = image.pixels();
        if data.len() / pixels.bytes_per_pixel() < texels {
            return Err(EnvironmentMapError::Empty);
        }
        Ok(Self {
            width,
            height,
            data,
            pixels,
            decode: srgb_decode_table(),
        })
    }

    /// The linear radiance of the pixel at `column` of `row`.
    pub(super) fn at(&self, row: usize, column: usize) -> [f64; 3] {
        let at = (row * self.width + column) * self.pixels.bytes_per_pixel();
        std::array::from_fn(|channel| match self.pixels {
            ImagePixels::Rgba8 => self.decode[usize::from(self.data[at + channel])],
            ImagePixels::Rgba16Float => {
                let offset = at + channel * 2;
                let bits = u16::from_le_bytes([self.data[offset], self.data[offset + 1]]);
                f64::from(srgb_to_linear(half_float::decode(bits)))
            }
        })
    }
}

/// Linear RGB radiance arriving from every direction, projected onto the
/// first nine real spherical harmonics.
///
/// Coefficient `i` scales basis function `i`, in the order `Y(0,0)`,
/// `Y(1,-1)` (`y`), `Y(1,0)` (`z`), `Y(1,1)` (`x`), `Y(2,-2)` (`xy`),
/// `Y(2,-1)` (`yz`), `Y(2,0)` (`3z²-1`), `Y(2,1)` (`xz`), `Y(2,2)`
/// (`x²-y²`), over world directions with `+Y` up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadianceSh9 {
    coefficients: [[f32; 3]; 9],
}

impl RadianceSh9 {
    /// Wraps nine RGB coefficients of radiance.
    #[must_use]
    pub const fn new(coefficients: [[f32; 3]; 9]) -> Self {
        Self { coefficients }
    }

    /// The radiance whose cosine-weighted irradiance over `π` blends from
    /// `ground` at a normal pointing down (`-Y`) to `sky` at one pointing up,
    /// linear in the normal's `y`: the two-colour hemisphere a scene lights
    /// with by default.
    #[must_use]
    pub fn from_hemisphere(sky: [f32; 3], ground: [f32; 3]) -> Self {
        let mut coefficients = [[0.0_f32; 3]; 9];
        for channel in 0..3 {
            let (sky, ground) = (f64::from(sky[channel]), f64::from(ground[channel]));
            // Irradiance over π is `L(0,0) Y(0,0) + 2/3 L(1,-1) Y(1,-1)`
            // (the clamped-cosine kernel's bands 0 and 1 over π).
            #[expect(
                clippy::cast_possible_truncation,
                reason = "coefficients upload as f32"
            )]
            {
                coefficients[0][channel] = (f64::midpoint(sky, ground) / BASIS[0]) as f32;
                coefficients[1][channel] = ((sky - ground) * 0.75 / BASIS[1]) as f32;
            }
        }
        Self { coefficients }
    }

    /// Projects an equirectangular image (RGBA8, or `Rgba16Float` for one wider than
    /// sRGB), read as sRGB-encoded
    /// radiance: its top row is `+Y`, its bottom row `-Y`, and its centre
    /// column looks along `-Z`, with `+X` a quarter of the width to its
    /// right. Each texel weighs by the solid angle it covers; alpha is
    /// ignored.
    ///
    /// A `KTX 2.0` image's first level is decoded for the projection and
    /// dropped after it.
    ///
    /// # Errors
    /// Returns [`EnvironmentMapError::Empty`] when the image has no pixels, and
    /// [`EnvironmentMapError::Undecodable`] for `KTX 2.0` blocks this build
    /// cannot decode.
    pub fn try_from_equirect(image: &Image) -> Result<Self, EnvironmentMapError> {
        Equirect::try_new(image).map(|equirect| Self::project(&equirect))
    }

    /// The projection of `equirect`.
    pub(super) fn project(equirect: &Equirect<'_>) -> Self {
        let mut sums = [[0.0_f64; 3]; 9];
        let d_theta = std::f64::consts::PI / equirect.height as f64;
        let d_phi = std::f64::consts::TAU / equirect.width as f64;
        for row in 0..equirect.height {
            let theta = (row as f64 + 0.5) * d_theta;
            let (sin_theta, cos_theta) = theta.sin_cos();
            let solid_angle = sin_theta * d_theta * d_phi;
            for column in 0..equirect.width {
                let phi = (column as f64 + 0.5) * d_phi - std::f64::consts::PI;
                let (sin_phi, cos_phi) = phi.sin_cos();
                let direction = [sin_theta * sin_phi, cos_theta, -sin_theta * cos_phi];
                let basis = basis_at(direction);
                for (channel, radiance) in equirect.at(row, column).into_iter().enumerate() {
                    let radiance = radiance * solid_angle;
                    for (sum, value) in sums.iter_mut().zip(basis) {
                        sum[channel] += radiance * value;
                    }
                }
            }
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "coefficients upload as f32"
        )]
        let coefficients = sums.map(|sum| sum.map(|value| value as f32));
        Self { coefficients }
    }

    /// The nine RGB coefficients, in the order the type names.
    #[must_use]
    pub const fn coefficients(&self) -> &[[f32; 3]; 9] {
        &self.coefficients
    }

    /// Whether every coefficient is finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.coefficients.iter().flatten().all(|v| v.is_finite())
    }
}

/// The linear value of each 8-bit sRGB code.
fn srgb_decode_table() -> [f64; 256] {
    std::array::from_fn(|code| {
        let encoded = code as f64 / 255.0;
        if encoded <= 0.040_45 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sky of radiance one over the upper hemisphere and black below
    /// projects onto `L(0,0) = 2π Y(0,0)`, `L(1,-1) = π Y(1,-1)` and zero
    /// for every other coefficient: the step is even in `x` and `z`, and
    /// `3z²-1` and `x²-y²` integrate to zero over each hemisphere.
    #[test]
    fn an_upper_hemisphere_projects_onto_its_analytic_coefficients() {
        let (width, height) = (256_u32, 128_u32);
        let mut pixels = vec![0_u8; (width * height * 4) as usize];
        // The upper half of the rows, which the projection maps to `+Y`.
        pixels[..(width * height * 2) as usize].fill(255);
        let sh = RadianceSh9::try_from_equirect(&Image::from_rgba8(width, height, pixels))
            .expect("the image has pixels");
        let expected = [
            std::f64::consts::TAU * BASIS[0],
            std::f64::consts::PI * BASIS[1],
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ];
        for (index, (coefficient, want)) in sh.coefficients().iter().zip(expected).enumerate() {
            for value in coefficient {
                assert!(
                    (f64::from(*value) - want).abs() < 2e-3,
                    "coefficient {index}: {value} against {want}"
                );
            }
        }
    }

    /// A column of radiance one at the image's centre faces `-Z`: its `z`
    /// coefficient is negative and its `x` coefficient zero; the column a
    /// quarter width to the right faces `+X`.
    #[test]
    fn the_centre_column_faces_negative_z_and_a_quarter_right_faces_positive_x() {
        let project = |lit_column: u32| {
            let (width, height) = (64_u32, 32_u32);
            let mut pixels = vec![0_u8; (width * height * 4) as usize];
            for row in 0..height {
                let at = ((row * width + lit_column) * 4) as usize;
                pixels[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
            RadianceSh9::try_from_equirect(&Image::from_rgba8(width, height, pixels))
                .expect("the image has pixels")
        };
        let centre = project(32);
        assert!(centre.coefficients()[2][0] < -0.05 && centre.coefficients()[3][0].abs() < 0.01);
        let right = project(48);
        assert!(right.coefficients()[3][0] > 0.05 && right.coefficients()[2][0].abs() < 0.01);
    }

    #[test]
    fn an_image_without_pixels_is_refused() {
        assert_eq!(
            RadianceSh9::try_from_equirect(&Image::from_rgba8(0, 0, Vec::new())),
            Err(EnvironmentMapError::Empty)
        );
    }

    /// A `KTX 2.0` equirect projects as its decoded first level does, and one
    /// this build cannot decode answers why.
    #[test]
    fn a_ktx2_equirect_projects_its_decoded_first_level() {
        use crate::paint::{Ktx2Format, Ktx2Image};

        let (width, height) = (8_u32, 4_u32);
        let pixels: Vec<u8> = (0..width * height * 4)
            .map(|index| u8::try_from(index % 251).expect("below 251"))
            .collect();
        let container = Ktx2Image::encode(Ktx2Format::Rgba8Unorm, width, height, &[&pixels])
            .expect("an RGBA8 level encodes");
        let ktx2 = Image::from_ktx2_bytes(&container).expect("the container parses");
        assert_eq!(
            RadianceSh9::try_from_equirect(&ktx2),
            RadianceSh9::try_from_equirect(&Image::from_rgba8(width, height, pixels)),
        );

        let bc7 = Ktx2Image::encode(Ktx2Format::Bc7RgbaUnorm, 4, 4, &[[0_u8; 16]])
            .expect("a BC7 block encodes");
        let answer = RadianceSh9::try_from_equirect(
            &Image::from_ktx2_bytes(&bc7).expect("the container parses"),
        );
        if cfg!(feature = "ktx2-software-decode") {
            assert!(answer.is_ok(), "{answer:?}");
        } else {
            assert_eq!(
                answer,
                Err(EnvironmentMapError::Undecodable(
                    Ktx2DecodeError::NoDecoder {
                        format: Ktx2Format::Bc7RgbaUnorm
                    }
                ))
            );
        }
    }
}
