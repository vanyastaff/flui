//! Visual effects types for painting.
//!
//! This module provides types for blur effects and color filters,
//! similar to CSS filter and backdrop-filter properties.

use std::{num::NonZeroU64, sync::Arc};

use flui_foundation::AtomicIdMint;

static COLOR_LUT_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// Error returned when constructing an invalid [`ColorLut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidColorLut {
    /// 3D LUT cube dimension must lie within `2..=64`.
    #[error("3D color LUT dimension ({dimension}) must be in 2..=64")]
    DimensionOutOfRange {
        /// Supplied cube edge length.
        dimension: u8,
    },
    /// Supplied RGBA8 byte length does not match `dimension^3 * 4`.
    #[error("3D color LUT byte length ({provided}) does not match expected {expected} bytes")]
    ByteLengthMismatch {
        /// Expected `dimension^3 * 4` byte count.
        expected: usize,
        /// Supplied byte count.
        provided: usize,
    },
    /// LUT identity space exhausted.
    #[error("color LUT identity space exhausted")]
    IdExhausted,
}

/// Backing storage of a [`ColorLut`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "closed 1D/3D LUT representation matched exhaustively by flui-engine"
)]
pub enum ColorLutKind {
    /// 1D per-channel RGBA8 transfer curve (`256` entries x 4 bytes = `1024` bytes).
    Lut1d(Arc<[u8; 1024]>),
    /// 3D trilinear RGBA8 color cube (`dimension^3 * 4` bytes, R fastest, then G, then B).
    Lut3d {
        /// Cube edge size (`2..=64`, typically `16`, `32`, or `64`).
        dimension: u8,
        /// Tightly packed RGBA8 texels (`dimension^3 * 4` bytes).
        texels: Arc<[u8]>,
    },
}

/// Immutable 1D or 3D RGBA8 color lookup table for [`ImageFilter::ColorLut`].
#[derive(Clone)]
pub struct ColorLut {
    id: NonZeroU64,
    kind: ColorLutKind,
    modifies_transparent: bool,
}

impl std::fmt::Debug for ColorLut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.kind {
            ColorLutKind::Lut1d(_) => f
                .debug_struct("ColorLut")
                .field("dimension", &0_u8)
                .field("modifies_transparent", &self.modifies_transparent)
                .finish_non_exhaustive(),
            ColorLutKind::Lut3d { dimension, texels } => f
                .debug_struct("ColorLut")
                .field("dimension", dimension)
                .field("bytes", &texels.len())
                .field("modifies_transparent", &self.modifies_transparent)
                .finish_non_exhaustive(),
        }
    }
}

impl PartialEq for ColorLut {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id || self.kind == other.kind
    }
}

impl Eq for ColorLut {}

#[cfg(feature = "serde")]
impl serde::Serialize for ColorLut {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("ColorLut", 2)?;
        match &self.kind {
            ColorLutKind::Lut1d(bytes) => {
                state.serialize_field("dimension", &0_u8)?;
                state.serialize_field("texels", bytes.as_slice())?;
            }
            ColorLutKind::Lut3d { dimension, texels } => {
                state.serialize_field("dimension", dimension)?;
                state.serialize_field("texels", texels.as_ref())?;
            }
        }
        state.end()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ColorLut {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Repr {
            dimension: u8,
            texels: Vec<u8>,
        }
        let repr = Repr::deserialize(deserializer)?;
        if repr.dimension == 0 {
            let array: [u8; 1024] = repr.texels.try_into().map_err(|v: Vec<u8>| {
                serde::de::Error::custom(format!("1D LUT requires 1024 bytes, got {}", v.len()))
            })?;
            Self::try_from_1d_rgba8(array).map_err(serde::de::Error::custom)
        } else {
            Self::try_from_3d_rgba8(repr.dimension, repr.texels).map_err(serde::de::Error::custom)
        }
    }
}

impl ColorLut {
    /// Construct a 1D 256-entry per-channel RGBA8 lookup table.
    ///
    /// # Errors
    /// Returns [`InvalidColorLut::IdExhausted`] only if the 64-bit mint is exhausted.
    pub fn try_from_1d_rgba8(rgba: [u8; 1024]) -> Result<Self, InvalidColorLut> {
        let id = COLOR_LUT_MINT
            .next()
            .map_err(|_| InvalidColorLut::IdExhausted)?;
        let modifies_transparent = rgba[3] > 0;
        Ok(Self {
            id,
            kind: ColorLutKind::Lut1d(Arc::new(rgba)),
            modifies_transparent,
        })
    }

    /// Construct a 3D `dimension x dimension x dimension` RGBA8 lookup cube (`2..=64`).
    ///
    /// Texel `(r, g, b)` sits at byte offset `((b * dim + g) * dim + r) * 4`.
    /// Alpha of input pixels is preserved; the cube's RGB maps unpremultiplied `(R, G, B)`.
    ///
    /// # Errors
    /// Returns [`InvalidColorLut`] when `dimension` is outside `2..=64` or `rgba.len()`
    /// differs from `dimension^3 * 4`.
    pub fn try_from_3d_rgba8(dimension: u8, rgba: Vec<u8>) -> Result<Self, InvalidColorLut> {
        if !(2..=64).contains(&dimension) {
            return Err(InvalidColorLut::DimensionOutOfRange { dimension });
        }
        let dim = dimension as usize;
        let expected = dim * dim * dim * 4;
        if rgba.len() != expected {
            return Err(InvalidColorLut::ByteLengthMismatch {
                expected,
                provided: rgba.len(),
            });
        }
        let id = COLOR_LUT_MINT
            .next()
            .map_err(|_| InvalidColorLut::IdExhausted)?;
        Ok(Self {
            id,
            kind: ColorLutKind::Lut3d {
                dimension,
                texels: Arc::from(rgba),
            },
            modifies_transparent: false,
        })
    }

    /// Unique process-wide identity for GPU texture caching.
    #[inline]
    #[must_use]
    pub fn id(&self) -> NonZeroU64 {
        self.id
    }

    /// Borrow the LUT payload.
    #[inline]
    #[must_use]
    pub fn kind(&self) -> &ColorLutKind {
        &self.kind
    }

