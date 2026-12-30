//! Visual effects types for painting.
//!
//! This module provides types for blur effects and color filters,
//! similar to CSS filter and backdrop-filter properties.

use std::{borrow::Cow, num::NonZeroU64, sync::Arc};

use flui_foundation::AtomicIdMint;

use super::digest::Digest;
use super::{FilterAmount, FilterLength, NonFiniteParameter, UnitAmount};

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
            ColorLutKind::Lut1d(texels) => f
                .debug_struct("ColorLut")
                .field("dimension", &0_u8)
                .field("texels", &Digest::of(&texels[..]))
                .field("modifies_transparent", &self.modifies_transparent)
                .finish_non_exhaustive(),
            ColorLutKind::Lut3d { dimension, texels } => f
                .debug_struct("ColorLut")
                .field("dimension", dimension)
                .field("texels", &Digest::of(texels))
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
    Brightness(FilterAmount),

    /// Adjust contrast (0.0 to 2.0, 1.0 = no change)
    Contrast(FilterAmount),

    /// Adjust saturation (0.0 to 2.0, 1.0 = no change, 0.0 = grayscale)
    Saturation(FilterAmount),

    /// Rotate hue (0.0 to 360.0 degrees)
    HueRotate(FilterAmount),

    /// Convert to grayscale (0.0 = no effect, 1.0 = full grayscale)
    Grayscale(UnitAmount),

    /// Apply sepia tone (0.0 = no effect, 1.0 = full sepia)
    Sepia(UnitAmount),

    /// Invert colors (0.0 = no effect, 1.0 = full inversion)
    Invert(UnitAmount),

    /// Adjust opacity (0.0 = transparent, 1.0 = opaque)
    Opacity(UnitAmount),

    /// Custom 5×4 color matrix transformation
    Matrix(ColorMatrix),
}

/// A 5×4 color transformation matrix of finite cells.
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
/// ```
/// use flui_painting::paint::{ColorMatrix, FilterAmount};
///
/// // The red and the blue of every pixel change places.
/// const SWAPPED: ColorMatrix = ColorMatrix::new([
///     0.0, 0.0, 1.0, 0.0, 0.0, // R
///     0.0, 1.0, 0.0, 0.0, 0.0, // G
///     1.0, 0.0, 0.0, 0.0, 0.0, // B
///     0.0, 0.0, 0.0, 1.0, 0.0, // A
/// ]);
/// assert_eq!(SWAPPED.apply([1.0, 0.5, 0.0, 1.0]), [0.0, 0.5, 1.0, 1.0]);
///
/// let lighter = ColorMatrix::brightness(FilterAmount::new(0.25));
/// assert_eq!(lighter.apply([0.5, 0.5, 0.5, 1.0]), [0.75, 0.75, 0.75, 1.0]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ColorMatrix {
    values: [f32; 20],
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ColorMatrix {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "ColorMatrix")]
        struct ColorMatrixRepr {
            values: [f32; 20],
        }

        let repr = <ColorMatrixRepr as serde::Deserialize>::deserialize(deserializer)?;
        Self::try_new(repr.values).map_err(serde::de::Error::custom)
    }
}