    /// Whether transparent black (`rgba = 0`) maps to non-zero alpha.
    #[inline]
    #[must_use]
    pub fn modifies_transparent_black(&self) -> bool {
        self.modifies_transparent
    }
}

/// Color adjustment types for image and content manipulation.
///
/// Similar to CSS filter functions and SVG color matrix filters.
/// These are high-level color adjustments (brightness, contrast, etc.)
/// as opposed to [`crate::paint::ColorFilter`] which is a low-level
/// Skia-style color filter with blend modes.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum ColorAdjustment {
    /// Adjust brightness (-1.0 to 1.0, 0.0 = no change)
    Brightness(f32),

    /// Adjust contrast (0.0 to 2.0, 1.0 = no change)
    Contrast(f32),

    /// Adjust saturation (0.0 to 2.0, 1.0 = no change, 0.0 = grayscale)
    Saturation(f32),

    /// Rotate hue (0.0 to 360.0 degrees)
    HueRotate(f32),

    /// Convert to grayscale (0.0 = no effect, 1.0 = full grayscale)
    Grayscale(f32),

    /// Apply sepia tone (0.0 = no effect, 1.0 = full sepia)
    Sepia(f32),

    /// Invert colors (0.0 = no effect, 1.0 = full inversion)
    Invert(f32),

    /// Adjust opacity (0.0 = transparent, 1.0 = opaque)
    Opacity(f32),

    /// Custom 5×4 color matrix transformation
    Matrix(ColorMatrix),
}

/// A 5×4 color transformation matrix.
///
/// Similar to SVG feColorMatrix. The matrix is applied as:
/// ```text
/// | R' |   | r0 r1 r2 r3 r4 |   | R |
/// | G' | = | g0 g1 g2 g3 g4 | × | G |
/// | B' |   | b0 b1 b2 b3 b4 |   | B |
/// | A' |   | a0 a1 a2 a3 a4 |   | A |
///                                 | 1 |
/// ```
///
/// # Examples
///
/// ```rust,ignore
/// use flui_painting::paint::ColorMatrix;
///
/// // Identity matrix (no change)
/// let identity = ColorMatrix::identity();
///
/// // Grayscale
/// let grayscale = ColorMatrix::grayscale();
///
/// // Custom matrix
/// let custom = ColorMatrix::new([
///     1.0, 0.0, 0.0, 0.0, 0.0,  // R
///     0.0, 1.0, 0.0, 0.0, 0.0,  // G
///     0.0, 0.0, 1.0, 0.0, 0.0,  // B
///     0.0, 0.0, 0.0, 1.0, 0.0,  // A
/// ]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ColorMatrix {
    /// Matrix values in row-major order: [r0-r4, g0-g4, b0-b4, a0-a4]
    pub values: [f32; 20],
}

impl ColorMatrix {
    /// Create a new color matrix from values.
    #[inline]
    #[must_use]
    pub const fn new(values: [f32; 20]) -> Self {
        Self { values }
    }

    /// Whether the matrix turns a transparent black pixel into a visible one:
    /// it maps `(0, 0, 0, 0)` to its offset column, whose alpha is visible
    /// when positive. The colour offsets alone are not, since a pixel of
    /// zero alpha stays invisible whatever its colour.
    ///
    /// The one answer [`ColorFilter::modifies_transparent_black`] and
    /// [`ImageFilter::modifies_transparent_black`] give for a matrix.
    ///
    /// [`ColorFilter::modifies_transparent_black`]: crate::paint::ColorFilter::modifies_transparent_black
    #[inline]
    #[must_use]
    pub fn modifies_transparent_black(&self) -> bool {
        self.values[19] > 0.0
    }

    /// Create an identity matrix (no transformation).
    #[inline]
    #[must_use]
    pub fn identity() -> Self {
        Self::new([
            1.0, 0.0, 0.0, 0.0, 0.0, // R
            0.0, 1.0, 0.0, 0.0, 0.0, // G
            0.0, 0.0, 1.0, 0.0, 0.0, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a grayscale matrix.
    ///
    /// Uses luminance weights: R=0.2126, G=0.7152, B=0.0722
    #[inline]
    #[must_use]
    pub fn grayscale() -> Self {
        let r = 0.2126;
        let g = 0.7152;
        let b = 0.0722;

        Self::new([
            r, g, b, 0.0, 0.0, // R
            r, g, b, 0.0, 0.0, // G
            r, g, b, 0.0, 0.0, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a sepia matrix.
    #[inline]
    #[must_use]
    pub fn sepia() -> Self {
        Self::new([
            0.393, 0.769, 0.189, 0.0, 0.0, // R
            0.349, 0.686, 0.168, 0.0, 0.0, // G
            0.272, 0.534, 0.131, 0.0, 0.0, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a brightness adjustment matrix.
    ///
    /// # Arguments
    ///
    /// * `amount` - Brightness adjustment (-1.0 to 1.0, 0.0 = no change)
    #[inline]
    #[must_use]
    pub fn brightness(amount: f32) -> Self {
        Self::new([
            1.0, 0.0, 0.0, 0.0, amount, // R
            0.0, 1.0, 0.0, 0.0, amount, // G
            0.0, 0.0, 1.0, 0.0, amount, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a contrast adjustment matrix.
    ///
    /// # Arguments
    ///
    /// * `amount` - Contrast multiplier (0.0 to 2.0, 1.0 = no change)
    #[inline]
    #[must_use]
    pub fn contrast(amount: f32) -> Self {
        let offset = 0.5 * (1.0 - amount);

        Self::new([
            amount, 0.0, 0.0, 0.0, offset, // R
            0.0, amount, 0.0, 0.0, offset, // G
            0.0, 0.0, amount, 0.0, offset, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a saturation adjustment matrix.
    ///
    /// # Arguments
    ///
    /// * `amount` - Saturation multiplier (0.0 to 2.0, 1.0 = no change, 0.0 =
    ///   grayscale)
    #[inline]
    #[must_use]
    pub fn saturation(amount: f32) -> Self {
        let r = 0.2126 * (1.0 - amount);
        let g = 0.7152 * (1.0 - amount);
        let b = 0.0722 * (1.0 - amount);

        Self::new([
            r + amount,
            g,
            b,
            0.0,
            0.0, // R
            r,
            g + amount,
            b,
            0.0,
            0.0, // G
            r,
            g,
            b + amount,
            0.0,
            0.0, // B
            0.0,
            0.0,
            0.0,
            1.0,
            0.0, // A
        ])
    }

    /// Create a hue rotation matrix.
    ///
    /// # Arguments
    ///
    /// * `degrees` - Hue rotation in degrees (0.0 to 360.0)
    #[inline]
    #[must_use]
    pub fn hue_rotate(degrees: f32) -> Self {
        let radians = degrees * std::f32::consts::PI / 180.0;
        let cos = radians.cos();
        let sin = radians.sin();

        // Hue rotation matrix using standard RGB rotation
        let r_weight = 0.2126;
        let g_weight = 0.7152;
        let b_weight = 0.0722;

        Self::new([
            r_weight + cos * (1.0 - r_weight) + sin * (-r_weight),
            g_weight + cos * (-g_weight) + sin * (-g_weight),
            b_weight + cos * (-b_weight) + sin * (1.0 - b_weight),
            0.0,
            0.0,
            r_weight + cos * (-r_weight) + sin * 0.143,
            g_weight + cos * (1.0 - g_weight) + sin * 0.140,
            b_weight + cos * (-b_weight) + sin * -0.283,
            0.0,
            0.0,
            r_weight + cos * (-r_weight) + sin * (-(1.0 - r_weight)),
            g_weight + cos * (-g_weight) + sin * g_weight,
            b_weight + cos * (1.0 - b_weight) + sin * b_weight,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
        ])
    }

    /// Create an inversion matrix.
    #[inline]
    #[must_use]
    pub fn invert() -> Self {
        Self::new([
            -1.0, 0.0, 0.0, 0.0, 1.0, // R
            0.0, -1.0, 0.0, 0.0, 1.0, // G
            0.0, 0.0, -1.0, 0.0, 1.0, // B
            0.0, 0.0, 0.0, 1.0, 0.0, // A
        ])
    }

    /// Create a matrix that scales only the alpha channel by `opacity`.
    ///
    /// RGB rows are identity; alpha row is `[0, 0, 0, opacity, 0]`.
    /// Used to lower a layer's group opacity via the color-matrix GPU pass
    /// without touching hue or saturation.
    #[inline]
    #[must_use]
    pub fn opacity(opacity: f32) -> Self {
        Self::new([
            1.0, 0.0, 0.0, 0.0, 0.0, // R
            0.0, 1.0, 0.0, 0.0, 0.0, // G
            0.0, 0.0, 1.0, 0.0, 0.0, // B
            0.0, 0.0, 0.0, opacity, 0.0, // A
        ])
    }

    /// Linearly interpolate between the identity matrix and `other` by `t ∈ [0, 1]`.
    ///
    /// `t = 0` → identity; `t = 1` → `other`.  Values are not clamped;
    /// callers supplying a `t` outside `[0, 1]` get extrapolation.
    ///
    /// Used by `ColorAdjustment::to_color_matrix` for the strength-parameterised
    /// Grayscale/Sepia/Invert variants.
    #[inline]
    #[must_use]
    pub fn lerp_from_identity(other: &ColorMatrix, t: f32) -> Self {
        let identity = ColorMatrix::identity();
        let mut values = [0.0_f32; 20];
        for (i, v) in values.iter_mut().enumerate() {
            *v = identity.values[i] + (other.values[i] - identity.values[i]) * t;
        }
        Self::new(values)
    }

    /// Apply this color matrix to a color.
    ///
    /// # Arguments
    ///
    /// * `color` - Input color as [r, g, b, a] where each component is 0.0-1.0
    ///
    /// # Returns
    ///
    /// Transformed color as [r, g, b, a]
    #[inline]
    #[must_use]
    pub fn apply(&self, color: [f32; 4]) -> [f32; 4] {
        // Every finite f32 product and four-term sum fits in f64. Narrow only
        // after saturation, so intermediate overflow cannot erase cancellation.
        std::array::from_fn(|row| {
            let weights = &self.values[row * 5..row * 5 + 5];
            let transformed = weights[..4]
                .iter()
                .zip(color)
                .fold(0.0_f64, |sum, (weight, channel)| {
                    sum + f64::from(*weight) * f64::from(channel)
                });
            (transformed + f64::from(weights[4])).clamp(0.0, 1.0) as f32
        })
    }

    /// Multiply this matrix with another matrix.
    ///
    /// This allows composing multiple color transformations.
    #[inline]
    #[must_use]
    pub fn multiply(&self, other: &ColorMatrix) -> Self {
        let mut result = [0.0; 20];

        for row in 0..4 {
            for col in 0..5 {
                let mut sum = 0.0;
                for i in 0..4 {
                    sum += self.values[row * 5 + i] * other.values[i * 5 + col];
                }
                if col == 4 {
                    sum += self.values[row * 5 + 4];
                }
                result[row * 5 + col] = sum;
            }
        }

        Self::new(result)
    }
}

impl Default for ColorMatrix {
    #[inline]
    fn default() -> Self {
        Self::identity()
    }
}

impl ColorAdjustment {
    /// Convert this high-level color adjustment to an equivalent [`ColorMatrix`].
    ///
    /// The returned matrix is applied to straight (un-premultiplied) RGBA in `[0, 1]`,
    /// identical to the GPU color-matrix pass.  CPU callers can use
    /// [`ColorMatrix::apply`] as the oracle for verifying GPU output.
    ///
    /// ## Variant mapping
    ///
    /// | Variant | Matrix constructor |
    /// |---------|-------------------|
    /// | `Brightness(a)` | `ColorMatrix::brightness(a)` |
    /// | `Contrast(a)` | `ColorMatrix::contrast(a)` |
    /// | `Saturation(a)` | `ColorMatrix::saturation(a)` |
    /// | `HueRotate(deg)` | `ColorMatrix::hue_rotate(deg)` |
    /// | `Grayscale(t)` | `lerp_from_identity(grayscale, t)` |
    /// | `Sepia(t)` | `lerp_from_identity(sepia, t)` |
    /// | `Invert(t)` | `lerp_from_identity(invert, t)` |
    /// | `Opacity(o)` | `ColorMatrix::opacity(o)` |
    /// | `Matrix(m)` | `m` verbatim |
    #[must_use]
    pub fn to_color_matrix(&self) -> ColorMatrix {
        match self {
            ColorAdjustment::Brightness(amount) => ColorMatrix::brightness(*amount),
            ColorAdjustment::Contrast(amount) => ColorMatrix::contrast(*amount),
            ColorAdjustment::Saturation(amount) => ColorMatrix::saturation(*amount),
            ColorAdjustment::HueRotate(degrees) => ColorMatrix::hue_rotate(*degrees),
            ColorAdjustment::Grayscale(t) => {
                ColorMatrix::lerp_from_identity(&ColorMatrix::grayscale(), *t)
            }
            ColorAdjustment::Sepia(t) => ColorMatrix::lerp_from_identity(&ColorMatrix::sepia(), *t),
            ColorAdjustment::Invert(t) => {
                ColorMatrix::lerp_from_identity(&ColorMatrix::invert(), *t)
            }
            ColorAdjustment::Opacity(opacity) => ColorMatrix::opacity(*opacity),
            ColorAdjustment::Matrix(matrix) => *matrix,
        }
    }
}

#[cfg(feature = "serde")]
const fn default_blur_tile_mode() -> super::TileMode {
    super::TileMode::Decal
}

/// The most texels a Gaussian blur pass reads on each side of a pixel along
/// its axis. A sigma whose kernel needs more is drawn on an input halved
/// along that axis until it fits ([`ImageFilter::blur_downsample_levels`]).
pub const MAX_BLUR_RADIUS: u32 = 36;

/// The largest dilate or erode radius the renderer draws, in device pixels.
/// The renderer, the input the filter's plan reads and the damage it closes
/// over all take a larger radius as this one.
pub const MAX_MORPHOLOGY_RADIUS: f64 = 512.0;

/// The most times a blur's input is halved along an axis. Seven halvings
/// keep a sigma up to about 1500 device pixels inside [`MAX_BLUR_RADIUS`];
/// a texture large enough to hold that blur's reach passes the device's
/// texture limit.
const MAX_BLUR_DOWNSAMPLE_LEVELS: u32 = 7;

/// Image filter for backdrop and content effects.
///
/// Combines blur and color filters into a single enum for use with
/// backdrop-filter and filter effects. Similar to CSS filter functions.
///
/// # Examples
///
/// ```rust,ignore
/// use flui_painting::paint::{ColorAdjustment, ImageFilter, TileMode};
///
/// // Blur filter
/// let blur = ImageFilter::Blur {
///     sigma_x: 5.0,
///     sigma_y: 5.0,
///     tile_mode: TileMode::Decal,
/// };
///
/// // Color adjustment
/// let grayscale = ImageFilter::ColorAdjust(ColorAdjustment::Grayscale(1.0));
///
/// // Combined filters
/// let filters = vec![
///     ImageFilter::Blur {
///         sigma_x: 3.0,
///         sigma_y: 3.0,
///         tile_mode: TileMode::Decal,
///     },
///     ImageFilter::ColorAdjust(ColorAdjustment::Brightness(0.1)),
/// ];
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend lowers each filter, and a `_` arm would draw a new one unfiltered"
)]
pub enum ImageFilter {
    /// Gaussian blur with horizontal and vertical sigma and boundary tile mode.
    ///
    /// Similar to CSS `blur()` function.
    Blur {
        /// Horizontal blur radius (sigma)
        sigma_x: f64,
        /// Vertical blur radius (sigma)
        sigma_y: f64,
        /// How samples past the source bounds are addressed.
        #[cfg_attr(feature = "serde", serde(default = "default_blur_tile_mode"))]
        tile_mode: super::TileMode,
    },

    /// Dilate (expand bright areas) with specified radius.
    ///
    /// Morphological dilation operation - grows bright regions.
    Dilate {
        /// Dilation radius in pixels
        radius: f64,
    },

    /// Erode (expand dark areas) with specified radius.
    ///
    /// Morphological erosion operation - shrinks bright regions.
    Erode {
        /// Erosion radius in pixels
        radius: f64,
    },

    /// 5x4 color matrix transformation.
    ///
    /// Applies a custom color transformation matrix to all pixels.
    Matrix(ColorMatrix),

    /// Color adjustment filter.
    ///
    /// Applies brightness, contrast, saturation, or other color adjustments.
    ColorAdjust(ColorAdjustment),

    /// 1D per-channel curve or 3D trilinear cube color lookup table.
    ColorLut(ColorLut),

    /// Combined filters (applied in order).
    ///
    /// Allows chaining multiple image filters together.
    Compose(Vec<ImageFilter>),

    /// The source seen through a 2D affine transform: the pixel at a point
    /// shows the source at the point `transform` maps it from, sampled the
    /// way `sampling` says. [`ImageFilter::try_magnify`] builds the common
    /// case. As a backdrop filter it draws a magnifier.
    Transform {
        /// Maps a point of the source to where it shows, in the filter's
        /// local space.
        transform: ImageTransform,
        /// How the source is read between its pixels.
        sampling: ImageSampling,
    },

    /// Custom WGSL fragment program filtering the node's content (ADR-0467 §2).
    ///
    /// Samples its input via `flui_input(offset)` with `offset` clamped to
    /// `reach` mapped into device pixels, and restricts output to the input's
    /// content bounds.
    Program {
        /// Bound fragment program, uniforms and up to four image slots.
        shader: super::FragmentShader,
        /// Per-axis sampling reach in node space (`0.0..=256.0`).
        reach: Reach,
    },

    /// Overflow indicator with diagonal stripes (debug mode only).
    ///
    /// Displays a warning tape pattern (red/yellow diagonal stripes) on the
    /// overflow region. This filter is only active in debug builds and has
    /// zero cost in release builds.
    ///
    /// # Parameters
    ///
    /// * `overflow_h` - Horizontal overflow in pixels (0.0 if none)
    /// * `overflow_v` - Vertical overflow in pixels (0.0 if none)
    /// * `container_size` - Size of the container for positioning
    #[cfg(debug_assertions)]
    OverflowIndicator {
        /// Horizontal overflow in pixels
        overflow_h: f64,
        /// Vertical overflow in pixels
        overflow_v: f64,
        /// Container size
        container_size: flui_foundation::geometry::Size<f64>,
    },
}

impl ImageFilter {
    /// Builds an [`ImageFilter::Program`] with per-axis sampling reach in node space (`0.0..=256.0`).
    ///
    /// # Errors
    /// Returns [`super::FragmentShaderError::InvalidReach`] if `reach_x` or `reach_y` is
    /// non-finite, negative, or exceeds [`MAX_PROGRAM_FILTER_REACH`].
    pub fn try_program(
        shader: super::FragmentShader,
        reach_x: f64,
        reach_y: f64,
    ) -> Result<Self, super::FragmentShaderError> {
        let reach = Reach::try_new(reach_x, reach_y)?;
        Ok(Self::Program { shader, reach })
    }

    /// The source magnified `scale` times about `focal`, in the filter's
    /// local space, read with linear sampling: a magnifier when used as a
    /// backdrop filter.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform`] for a `scale` that is not finite and
    /// positive, or a `focal` that is not finite.
    pub fn try_magnify(
        focal: flui_foundation::geometry::Point<f64>,
        scale: f64,
    ) -> Result<Self, InvalidImageTransform> {
        Ok(Self::Transform {
            transform: ImageTransform::try_scale_about(focal, scale, scale)?,
            sampling: ImageSampling::Linear,
        })
    }

    /// The filter as seen from a space in which its local origin sits at
    /// `offset`: what a layer drawn at `offset` needs to apply it where the
    /// filter's own space put it. Only [`ImageFilter::Transform`] depends on
    /// where it is applied; the other filters come back unchanged.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform`] when a moved transform's coefficients are
    /// no longer finite.
    pub fn try_translated(
        &self,
        offset: flui_foundation::geometry::Offset<f64>,
    ) -> Result<Self, InvalidImageTransform> {
        Ok(match self {
            Self::Transform {
                transform,
                sampling,
            } => Self::Transform {
                transform: transform.try_translated(offset)?,
                sampling: *sampling,
            },
            Self::Compose(filters) => Self::Compose(
                filters
                    .iter()
                    .map(|filter| filter.try_translated(offset))
                    .collect::<Result<Vec<Self>, InvalidImageTransform>>()?,
            ),
            other => other.clone(),
        })
    }

    /// Create a blur filter with the same sigma for both axes and decal edges.
    #[inline]
    #[must_use]
    pub fn blur(sigma: f64) -> Self {
        Self::Blur {
            sigma_x: sigma,
            sigma_y: sigma,
            tile_mode: super::TileMode::Decal,
        }
    }

    /// Create a blur filter with different horizontal and vertical sigma and decal edges.
    #[inline]
    #[must_use]
    pub fn blur_directional(sigma_x: f64, sigma_y: f64) -> Self {
        Self::Blur {
            sigma_x,
            sigma_y,
            tile_mode: super::TileMode::Decal,
        }
    }

    /// Create a blur filter with per-axis sigma and an explicit boundary [`super::TileMode`].
    #[inline]
    #[must_use]
    pub fn blur_with_tile_mode(sigma_x: f64, sigma_y: f64, tile_mode: super::TileMode) -> Self {
        Self::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        }
    }

    /// Create a dilate filter with specified radius.
    #[inline]
    #[must_use]
    pub fn dilate(radius: f64) -> Self {
        Self::Dilate { radius }
    }

    /// Create an erode filter with specified radius.
    #[inline]
    #[must_use]
    pub fn erode(radius: f64) -> Self {
        Self::Erode { radius }
    }

    /// Whether the filter turns a transparent black pixel into a visible
    /// one, so a layer it filters changes pixels its children never inked.
    ///
    /// A colour matrix or adjustment answers as its matrix does
    /// ([`ColorMatrix::modifies_transparent_black`]); a composition does when
    /// any filter in it does. A blur or a morphology of transparent input is
    /// transparent, and so is a transform of it.
    #[must_use]
    pub fn modifies_transparent_black(&self) -> bool {
        match self {
            Self::Matrix(matrix) => matrix.modifies_transparent_black(),
            Self::ColorAdjust(adjustment) => {
                adjustment.to_color_matrix().modifies_transparent_black()
            }
            Self::ColorLut(lut) => lut.modifies_transparent_black(),
            Self::Compose(filters) => filters.iter().any(Self::modifies_transparent_black),
            Self::Blur { .. }
            | Self::Dilate { .. }
            | Self::Erode { .. }
            | Self::Transform { .. }
            | Self::Program { .. } => false,
            #[cfg(debug_assertions)]
            Self::OverflowIndicator { .. } => false,
        }
    }

    /// Create a matrix filter.
    #[inline]
    #[must_use]
    pub fn matrix(matrix: ColorMatrix) -> Self {
        Self::Matrix(matrix)
    }

    /// Create a color adjustment filter.
    #[inline]
    #[must_use]
    pub fn color_adjust(adjustment: ColorAdjustment) -> Self {
        Self::ColorAdjust(adjustment)
    }

    /// Create a 1D or 3D color lookup table filter.
    #[inline]
    #[must_use]
    pub fn color_lut(lut: ColorLut) -> Self {
        Self::ColorLut(lut)
    }

    /// The Dual Kawase pyramid depth for `(sigma_x, sigma_y, tile_mode)`: the
    /// shallowest depth from 3 to 5 whose [`Self::kawase_tap_offset`] draws
    /// both sigmas. `None` when the renderer draws the blur with Gaussian
    /// passes instead, at full resolution or over a halved input: a sigma of
    /// 12 or less on either axis, axes more than 1.5 apart, a `Repeat` or
    /// `Mirror` tile mode, or a sigma past what a pyramid of depth 5 draws
    /// (about 66.4).
    ///
    /// Shared by `flui-layer`'s damage closure and `flui-engine`'s blur planner so
    /// kernel support and damage growth cannot drift.
    #[must_use]
    pub fn desired_kawase_levels(
        sigma_x: f32,
        sigma_y: f32,
        tile_mode: super::TileMode,
    ) -> Option<u32> {
        const DUAL_KAWASE_MIN_SIGMA: f32 = 12.0;
        if !sigma_x.is_finite()
            || !sigma_y.is_finite()
            || sigma_x <= DUAL_KAWASE_MIN_SIGMA
            || sigma_y <= DUAL_KAWASE_MIN_SIGMA
            || sigma_x.max(sigma_y) > 1.5 * sigma_x.min(sigma_y)
            || !matches!(tile_mode, super::TileMode::Decal | super::TileMode::Clamp)
        {
            return None;
        }
        (3..=5).find(|&levels| {
            Self::kawase_tap_offset(f64::from(sigma_x), levels).is_some()
                && Self::kawase_tap_offset(f64::from(sigma_y), levels).is_some()
        })
    }

    /// The tap offset, in each level's texels, at which a Dual Kawase
    /// pyramid of `levels` draws a Gaussian of `sigma` device pixels, or
    /// `None` past the largest offset it takes, whose bilinear fetches would
    /// separate into visible copies.
    ///
    /// Level `i` adds `4^i (7/4 o² + 11/10)` device pixels² of variance:
    /// the down pass's and the up pass's taps at offset `o`, and the bilinear
    /// fetches under them. The coefficients are measured from the edges the
    /// pyramid draws at depths 3 to 5, so the pyramid draws the sigma a
    /// Gaussian pass draws ([`Self::blur_kernel_sigma`]).
    #[must_use]
    pub fn kawase_tap_offset(sigma: f64, levels: u32) -> Option<f64> {
        const OFFSET_VARIANCE: f64 = 7.0 / 4.0;
        const LEVEL_VARIANCE: f64 = 11.0 / 10.0;
        const MAX_OFFSET: f64 = 2.6;
        const MIN_OFFSET: f64 = 0.35;
        if levels == 0 || levels > 15 {
            return None;
        }
        let scale = f64::from((1_u32 << (2 * levels)) - 1) / 3.0;
        let offset = ((sigma * sigma / scale - LEVEL_VARIANCE).max(0.0) / OFFSET_VARIANCE).sqrt();
        (offset <= MAX_OFFSET).then_some(offset.max(MIN_OFFSET))
    }

    /// The sigma a Gaussian blur pass weights its taps by to draw `sigma`.
    /// The kernel cut at three of its own sigmas keeps 97.33% of its
    /// variance, so the pass widens its sigma by `1 / sqrt(0.97334)` and
    /// draws `sigma`, as the Dual Kawase pyramid does.
    #[must_use]
    pub fn blur_kernel_sigma(sigma: f64) -> f64 {
        const TRUNCATION_WIDENING: f64 = 1.013_604_197_642;
        sigma * TRUNCATION_WIDENING
    }

    /// The radius, in the pass's texels, of the Gaussian kernel a blur pass
    /// draws `sigma` with: three of [`Self::blur_kernel_sigma`] on each side,
    /// which hold 99.7% of the kernel's weight. `0` for a sigma that is not
    /// positive.
    #[must_use]
    pub fn blur_kernel_radius(sigma: f64) -> f64 {
        if sigma > 0.0 {
            (3.0 * Self::blur_kernel_sigma(sigma)).ceil()
        } else {
            0.0
        }
    }

    /// How many times the renderer halves a blur's input along an axis of
    /// `sigma` device pixels before the Gaussian pass, so that the pass reads
    /// at most [`MAX_BLUR_RADIUS`] texels on each side: `0` when the
    /// full-resolution kernel fits, and at most seven.
    #[must_use]
    pub fn blur_downsample_levels(sigma: f64) -> u32 {
        let fits = |sigma: f64| Self::blur_kernel_radius(sigma) <= f64::from(MAX_BLUR_RADIUS);
        if fits(sigma) {
            return 0;
        }
        (1..MAX_BLUR_DOWNSAMPLE_LEVELS)
            .find(|&levels| fits(Self::blur_reduced_sigma(sigma, f64::from(1_u32 << levels))))
            .unwrap_or(MAX_BLUR_DOWNSAMPLE_LEVELS)
    }

    /// The sigma, in texels `texel` device pixels wide, of the Gaussian pass
    /// over an input box-filtered down to those texels, so that the
    /// downsampling, the pass and the bilinear upsampling back to device
    /// pixels together draw `sigma` device pixels: the box adds a variance of
    /// `(texel² - 1) / 12` and the bilinear tent `texel² / 6`. `sigma` itself
    /// for a texel of one pixel or less.
    #[must_use]
    pub fn blur_reduced_sigma(sigma: f64, texel: f64) -> f64 {
        if texel <= 1.0 {
            return sigma;
        }
        let added = (texel * texel - 1.0) / 12.0 + texel * texel / 6.0;
        (sigma * sigma - added).max(0.0).sqrt() / texel
    }

    /// Conservative per-axis GPU blur halo reach `(reach_x, reach_y)` in
    /// device pixels for `(sigma_x, sigma_y, tile_mode)`, covering each way
    /// the renderer can draw it: the full-resolution separable Gaussian
    /// ([`Self::blur_kernel_radius`], at most [`MAX_BLUR_RADIUS`]), the
    /// Gaussian over an input halved `1..=L` times
    /// ([`Self::blur_downsample_levels`]) with a texel of downsampling and two
    /// of bilinear upsampling, and every valid Dual Kawase pyramid depth
    /// (`1..=L`) plus its mip-grid alignment.
    #[must_use]
    pub fn blur_renderer_reach(
        sigma_x: f64,
        sigma_y: f64,
        tile_mode: super::TileMode,
    ) -> (f64, f64) {
        let sx = sigma_x.abs();
        let sy = sigma_y.abs();
        if !sx.is_finite() || !sy.is_finite() {
            return (f64::INFINITY, f64::INFINITY);
        }
        let gaussian_reach = |sigma: f64| {
            let max_radius = f64::from(MAX_BLUR_RADIUS);
            (1..=Self::blur_downsample_levels(sigma)).fold(
                Self::blur_kernel_radius(sigma).min(max_radius),
                |reach, levels| {
                    let texel = f64::from(1_u32 << levels);
                    let radius = Self::blur_kernel_radius(Self::blur_reduced_sigma(sigma, texel))
                        .min(max_radius);
                    reach.max(texel * (radius + 3.0))
                },
            )
        };
        let mut rx = gaussian_reach(sx);
        let mut ry = gaussian_reach(sy);

        #[expect(
            clippy::cast_possible_truncation,
            reason = "Kawase eligibility only triggers in finite f32 range"
        )]
        if let Some(desired) = Self::desired_kawase_levels(sx as f32, sy as f32, tile_mode) {
            let align = f64::from(1_u32 << desired);
            for levels in 1..=desired {
                if let (Some(ox), Some(oy)) = (
                    Self::kawase_tap_offset(sx, levels),
                    Self::kawase_tap_offset(sy, levels),
                ) {
                    let span = f64::from((1_u32 << levels) - 1);
                    rx = rx.max((span * (5.0 + 2.5 * ox) + align).ceil());
                    ry = ry.max((span * (5.0 + 2.5 * oy) + align).ceil());
                }
            }
        }
        (rx, ry)
    }
}

/// An invertible 2D affine transform with finite coefficients, as
/// [`ImageFilter::Transform`] takes it: a point `(x, y)` maps to
/// `(xx·x + xy·y + x0, yx·x + yy·y + y0)`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ImageTransform {
    xx: f64,
    yx: f64,
    xy: f64,
    yy: f64,
    x0: f64,
    y0: f64,
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ImageTransform {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "ImageTransform")]
        struct ImageTransformRepr {
            xx: f64,
            yx: f64,
            xy: f64,
            yy: f64,
            x0: f64,
            y0: f64,
        }

        let repr = <ImageTransformRepr as serde::Deserialize>::deserialize(deserializer)?;
        Self::try_new(repr.xx, repr.yx, repr.xy, repr.yy, repr.x0, repr.y0)
            .map_err(serde::de::Error::custom)
    }
}

/// Why an [`ImageTransform`] could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidImageTransform {
    /// A coefficient, a scale or a focal point is NaN or infinite.
    #[error("an image transform needs finite coefficients")]
    NonFinite,
    /// The transform is not invertible: a zero determinant, an inverse that
    /// is not finite, or a scale that is not positive.
    #[error("an image transform must be invertible")]
    Singular,
}

impl ImageTransform {
    /// The transform with these coefficients, in the order
    /// `(xx, yx, xy, yy, x0, y0)`.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform::NonFinite`] for a coefficient that is not
    /// finite, [`InvalidImageTransform::Singular`] when it is not invertible
    /// or its inverse is not finite.
    pub fn try_new(
        xx: f64,
        yx: f64,
        xy: f64,
        yy: f64,
        x0: f64,
        y0: f64,
    ) -> Result<Self, InvalidImageTransform> {
        if ![xx, yx, xy, yy, x0, y0]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(InvalidImageTransform::NonFinite);
        }
        let transform = Self {
            xx,
            yx,
            xy,
            yy,
            x0,
            y0,
        };
        let determinant = xx * yy - xy * yx;
        if determinant == 0.0
            || !determinant.is_finite()
            || !transform
                .inverse_coefficients()
                .iter()
                .all(|value| value.is_finite())
        {
            return Err(InvalidImageTransform::Singular);
        }
        Ok(transform)
    }

    /// Scales by `sx` and `sy` about `focal`, which stays where it is.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform::NonFinite`] for a value that is not finite,
    /// [`InvalidImageTransform::Singular`] for a scale that is not positive.
    pub fn try_scale_about(
        focal: flui_foundation::geometry::Point<f64>,
        sx: f64,
        sy: f64,
    ) -> Result<Self, InvalidImageTransform> {
        if ![focal.x, focal.y, sx, sy]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(InvalidImageTransform::NonFinite);
        }
        if sx <= 0.0 || sy <= 0.0 {
            return Err(InvalidImageTransform::Singular);
        }
        Self::try_new(
            sx,
            0.0,
            0.0,
            sy,
            focal.x - sx * focal.x,
            focal.y - sy * focal.y,
        )
    }

    /// The same mapping seen from a space in which this transform's origin
    /// sits at `offset`: a point `p` there maps to `self(p − offset) +
    /// offset`.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform::NonFinite`] when `offset` or a moved
    /// coefficient is not finite.
    pub fn try_translated(
        &self,
        offset: flui_foundation::geometry::Offset<f64>,
    ) -> Result<Self, InvalidImageTransform> {
        let (dx, dy) = (offset.dx, offset.dy);
        Self::try_new(
            self.xx,
            self.yx,
            self.xy,
            self.yy,
            self.x0 + dx - (self.xx * dx + self.xy * dy),
            self.y0 + dy - (self.yx * dx + self.yy * dy),
        )
    }

    /// The inverse transform's coefficients, in [`Self::try_new`]'s
    /// order: it maps a shown point back to the source point it shows.
    #[must_use]
    pub fn inverse_coefficients(&self) -> [f64; 6] {
        let determinant = self.xx * self.yy - self.xy * self.yx;
        let (xx, yx, xy, yy) = (
            self.yy / determinant,
            -self.yx / determinant,
            -self.xy / determinant,
            self.xx / determinant,
        );
        [
            xx,
            yx,
            xy,
            yy,
            -(xx * self.x0 + xy * self.y0),
            -(yx * self.x0 + yy * self.y0),
        ]
    }
}

/// Parameters `(b, c)` of a two-parameter Mitchell-Netravali bicubic reconstruction
/// filter (`0.0 <= b <= 1.0`, `0.0 <= c <= 1.0`).
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct CubicResampler {
    b: f32,
    c: f32,
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for CubicResampler {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "CubicResampler")]
        struct CubicResamplerRepr {
            b: f32,
            c: f32,
        }

        let repr = <CubicResamplerRepr as serde::Deserialize>::deserialize(deserializer)?;
        Self::try_new(repr.b, repr.c).map_err(serde::de::Error::custom)
    }
}

/// Why a [`CubicResampler`] could not be built.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidCubicResampler {
    /// First Mitchell-Netravali parameter `b` is non-finite or outside `0.0..=1.0`.
    #[error("cubic resampler parameter `b` ({value}) must be finite and in 0.0..=1.0")]
    OutOfRangeB {
        /// Supplied `b` value.
        value: f32,
    },
    /// Second Mitchell-Netravali parameter `c` is non-finite or outside `0.0..=1.0`.
    #[error("cubic resampler parameter `c` ({value}) must be finite and in 0.0..=1.0")]
    OutOfRangeC {
        /// Supplied `c` value.
        value: f32,
    },
}

impl CubicResampler {
    /// Mitchell-Netravali (`b = 1/3, c = 1/3`), balanced between blurring and ringing.
    pub const MITCHELL: Self = Self {
        b: 1.0 / 3.0,
        c: 1.0 / 3.0,
    };