impl ColorMatrix {
    /// The matrix of `values`, row by row: `[r0-r4, g0-g4, b0-b4, a0-a4]`. For literals; use
    /// [`Self::try_new`] for computed values.
    ///
    /// # Panics
    ///
    /// If a cell is NaN or infinite. In a const context the panic is a compile error.
    #[inline]
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::panic,
        reason = "documented precondition: `try_new` takes a computed value"
    )]
    pub const fn new(values: [f32; 20]) -> Self {
        match Self::try_new(values) {
            Ok(matrix) => matrix,
            Err(_) => panic!(
                "ColorMatrix::new takes finite literals: build a computed matrix with \
                 ColorMatrix::try_new"
            ),
        }
    }

    /// The matrix of `values`, row by row.
    ///
    /// # Errors
    ///
    /// [`NonFiniteParameter`] for a cell that is NaN or infinite.
    pub const fn try_new(values: [f32; 20]) -> Result<Self, NonFiniteParameter> {
        let mut at = 0;
        while at < values.len() {
            if !values[at].is_finite() {
                return Err(NonFiniteParameter);
            }
            at += 1;
        }
        Ok(Self { values })
    }

    /// Its cells, row by row: `[r0-r4, g0-g4, b0-b4, a0-a4]`, each finite.
    #[inline]
    #[must_use]
    pub const fn values(&self) -> &[f32; 20] {
        &self.values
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
    pub fn brightness(amount: FilterAmount) -> Self {
        let amount = amount.get();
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
    pub fn contrast(amount: FilterAmount) -> Self {
        let amount = amount.get();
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
    pub fn saturation(amount: FilterAmount) -> Self {
        let amount = amount.get();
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
    pub fn hue_rotate(degrees: FilterAmount) -> Self {
        // A turn is the same after any number of whole ones, whose product would overflow.
        let radians = (degrees.get() % 360.0) * std::f32::consts::PI / 180.0;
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
    pub fn opacity(opacity: UnitAmount) -> Self {
        let opacity = opacity.get();
        Self::new([
            1.0, 0.0, 0.0, 0.0, 0.0, // R
            0.0, 1.0, 0.0, 0.0, 0.0, // G
            0.0, 0.0, 1.0, 0.0, 0.0, // B
            0.0, 0.0, 0.0, opacity, 0.0, // A
        ])
    }

    /// Linearly interpolate between the identity matrix and `other`: the identity at a `t` of zero
    /// and `other` at one.
    ///
    /// Used by `ColorAdjustment::to_color_matrix` for the strength-parameterised
    /// Grayscale/Sepia/Invert variants.
    #[inline]
    #[must_use]
    pub fn lerp_from_identity(other: &ColorMatrix, t: UnitAmount) -> Self {
        let t = t.get();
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

    /// The matrix that applies `other` and then this one.
    ///
    /// # Errors
    ///
    /// [`NonFiniteParameter`] for a product whose cell overflows.
    pub fn try_multiply(&self, other: &ColorMatrix) -> Result<Self, NonFiniteParameter> {
        let cell = |row: usize, col: usize| {
            // Every finite f32 product and sum of five fits in f64, so terms that
            // cancel do not overflow before they meet.
            let sum: f64 = (0..4)
                .map(|i| f64::from(self.values[row * 5 + i]) * f64::from(other.values[i * 5 + col]))
                .sum();
            let own_offset = if col == 4 {
                f64::from(self.values[row * 5 + 4])
            } else {
                0.0
            };
            (sum + own_offset) as f32
        };
        Self::try_new(std::array::from_fn(|at| cell(at / 5, at % 5)))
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

    /// Whether it is the amount of its kind that changes no colour.
    fn is_neutral(&self) -> bool {
        match self {
            Self::Brightness(amount) => amount.get() == 0.0,
            Self::Contrast(amount) | Self::Saturation(amount) => amount.get() == 1.0,
            Self::HueRotate(degrees) => degrees.get() % 360.0 == 0.0,
            Self::Grayscale(amount) | Self::Sepia(amount) | Self::Invert(amount) => {
                amount.get() == 0.0
            }
            Self::Opacity(opacity) => opacity.get() == 1.0,
            Self::Matrix(matrix) => *matrix == ColorMatrix::identity(),
        }
    }
}

#[cfg(feature = "serde")]
const fn default_blur_tile_mode() -> super::TileMode {
    super::TileMode::Decal
}

/// The largest dilate or erode radius the renderer draws, in device pixels.
/// The renderer, the input the filter's plan reads and the damage it closes
/// over all take a larger radius as this one.
pub const MAX_MORPHOLOGY_RADIUS: f64 = 512.0;

/// Image filter for backdrop and content effects.
///
/// Combines blur and color filters into a single enum for use with
/// backdrop-filter and filter effects. Similar to CSS filter functions.
///
/// The lengths of a filter are its layer's, a backdrop's as a subtree's, and [`ImageFilter::device_sigma`]
/// and [`ImageFilter::device_radius`] map them to the surface, so what scales the content under the filter
/// scales its blur.
/// No length, amount, matrix or map in it is NaN or infinite; a program's uniforms are its author's.
///
/// # Examples
///
/// ```
/// use flui_painting::paint::{
///     ColorAdjustment, FilterAmount, FilterLength, ImageFilter, UnitAmount,
/// };
///
/// let blur = ImageFilter::blur(FilterLength::new(5.0));
/// let grayscale = ImageFilter::ColorAdjust(ColorAdjustment::Grayscale(UnitAmount::ONE));
///
/// // Blurred, then made lighter.
/// let frosted = ImageFilter::Compose(vec![
///     blur,
///     ImageFilter::ColorAdjust(ColorAdjustment::Brightness(FilterAmount::new(0.1))),
/// ]);
/// # assert_ne!(frosted, grayscale);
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
        /// The standard deviation along x. The renderer draws at most
        /// [`BlurAxis::MAX_SIGMA`](super::BlurAxis::MAX_SIGMA) device pixels of it.
        sigma_x: FilterLength,
        /// The standard deviation along y, as `sigma_x`.
        sigma_y: FilterLength,
        /// How samples past the source bounds are addressed.
        #[cfg_attr(feature = "serde", serde(default = "default_blur_tile_mode"))]
        tile_mode: super::TileMode,
    },

    /// Dilate (expand bright areas) with specified radius.
    ///
    /// Morphological dilation operation - grows bright regions.
    Dilate {
        /// How far the bright grows, as a blur's `sigma_x` is a length.
        radius: FilterLength,
    },

    /// Erode (expand dark areas) with specified radius.
    ///
    /// Morphological erosion operation - shrinks bright regions.
    Erode {
        /// How far the dark grows, as a blur's `sigma_x` is a length.
        radius: FilterLength,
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

    /// Whether the filter leaves every pixel as it was, so that a renderer draws the content it
    /// filters with no group.
    ///
    /// A blur of [`TileMode::Decal`](super::TileMode::Decal), a dilation and an erosion do at zero,
    /// a matrix, an adjustment and a transform at their neutral values, and a composition when each
    /// of its filters does. A [`ColorLut`] is not compared with a neutral ramp, and what a program
    /// draws is not known without running it.
    ///
    /// ```
    /// use flui_painting::paint::{FilterLength, ImageFilter};
    ///
    /// assert!(ImageFilter::blur(FilterLength::ZERO).is_identity());
    /// assert!(!ImageFilter::blur(FilterLength::new(4.0)).is_identity());
    /// ```
    #[must_use]
    pub fn is_identity(&self) -> bool {
        match self {
            // With any other mode a blur extends its input past the edges at a sigma of zero too.
            Self::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => {
                *sigma_x == FilterLength::ZERO
                    && *sigma_y == FilterLength::ZERO
                    && *tile_mode == super::TileMode::Decal
            }
            Self::Dilate { radius } | Self::Erode { radius } => *radius == FilterLength::ZERO,
            Self::Matrix(matrix) => *matrix == ColorMatrix::identity(),
            Self::ColorAdjust(adjustment) => adjustment.is_neutral(),
            Self::ColorLut(_) | Self::Program { .. } => false,
            Self::Transform {
                transform,
                sampling,
            } => {
                // A bicubic read weighs the pixels around one it lands on, whatever the map.
                transform.is_identity() && !matches!(sampling, ImageSampling::Cubic(_))
            }
            Self::Compose(filters) => filters.iter().all(Self::is_identity),
        }
    }

    /// The filter as seen from a space in which its local origin sits at
    /// `offset`: what a layer drawn at `offset` needs to apply it where the
    /// filter's own space put it. Only [`ImageFilter::Transform`] depends on
    /// where it is applied: a filter with no such stage comes back borrowed.
    ///
    /// # Errors
    ///
    /// [`InvalidImageTransform`] when a moved transform's coefficients are
    /// no longer finite.
    pub fn try_translated(
        &self,
        offset: flui_foundation::geometry::Offset<f64>,
    ) -> Result<Cow<'_, Self>, InvalidImageTransform> {
        if offset.is_zero() || !self.holds_a_transform() {
            return Ok(Cow::Borrowed(self));
        }
        Ok(Cow::Owned(match self {
            Self::Transform {
                transform,
                sampling,
            } => Self::Transform {
                transform: transform.try_translated(offset)?,
                sampling: *sampling,
            },
            Self::Compose(filters) => {
                let moved = |filter: &Self| filter.try_translated(offset).map(Cow::into_owned);
                let stages = filters.iter().map(moved);
                Self::Compose(stages.collect::<Result<Vec<Self>, InvalidImageTransform>>()?)
            }
            other => other.clone(),
        }))
    }

    fn holds_a_transform(&self) -> bool {
        match self {
            Self::Transform { .. } => true,
            Self::Compose(filters) => filters.iter().any(Self::holds_a_transform),
            _ => false,
        }
    }

    /// Create a blur filter with the same sigma for both axes and decal edges.
    #[inline]
    #[must_use]
    pub fn blur(sigma: FilterLength) -> Self {
        Self::Blur {
            sigma_x: sigma,
            sigma_y: sigma,
            tile_mode: super::TileMode::Decal,
        }
    }

    /// Create a blur filter with different horizontal and vertical sigma and decal edges.
    #[inline]
    #[must_use]
    pub fn blur_directional(sigma_x: FilterLength, sigma_y: FilterLength) -> Self {
        Self::Blur {
            sigma_x,
            sigma_y,
            tile_mode: super::TileMode::Decal,
        }
    }

    /// Create a blur filter with per-axis sigma and an explicit boundary [`super::TileMode`].
    #[inline]
    #[must_use]
    pub fn blur_with_tile_mode(
        sigma_x: FilterLength,
        sigma_y: FilterLength,
        tile_mode: super::TileMode,
    ) -> Self {
        Self::Blur {
            sigma_x,
            sigma_y,
            tile_mode,
        }
    }

    /// Create a dilate filter with specified radius.
    #[inline]
    #[must_use]
    pub fn dilate(radius: FilterLength) -> Self {
        Self::Dilate { radius }
    }

    /// Create an erode filter with specified radius.
    #[inline]
    #[must_use]
    pub fn erode(radius: FilterLength) -> Self {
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

    /// Whether it maps every point to itself.
    fn is_identity(&self) -> bool {
        [self.xx, self.yx, self.xy, self.yy, self.x0, self.y0] == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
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
    /// The source pixel the point falls in; on the line between two, the right or the lower one.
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