    /// Catmull-Rom (`b = 0, c = 0.5`), interpolating spline that preserves sharp edges.
    pub const CATMULL_ROM: Self = Self { b: 0.0, c: 0.5 };

    /// B-spline (`b = 1, c = 0`), non-negative smoothing spline with zero ringing.
    pub const B_SPLINE: Self = Self { b: 1.0, c: 0.0 };

    /// Constructs a bicubic filter when `b` and `c` are finite and in `0.0..=1.0`.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidCubicResampler::OutOfRangeB`] when `b` is non-finite or outside
    /// `0.0..=1.0`, and [`InvalidCubicResampler::OutOfRangeC`] when `c` is non-finite or
    /// outside `0.0..=1.0`.
    pub const fn try_new(b: f32, c: f32) -> Result<Self, InvalidCubicResampler> {
        if !(b.is_finite() && b >= 0.0 && b <= 1.0) {
            return Err(InvalidCubicResampler::OutOfRangeB { value: b });
        }
        if !(c.is_finite() && c >= 0.0 && c <= 1.0) {
            return Err(InvalidCubicResampler::OutOfRangeC { value: c });
        }
        let norm_b = if b == 0.0 { 0.0 } else { b };
        let norm_c = if c == 0.0 { 0.0 } else { c };
        Ok(Self {
            b: norm_b,
            c: norm_c,
        })
    }

    /// First Mitchell-Netravali parameter `B` in `0.0..=1.0`.
    #[must_use]
    pub const fn b(self) -> f32 {
        self.b
    }

    /// Second Mitchell-Netravali parameter `C` in `0.0..=1.0`.
    #[must_use]
    pub const fn c(self) -> f32 {
        self.c
    }
}

impl PartialEq for CubicResampler {
    fn eq(&self, other: &Self) -> bool {
        self.b.to_bits() == other.b.to_bits() && self.c.to_bits() == other.c.to_bits()
    }
}

impl Eq for CubicResampler {}

impl std::hash::Hash for CubicResampler {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.b.to_bits().hash(state);
        self.c.to_bits().hash(state);
    }
}

/// How [`ImageFilter::Transform`] reads its source between pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum ImageSampling {
    /// The nearest source pixel.
    Nearest,
    /// Bilinear interpolation between the four nearest pixels.
    #[default]
    Linear,
    /// Separable 4x4 Mitchell-Netravali bicubic interpolation.
    Cubic(CubicResampler),
}

impl ImageSampling {
    /// Bicubic Mitchell-Netravali (`b = 1/3, c = 1/3`) sampling.
    pub const MITCHELL: Self = Self::Cubic(CubicResampler::MITCHELL);

    /// Bicubic Catmull-Rom (`b = 0, c = 0.5`) sampling.
    pub const CATMULL_ROM: Self = Self::Cubic(CubicResampler::CATMULL_ROM);

    /// Bicubic B-spline (`b = 1, c = 0`) sampling.
    pub const B_SPLINE: Self = Self::Cubic(CubicResampler::B_SPLINE);

    /// How far past a sample point, in source pixels, the pixels one read
    /// takes reach: two pixels for a 4x4 bicubic read, half a pixel for a
    /// bilinear read, none for a nearest one.
    /// A renderer's sampling and a damage footprint both read it here.
    #[must_use]
    pub const fn reach(self) -> f64 {
        match self {
            Self::Nearest => 0.0,
            Self::Linear => 0.5,
            Self::Cubic(_) => 2.0,
        }
    }
}

/// Largest per-axis reach a program image filter may declare, in node units
/// (ADR-0467 §2).
pub const MAX_PROGRAM_FILTER_REACH: f64 = 256.0;

/// Per-axis sampling reach of [`ImageFilter::Program`], in node units (`0.0..=256.0`).
///
/// Fields stay private so literals and deserialisation cannot bypass the
/// `0.0..=256.0` bound. `flui-layer`'s damage closure, `flui-engine`'s input
/// region, and `flui_input`'s shader clamp all map it through
/// [`Self::mapped_device_reach`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Reach {
    x: f64,
    y: f64,
}

impl Reach {
    /// Zero reach on both axes.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// Validates per-axis reach `(x, y)` in `0.0..=256.0`.
    ///
    /// # Errors
    /// Returns [`super::FragmentShaderError::InvalidReach`] if either axis is
    /// non-finite, negative, or exceeds [`MAX_PROGRAM_FILTER_REACH`].
    pub fn try_new(x: f64, y: f64) -> Result<Self, super::FragmentShaderError> {
        if !x.is_finite()
            || !y.is_finite()
            || !(0.0..=MAX_PROGRAM_FILTER_REACH).contains(&x)
            || !(0.0..=MAX_PROGRAM_FILTER_REACH).contains(&y)
        {
            return Err(super::FragmentShaderError::InvalidReach { x, y });
        }
        Ok(Self { x, y })
    }

    /// Horizontal reach in node units (`0.0..=256.0`).
    #[inline]
    #[must_use]
    pub const fn x(self) -> f64 {
        self.x
    }

    /// Vertical reach in node units (`0.0..=256.0`).
    #[inline]
    #[must_use]
    pub const fn y(self) -> f64 {
        self.y
    }

    /// Maps `(self.x, self.y)` to device-pixel half-extents under the 2×2
    /// linear part `(col_x = (m00, m10), col_y = (m01, m11))` of the node's
    /// transform (ADR-0447 §5, ADR-0467 §2).
    ///
    /// Returns `None` when the mapped extents are not finite.
    #[inline]
    #[must_use]
    pub fn mapped_device_reach(self, m00: f64, m10: f64, m01: f64, m11: f64) -> Option<(f64, f64)> {
        let across = m00.abs() * self.x + m01.abs() * self.y;
        let down = m10.abs() * self.x + m11.abs() * self.y;
        (across.is_finite() && down.is_finite()).then_some((across, down))
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Reach {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Repr {
            x: f64,
            y: f64,
        }
        let repr = Repr::deserialize(deserializer)?;
        Self::try_new(repr.x, repr.y).map_err(serde::de::Error::custom)
    }
}
