//! Shader types for painting.

use std::{num::NonZeroU64, sync::Arc};

use crate::{
    paint::{Image, TileMode},
    styling::Color,
};
use flui_foundation::{AtomicIdMint, geometry::Offset};

static FRAGMENT_PROGRAM_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// Interpolation color space for multi-stop gradients.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every shader backend encodes each gradient interpolation space"
)]
pub enum GradientColorSpace {
    /// Gamma-encoded sRGB interpolation without premultiplication (legacy CSS
    /// / Skia default): a stop's colour channels interpolate as they are,
    /// whatever its alpha, so a transparent stop's colour shows in the ramp
    /// toward it.
    #[default]
    Srgb,
    /// Physically linear sRGB light interpolation (premultiplied alpha).
    LinearSrgb,
    /// Perceptually uniform Oklab interpolation (CSS Color 4, premultiplied alpha).
    Oklab,
}

/// A shader (or gradient) to use when filling a shape.
///
/// A gradient's colours meet the rule [`Shader::check_stops`] states: at
/// least one colour, and `stops`, when given, one position per colour that
/// never decreases. A position outside `0.0..=1.0` is clamped to it, and
/// `None` spaces the colours evenly. A draw whose gradient breaks the rule is
/// refused when it is recorded and counted in
/// [`RefusedOps::gradients`](crate::RefusedOps::gradients). The paint's
/// alpha scales a gradient's, an image's and a fragment program's colours
/// ([`Paint::color`](crate::paint::Paint::color)); a solid shader supplies its
/// whole colour, its alpha included.
///
/// # Examples
///
/// ```
/// use flui_painting::{paint::Shader, styling::Color};
///
/// let shader = Shader::linear_gradient(
///     flui_foundation::geometry::Offset::ZERO,
///     flui_foundation::geometry::Offset::new(100.0, 100.0),
///     vec![Color::RED, Color::BLUE],
///     None,
///     flui_painting::paint::TileMode::Clamp,
/// );
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Shader {
    /// A linear gradient shader.
    LinearGradient {
        /// The starting point of the gradient.
        from: Offset<f64>,
        /// The ending point of the gradient.
        to: Offset<f64>,
        /// The colors in the gradient.
        colors: Vec<Color>,
        /// Optional color stops (0.0 to 1.0).
        stops: Option<Vec<f64>>,
        /// How to tile the gradient.
        tile_mode: TileMode,
    },

    /// A radial gradient shader.
    RadialGradient {
        /// The center of the gradient.
        center: Offset<f64>,
        /// The radius of the gradient.
        radius: f64,
        /// The colors in the gradient.
        colors: Vec<Color>,
        /// Optional color stops (0.0 to 1.0).
        stops: Option<Vec<f64>>,
        /// How to tile the gradient.
        tile_mode: TileMode,
        /// Optional focal point.
        focal: Option<Offset<f64>>,
        /// Optional focal radius.
        focal_radius: Option<f64>,
    },

    /// A sweep (angular/conic) gradient shader.
    SweepGradient {
        /// The center of the gradient.
        center: Offset<f64>,
        /// The colors in the gradient.
        colors: Vec<Color>,
        /// Optional color stops (0.0 to 1.0).
        stops: Option<Vec<f64>>,
        /// How to tile the gradient.
        tile_mode: TileMode,
        /// The angle the gradient starts at, in radians clockwise from the
        /// positive x axis (y points down).
        start_angle: f64,
        /// The angle the gradient ends at, in radians. Below `start_angle`
        /// the gradient runs the other way, counterclockwise from
        /// `start_angle`. A span longer than a full turn spreads the colours
        /// over that span, so the one turn drawn shows only its start.
        end_angle: f64,
    },

    /// A solid color shader (useful for masks and testing).
    Solid {
        /// The solid color.
        color: Color,
    },

    /// An image shader.
    Image(ImageShader),

    /// A gradient evaluated in an explicit perceptual or linear color space.
    InColorSpace {
        /// Underlying linear, radial, or sweep gradient.
        shader: ColorSpaceGradient,
        /// Interpolation space for stop blending.
        color_space: GradientColorSpace,
    },

    /// A validated user-supplied WGSL fragment shader with typed uniform data.
    Fragment(FragmentShader),
}

impl Shader {
    /// Creates a linear gradient shader.
    #[inline]
    #[must_use]
    pub fn linear_gradient(
        from: Offset<f64>,
        to: Offset<f64>,
        colors: Vec<Color>,
        stops: Option<Vec<f64>>,
        tile_mode: TileMode,
    ) -> Self {
        Shader::LinearGradient {
            from,
            to,
            colors,
            stops,
            tile_mode,
        }
    }

    /// Creates a radial gradient shader.
    #[inline]
    #[must_use]
    pub fn radial_gradient(
        center: Offset<f64>,
        radius: f64,
        colors: Vec<Color>,
        stops: Option<Vec<f64>>,
        tile_mode: TileMode,
        focal: Option<Offset<f64>>,
        focal_radius: Option<f64>,
    ) -> Self {
        Shader::RadialGradient {
            center,
            radius,
            colors,
            stops,
            tile_mode,
            focal,
            focal_radius,
        }
    }

    /// Creates a sweep gradient shader.
    #[inline]
    #[must_use]
    pub fn sweep_gradient(
        center: Offset<f64>,
        colors: Vec<Color>,
        stops: Option<Vec<f64>>,
        tile_mode: TileMode,
        start_angle: f64,
        end_angle: f64,
    ) -> Self {
        Shader::SweepGradient {
            center,
            colors,
            stops,
            tile_mode,
            start_angle,
            end_angle,
        }
    }

    /// Creates a solid color shader.
    #[inline]
    #[must_use]
    pub fn solid(color: Color) -> Self {
        Shader::Solid { color }
    }

    /// Creates an image shader.
    #[inline]
    #[must_use]
    pub fn image(shader: ImageShader) -> Self {
        Shader::Image(shader)
    }

    /// Creates a simple linear gradient with default settings.
    ///
    /// This is a convenience method that creates a linear gradient with:
    /// - No color stops (colors evenly distributed)
    /// - TileMode::Clamp (no repeating)
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Offset;
    /// use flui_painting::{paint::Shader, styling::Color};
    ///
    /// let shader = Shader::simple_linear(
    ///     Offset::ZERO,
    ///     Offset::new(100.0, 0.0),
    ///     vec![Color::RED, Color::BLUE],
    /// );
    /// ```
    #[inline]
    #[must_use]
    pub fn simple_linear(from: Offset<f64>, to: Offset<f64>, colors: Vec<Color>) -> Self {
        Self::linear_gradient(from, to, colors, None, TileMode::Clamp)
    }

    /// Creates a simple radial gradient with default settings.
    ///
    /// This is a convenience method that creates a radial gradient with:
    /// - No color stops (colors evenly distributed)
    /// - No focal point
    /// - TileMode::Clamp (no repeating)
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Offset;
    /// use flui_painting::{paint::Shader, styling::Color};
    ///
    /// let shader = Shader::simple_radial(
    ///     Offset::new(50.0, 50.0),
    ///     25.0,
    ///     vec![Color::RED, Color::BLUE],
    /// );
    /// ```
    #[inline]
    #[must_use]
    pub fn simple_radial(center: Offset<f64>, radius: f64, colors: Vec<Color>) -> Self {
        Self::radial_gradient(center, radius, colors, None, TileMode::Clamp, None, None)
    }

    /// Creates a simple sweep (conic) gradient with default settings.
    ///
    /// This is a convenience method that creates a full 360° sweep gradient
    /// with:
    /// - No color stops (colors evenly distributed)
    /// - Full rotation (0 to 2π radians)
    /// - TileMode::Clamp (no repeating)
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Offset;
    /// use flui_painting::{paint::Shader, styling::Color};
    ///
    /// let shader = Shader::simple_sweep(
    ///     Offset::new(50.0, 50.0),
    ///     vec![Color::RED, Color::GREEN, Color::BLUE],
    /// );
    /// ```
    #[inline]
    #[must_use]
    pub fn simple_sweep(center: Offset<f64>, colors: Vec<Color>) -> Self {
        Self::sweep_gradient(
            center,
            colors,
            None,
            TileMode::Clamp,
            0.0,
            std::f64::consts::TAU,
        )
    }

    /// Returns the number of colors in this shader.
    #[inline]
    #[must_use]
    pub fn color_count(&self) -> usize {
        match self.unwrap_color_space().0 {
            Shader::LinearGradient { colors, .. }
            | Shader::RadialGradient { colors, .. }
            | Shader::SweepGradient { colors, .. } => colors.len(),
            Shader::Solid { .. } => 1,
            Shader::Image(_) | Shader::Fragment(_) => 0,
            Shader::InColorSpace { .. } => {
                unreachable!("ColorSpaceGradient holds only a flat gradient")
            }
        }
    }

    /// Evaluate a gradient's color stops in `color_space` (`Srgb`, `LinearSrgb`, or `Oklab`).
    #[must_use]
    pub fn with_color_space(self, color_space: GradientColorSpace) -> Self {
        let base = match self {
            Shader::InColorSpace { shader, .. } => shader.into_shader(),
            other => other,
        };
        if color_space == GradientColorSpace::Srgb {
            return base;
        }
        match base {
            Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => Shader::InColorSpace {
                shader: ColorSpaceGradient(Box::new(base)),
                color_space,
            },
            other => other,
        }
    }

    /// Unwrap an optional [`Shader::InColorSpace`] wrapper into `(inner_shader, color_space)`.
    #[must_use]
    pub fn unwrap_color_space(&self) -> (&Self, GradientColorSpace) {
        match self {
            Shader::InColorSpace {
                shader,
                color_space,
            } => (shader.as_shader(), *color_space),
            other => (other, GradientColorSpace::Srgb),
        }
    }

    /// Creates a custom WGSL fragment shader.
    #[inline]
    #[must_use]
    pub fn fragment(shader: FragmentShader) -> Self {
        Shader::Fragment(shader)
    }

    /// Checks the rule a gradient's colours and stops follow: at least one
    /// colour, and `stops`, when given, one position per colour, none below
    /// any finite position before it. A shader that is not a gradient passes.
    ///
    /// The fields are public and deserialize, so no constructor can hold the
    /// rule; a canvas checks it when it records a draw, and the engine when
    /// it admits a gradient for a draw or a shader mask. A non-finite
    /// position is the finiteness check's, not this rule's: it compares
    /// below nothing and passes here.
    ///
    /// # Errors
    ///
    /// The first way the gradient breaks the rule.
    pub fn check_stops(&self) -> Result<(), GradientStopsError> {
        let (colors, stops) = match self.unwrap_color_space().0 {
            Shader::LinearGradient { colors, stops, .. }
            | Shader::RadialGradient { colors, stops, .. }
            | Shader::SweepGradient { colors, stops, .. } => (colors, stops.as_deref()),
            Shader::Solid { .. } | Shader::Image(_) | Shader::Fragment(_) => return Ok(()),
            Shader::InColorSpace { .. } => {
                unreachable!("ColorSpaceGradient holds only a flat gradient")
            }
        };
        if colors.is_empty() {
            return Err(GradientStopsError::NoColors);
        }
        let Some(stops) = stops else {
            return Ok(());
        };
        if stops.len() != colors.len() {
            return Err(GradientStopsError::CountMismatch {
                colors: colors.len(),
                stops: stops.len(),
            });
        }
        let mut highest: Option<f64> = None;
        for (index, &position) in stops.iter().enumerate() {
            if highest.is_some_and(|before| position < before) {
                return Err(GradientStopsError::OutOfOrder { index });
            }
            if position.is_finite() {
                highest = Some(position);
            }
        }
        Ok(())
    }
}

/// A flat linear, radial or sweep gradient carried inside [`Shader::InColorSpace`].
///
/// Holds one non-wrapped gradient so [`Shader`] cannot nest `InColorSpace`
/// wrappers or wrap a non-gradient shader, in Rust or on deserialization.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct ColorSpaceGradient(Box<Shader>);

impl ColorSpaceGradient {
    /// Wraps `shader` when it is a linear, radial or sweep gradient (unwrapping
    /// an existing [`Shader::InColorSpace`] first); returns `None` for solid,
    /// image and fragment shaders.
    #[must_use]
    pub fn try_new(shader: Shader) -> Option<Self> {
        let base = match shader {
            Shader::InColorSpace { shader, .. } => *shader.0,
            other => other,
        };
        match base {
            Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => Some(Self(Box::new(base))),
            Shader::Solid { .. } | Shader::Image(_) | Shader::Fragment(_) => None,
            Shader::InColorSpace { .. } => {
                unreachable!("ColorSpaceGradient holds only a flat gradient")
            }
        }
    }

    /// Returns the underlying linear, radial or sweep gradient.
    #[inline]
    #[must_use]
    pub fn as_shader(&self) -> &Shader {
        &self.0
    }

    /// Consumes the wrapper and returns the underlying gradient.
    #[inline]
    #[must_use]
    pub fn into_shader(self) -> Shader {
        *self.0
    }
}

impl AsRef<Shader> for ColorSpaceGradient {
    #[inline]
    fn as_ref(&self) -> &Shader {
        &self.0
    }
}

impl std::ops::Deref for ColorSpaceGradient {
    type Target = Shader;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ColorSpaceGradient {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        std::thread_local! {
            static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                ACTIVE.with(|active| active.set(false));
            }
        }
        if ACTIVE.with(|active| active.replace(true)) {
            return Err(serde::de::Error::custom(
                "nested Shader::InColorSpace is not allowed",
            ));
        }
        let _reset = Reset;
        let inner = Shader::deserialize(deserializer)?;
        match inner {
            Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => Ok(Self(Box::new(inner))),
            _ => Err(serde::de::Error::custom(
                "Shader::InColorSpace expects a linear, radial or sweep gradient",
            )),
        }
    }
}

/// How a gradient breaks the rule [`Shader::check_stops`] states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GradientStopsError {
    /// The gradient has no colour.
    #[error("a gradient has no colour")]
    NoColors,
    /// `stops` names a position count other than the colour count.
    #[error("a gradient has {colors} colours and {stops} stops")]
    CountMismatch {
        /// The colours the gradient has.
        colors: usize,
        /// The positions `stops` names.
        stops: usize,
    },
    /// A position lies below a stop before it.
    #[error("gradient stop {index} lies below a stop before it")]
    OutOfOrder {
        /// The index of the stop that decreases.
        index: usize,
    },
}

/// A shader that tiles an image.
///
/// # Examples
///
/// ```
/// use flui_painting::paint::{ImageShader, TileMode};
///
/// let shader = ImageShader::new(TileMode::Repeat, TileMode::Repeat);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageShader {
    /// Optional image tiled by this shader.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub image: Option<Image>,

    /// How to tile the image in the x direction.
    pub tile_mode_x: TileMode,

    /// How to tile the image in the y direction.
    pub tile_mode_y: TileMode,

    /// Optional transformation matrix (3x3).
    pub transform: Option<[[f64; 3]; 3]>,

    /// Optional filter quality.
    pub filter_quality: Option<crate::paint::FilterQuality>,
}

impl ImageShader {
    /// Creates a new image shader.
    #[inline]
    #[must_use]
    pub const fn new(tile_mode_x: TileMode, tile_mode_y: TileMode) -> Self {
        Self {
            image: None,
            tile_mode_x,
            tile_mode_y,
            transform: None,
            filter_quality: None,
        }
    }

    /// Creates a new image shader bound to `image`.
    #[inline]
    #[must_use]
    pub fn from_image(image: Image, tile_mode_x: TileMode, tile_mode_y: TileMode) -> Self {
        Self {
            image: Some(image),
            tile_mode_x,
            tile_mode_y,
            transform: None,
            filter_quality: None,
        }
    }

    /// Binds `image` to this image shader.
    #[inline]
    #[must_use]
    pub fn with_image(mut self, image: Image) -> Self {
        self.image = Some(image);
        self
    }

    /// Creates a new image shader with a transformation matrix.
    #[inline]
    #[must_use]
    pub const fn with_transform(mut self, transform: [[f64; 3]; 3]) -> Self {
        self.transform = Some(transform);
        self
    }

    /// Creates a new image shader with filter quality.
    #[inline]
    #[must_use]
    pub const fn with_filter_quality(mut self, quality: crate::paint::FilterQuality) -> Self {
        self.filter_quality = Some(quality);
        self
    }

    /// Returns true if this shader has a transformation.
    #[inline]
    #[must_use]
    pub const fn has_transform(&self) -> bool {
        self.transform.is_some()
    }
}

/// Maximum uniform block size (in bytes) accepted by [`FragmentProgram`].
pub const MAX_FRAGMENT_UNIFORM_BYTES: usize = 4096;

/// Number of [`ImageShader`] texture slots bound for every [`FragmentProgram`] draw.
pub const MAX_FRAGMENT_IMAGE_SLOTS: usize = 4;

/// Validated image slot index (`0..4`) on a [`FragmentShader`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageSlot(u8);

impl ImageSlot {
    /// First image slot (`0`).
    pub const SLOT_0: Self = Self(0);
    /// Second image slot (`1`).
    pub const SLOT_1: Self = Self(1);
    /// Third image slot (`2`).
    pub const SLOT_2: Self = Self(2);
    /// Fourth image slot (`3`).
    pub const SLOT_3: Self = Self(3);

    /// Validates `slot` against `0..MAX_FRAGMENT_IMAGE_SLOTS`.
    ///
    /// # Errors
    /// Returns [`FragmentShaderError::InvalidImageSlot`] when `slot >= 4`.
    #[inline]
    pub const fn try_new(slot: usize) -> Result<Self, FragmentShaderError> {
        if slot < MAX_FRAGMENT_IMAGE_SLOTS {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "validated below MAX_FRAGMENT_IMAGE_SLOTS (4)"
            )]
            Ok(Self(slot as u8))
        } else {
            Err(FragmentShaderError::InvalidImageSlot { slot })
        }
    }

    /// Zero-based slot index (`0..4`).
    #[inline]
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

impl TryFrom<usize> for ImageSlot {
    type Error = FragmentShaderError;

    #[inline]
    fn try_from(slot: usize) -> Result<Self, Self::Error> {
        Self::try_new(slot)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ImageSlot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ImageSlot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = u8::deserialize(deserializer)?;
        Self::try_new(usize::from(raw)).map_err(serde::de::Error::custom)
    }
}

/// Admission error returned when constructing a [`FragmentProgram`], [`FragmentShader`],
/// or [`super::ImageFilter::Program`].
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum FragmentShaderError {
    /// Source is empty or missing `fn flui_fragment(`.
    #[error(
        "fragment program must define `fn flui_fragment(frag_coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32>`"
    )]
    MissingEntryFunction,
    /// Source declares its own pipeline entry point (`@vertex`, `@fragment`, `@compute`).
    #[error("fragment program must not declare `@vertex`, `@fragment`, or `@compute` entry points")]
    ForbiddenStageAttribute,
    /// Source contains an unbounded `loop` construct.
    #[error("fragment program must not contain unbounded `loop` statements")]
    UnboundedLoop,
    /// Uniform byte size exceeds [`MAX_FRAGMENT_UNIFORM_BYTES`] or is not 16-byte aligned.
    #[error(
        "fragment uniform size ({requested} bytes) must be 16-byte aligned and at most {MAX_FRAGMENT_UNIFORM_BYTES}"
    )]
    InvalidUniformLayout {
        /// Requested uniform block byte size.
        requested: usize,
    },
    /// Supplied uniform slice length does not match the program's `uniform_bytes`.
    #[error(
        "fragment uniform byte slice ({provided} bytes) does not match program layout ({expected} bytes)"
    )]
    UniformSizeMismatch {
        /// Expected byte count declared on the program.
        expected: usize,
        /// Provided byte count.
        provided: usize,
    },
    /// Uniform write offset is misaligned or extends past the program's declared uniform bytes.
    #[error(
        "fragment uniform write of {size} bytes at offset {byte_offset} is outside {uniform_bytes} declared bytes"
    )]
    UniformOffsetOutOfBounds {
        /// Requested byte offset.
        byte_offset: usize,
        /// Write size in bytes (4 for `f32`, 16 for `vec4<f32>`).
        size: usize,
        /// Declared uniform byte size of the program.
        uniform_bytes: usize,
    },
    /// Supplied uniform slice or value contains non-finite `f32` values.
    #[error("fragment uniform buffer contains non-finite f32 values")]
    NonFiniteUniform,
    /// Requested image slot index is outside `0..4`.
    #[error("fragment shader image slot {slot} is outside 0..{MAX_FRAGMENT_IMAGE_SLOTS}")]
    InvalidImageSlot {
        /// Out-of-range slot index.
        slot: usize,
    },
    /// Program filter reach is non-finite, negative, or exceeds `256.0`.
    #[error("program filter reach ({x}, {y}) must be finite and within 0..=256")]
    InvalidReach {
        /// Horizontal reach in node units.
        x: f64,
        /// Vertical reach in node units.
        y: f64,
    },
    /// Source references a reserved engine host symbol or `@` attribute.
    #[error("fragment program uses a reserved host identifier (`{ident}`)")]
    ReservedHostIdentifier {
        /// Offending identifier.
        ident: String,
    },
    /// WGSL syntax or type validation failed in `naga`.
    #[error("invalid WGSL fragment program: {reason}")]
    InvalidWgsl {
        /// Diagnostic reported by `naga`.
        reason: String,
    },
    /// Program identity counter exhausted.
    #[error("fragment program identity space exhausted")]
    IdExhausted,
}

impl From<core::convert::Infallible> for FragmentShaderError {
    #[inline]
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}

#[derive(Debug)]
struct FragmentProgramInner {
    id: NonZeroU64,
    label: Arc<str>,
    wgsl_source: Arc<str>,
    uniform_bytes: usize,
}

/// Reusable custom WGSL fragment program definition.
///
/// User WGSL code defines `fn flui_fragment(frag_coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32>`
/// returning straight RGBA (`0.0..=1.0`), and reads custom uniforms from
/// `flui_uniform(index: u32) -> vec4<f32>`. The engine wraps the function with
/// rounded-box analytic coverage and `@group(2)` clip evaluation, validates it
/// through `naga`, and caches compiled GPU pipelines by `id()`.
#[derive(Clone)]
pub struct FragmentProgram {
    inner: Arc<FragmentProgramInner>,
}

impl std::fmt::Debug for FragmentProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FragmentProgram")
            .field("label", &self.inner.label)
            .field("uniform_bytes", &self.inner.uniform_bytes)
            .field("source_bytes", &self.inner.wgsl_source.len())
            .finish()
    }
}

impl PartialEq for FragmentProgram {
    fn eq(&self, other: &Self) -> bool {
        self.inner.id == other.inner.id
            || (self.inner.uniform_bytes == other.inner.uniform_bytes
                && self.inner.wgsl_source == other.inner.wgsl_source)
    }
}

impl Eq for FragmentProgram {}

#[cfg(feature = "serde")]
impl serde::Serialize for FragmentProgram {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("FragmentProgram", 3)?;
        s.serialize_field("label", &*self.inner.label)?;
        s.serialize_field("wgsl_source", &*self.inner.wgsl_source)?;
        s.serialize_field("uniform_bytes", &self.inner.uniform_bytes)?;
        s.end()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for FragmentProgram {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Repr {
            label: String,
            wgsl_source: String,
            uniform_bytes: usize,
        }
        let repr = Repr::deserialize(deserializer)?;
        Self::try_new(repr.label, repr.wgsl_source, repr.uniform_bytes)
            .map_err(serde::de::Error::custom)
    }
}

impl FragmentProgram {
    /// Validate and register a custom WGSL fragment program.
    ///
    /// # Errors
    /// Returns [`FragmentShaderError`] if the source omits `fn flui_fragment`,
    /// declares stage attributes, contains an unbounded `loop`, or requests an
    /// unaligned/oversized uniform buffer.
    pub fn try_new(
        label: impl Into<Arc<str>>,
        wgsl_source: impl Into<Arc<str>>,
        uniform_bytes: usize,
    ) -> Result<Self, FragmentShaderError> {
        if uniform_bytes > MAX_FRAGMENT_UNIFORM_BYTES || !uniform_bytes.is_multiple_of(16) {
            return Err(FragmentShaderError::InvalidUniformLayout {
                requested: uniform_bytes,
            });
        }
        let wgsl_source: Arc<str> = wgsl_source.into();
        let label: Arc<str> = label.into();
        validate_user_wgsl(&wgsl_source)?;
        let id = FRAGMENT_PROGRAM_MINT
            .next()
            .map_err(|_| FragmentShaderError::IdExhausted)?;
        Ok(Self {
            inner: Arc::new(FragmentProgramInner {
                id,
                label,
                wgsl_source,
                uniform_bytes,
            }),
        })
    }

    /// Unique process-wide identity for caching compiled GPU pipelines.
    #[inline]
    #[must_use]
    pub fn id(&self) -> NonZeroU64 {
        self.inner.id
    }

    /// Diagnostic label of this program.
    #[inline]
    #[must_use]
    pub fn label(&self) -> &str {
        &self.inner.label
    }

    /// Validated WGSL body defining `flui_fragment`.
    #[inline]
    #[must_use]
    pub fn wgsl_source(&self) -> &str {
        &self.inner.wgsl_source
    }

    /// Declared uniform byte size (multiple of 16, `0..=4096`).
    #[inline]
    #[must_use]
    pub fn uniform_bytes(&self) -> usize {
        self.inner.uniform_bytes
    }

    /// Instantiate a [`FragmentShader`] with zero-initialized uniforms and empty image slots.
    #[must_use]
    pub fn shader(&self) -> FragmentShader {
        FragmentShader {
            program: self.clone(),
            uniforms: vec![0_u8; self.inner.uniform_bytes],
            images: None,
        }
    }
}

/// Validates untrusted user WGSL source against the host wrapper contract:
/// parses and type-checks with `naga` (on native targets) and enforces an
/// allow-list over module entry points, global variables, overrides, and
/// statement kinds so user code supplies pure fragment shading (`flui_fragment`
/// plus optional helper functions, structs, constants, and bounded `for` loops)
/// without declaring bindings, extra entry points, host collisions, `discard`,
/// or infinite `loop {}` blocks.
fn validate_user_wgsl(source: &str) -> Result<(), FragmentShaderError> {
    scan_wgsl_tokens(source)?;
    #[cfg(not(target_arch = "wasm32"))]
    validate_user_wgsl_naga(source)?;
    Ok(())
}

/// Comment-aware token check shared across native and `wasm32`: verifies balanced
/// comments, absence of `@` attributes in user code, presence of `fn flui_fragment`,
/// and absence of host-reserved top-level names before `naga` parses the wrapped module.
fn scan_wgsl_tokens(source: &str) -> Result<(), FragmentShaderError> {
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut prev_ident_was_fn = false;
    let mut saw_flui_fragment_fn = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(FragmentShaderError::MissingEntryFunction);
            }
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'@' {
            return Err(FragmentShaderError::ForbiddenStageAttribute);
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &source[start..i];
            if ident == "discard" {
                return Err(FragmentShaderError::ReservedHostIdentifier {
                    ident: ident.to_owned(),
                });
            }
            if is_host_reserved_ident(ident) {
                return Err(FragmentShaderError::ReservedHostIdentifier {
                    ident: ident.to_owned(),
                });
            }
            if prev_ident_was_fn && matches!(ident, "flui_uniform" | "flui_image" | "flui_input") {
                return Err(FragmentShaderError::ReservedHostIdentifier {
                    ident: ident.to_owned(),
                });
            }
            if prev_ident_was_fn && ident == "flui_fragment" {
                saw_flui_fragment_fn = true;
            }
            prev_ident_was_fn = ident == "fn";
            continue;
        }
        prev_ident_was_fn = false;
        i += 1;
    }

    if !saw_flui_fragment_fn {
        return Err(FragmentShaderError::MissingEntryFunction);
    }
    Ok(())
}

fn is_host_reserved_ident(ident: &str) -> bool {
    matches!(
        ident,
        "ClipMaskConsumer"
            | "final_clip_mask"
            | "final_clip_consumer"
            | "finalClipCoverage"
            | "CLIP_KIND_MASK"
            | "CLIP_HARD_BIT"
            | "sdRoundedBox"
            | "sdRoundedSuperellipse"
            | "sdRoundedBoxNormal"
            | "sdRoundedSuperellipseNormal"
            | "ellipseQuadrantField"
            | "ellipseNearestPoint"
            | "ellipseNormal"
            | "ellipticalCorner"
            | "ellipticalRoundedBoxField"
            | "concentricBand"
            | "RECT_FLAG_ALIASED"
            | "RECT_FLAG_SUPERELLIPSE"
            | "sdfToAlpha"
            | "ScreenDerivatives"
            | "screenDerivatives"
            | "normalPixel"
            | "edgeCoverage"
            | "edgeArea"
            | "spanInPixel"
            | "CIRCLE_CORNER_CUT"
            | "SQUIRCLE_CORNER_CUT"
            | "UNIT_DISC_AREA"
            | "SubpixelShape"
            | "subpixelShape"
            | "subpixelCoverage"
            | "roundedBoxArea"
            | "bandCoverage"
            | "ovalCoverage"
            | "ellipticalRoundedBoxCoverage"
            | "clipField"
            | "clipShapeArea"
            | "clipAlpha"
            | "ClipTableEntry"
            | "ClipTableUniform"
            | "clip_table"
            | "clipAlphaFromTable"
            | "ShadedFragment"
            | "premultipliedSource"
            | "GRADIENT_MESH_BIT"
            | "GRADIENT_FOLDED_MODE_SHIFT"
            | "gradientFoldedMode"
            | "gradientStopCount"
            | "gradientEdgeCoverage"
            | "Viewport"
            | "viewport"
            | "CustomFragmentHost"
            | "FragmentProgramHost"
            | "FragmentProgramSlot"
            | "flui_host"
            | "flui_slot_tex_0"
            | "flui_slot_tex_1"
            | "flui_slot_tex_2"
            | "flui_slot_tex_3"
            | "flui_slot_sampler_0"
            | "flui_slot_sampler_1"
            | "flui_slot_sampler_2"
            | "flui_slot_sampler_3"
            | "flui_input_tex"
            | "flui_input_sampler"
            | "flui_input_pos"
            | "flui_input_load"
            | "flui_sample_slot"
            | "tileCoord"
            | "tileTexel"
            | "tiledAtlasUv"
            | "bilinearSampleTexture"
            | "bicubicSampleTexture"
            | "sampleTiledTextureLevel"
            | "mitchell_weights"
            | "magnifies_for_cubic"
            | "MITCHELL_B"
            | "MITCHELL_C"
            | "clamp_premultiplied"
            | "VertexOutput"
            | "FilterVertexOutput"
            | "buildHostVertexOutput"
            | "vs_main"
            | "vs_mesh"
            | "vs_filter"
            | "shadeFragment"
            | "fs_main"
            | "fs_filter"
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_user_wgsl_naga(source: &str) -> Result<(), FragmentShaderError> {
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    const HOST_VALIDATION_PREFIX: &str = "\
struct FragmentProgramHost { user_vec4s: array<vec4<f32>, 256>, }
@group(1) @binding(0) var<uniform> flui_host: FragmentProgramHost;
@group(1) @binding(1) var flui_slot_tex_0: texture_2d<f32>;
@group(1) @binding(2) var flui_slot_sampler_0: sampler;
@group(1) @binding(3) var flui_slot_tex_1: texture_2d<f32>;
@group(1) @binding(4) var flui_slot_sampler_1: sampler;
@group(1) @binding(5) var flui_slot_tex_2: texture_2d<f32>;
@group(1) @binding(6) var flui_slot_sampler_2: sampler;
@group(1) @binding(7) var flui_slot_tex_3: texture_2d<f32>;
@group(1) @binding(8) var flui_slot_sampler_3: sampler;
@group(1) @binding(9) var flui_input_tex: texture_2d<f32>;
@group(1) @binding(10) var flui_input_sampler: sampler;
fn flui_uniform(index: u32) -> vec4<f32> {
    return flui_host.user_vec4s[min(index, 255u)];
}
fn flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32> {
    if (slot == 0u) { return textureSampleLevel(flui_slot_tex_0, flui_slot_sampler_0, uv, 0.0); }
    if (slot == 1u) { return textureSampleLevel(flui_slot_tex_1, flui_slot_sampler_1, uv, 0.0); }
    if (slot == 2u) { return textureSampleLevel(flui_slot_tex_2, flui_slot_sampler_2, uv, 0.0); }
    if (slot == 3u) { return textureSampleLevel(flui_slot_tex_3, flui_slot_sampler_3, uv, 0.0); }
    return vec4<f32>(0.0);
}
fn flui_input(offset: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(flui_input_tex, flui_input_sampler, offset, 0.0);
}
";
    const HOST_VALIDATION_SUFFIX: &str = "
@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return flui_fragment(pos.xy, pos.xy);
}
";

    let wrapped = format!("{HOST_VALIDATION_PREFIX}{source}{HOST_VALIDATION_SUFFIX}");
    let module =
        naga::front::wgsl::parse_str(&wrapped).map_err(|err| FragmentShaderError::InvalidWgsl {
            reason: err.emit_to_string(&wrapped),
        })?;

    // Allow-list module-scope declarations: only the host uniform, host slot
    // textures/samplers, host input texture/sampler, and the single host
    // fragment entry point may exist; no overrides or extra globals.
    if module.entry_points.len() != 1 || module.entry_points[0].name != "fs_main" {
        return Err(FragmentShaderError::ForbiddenStageAttribute);
    }
    if !module.overrides.is_empty() {
        return Err(FragmentShaderError::ForbiddenStageAttribute);
    }
    for (_, global) in module.global_variables.iter() {
        let allowed = matches!(
            global.name.as_deref(),
            Some(
                "flui_host"
                    | "flui_slot_tex_0"
                    | "flui_slot_tex_1"
                    | "flui_slot_tex_2"
                    | "flui_slot_tex_3"
                    | "flui_slot_sampler_0"
                    | "flui_slot_sampler_1"
                    | "flui_slot_sampler_2"
                    | "flui_slot_sampler_3"
                    | "flui_input_tex"
                    | "flui_input_sampler"
            )
        );
        if !allowed {
            return Err(FragmentShaderError::ReservedHostIdentifier {
                ident: global.name.clone().unwrap_or_else(|| "var".to_owned()),
            });
        }
    }

    let mut found_entry = false;
    for (_, func) in module.functions.iter() {
        let name = func.name.as_deref().unwrap_or("");
        if matches!(name, "flui_uniform" | "flui_image" | "flui_input") {
            continue;
        }
        if name == "flui_fragment" {
            found_entry = true;
        }
        validate_naga_block(&func.body)?;
    }
    if !found_entry {
        return Err(FragmentShaderError::MissingEntryFunction);
    }

    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    validator
        .validate(&module)
        .map_err(|err| FragmentShaderError::InvalidWgsl {
            reason: err.to_string(),
        })?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_naga_block(block: &naga::Block) -> Result<(), FragmentShaderError> {
    use naga::Statement;
    for stmt in block {
        match stmt {
            Statement::Emit(_)
            | Statement::Break
            | Statement::Continue
            | Statement::Return { .. }
            | Statement::Store { .. }
            | Statement::Call { .. } => {}
            Statement::Block(inner) => validate_naga_block(inner)?,
            Statement::If { accept, reject, .. } => {
                validate_naga_block(accept)?;
                validate_naga_block(reject)?;
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    validate_naga_block(&case.body)?;
                }
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                // Only `for (init; cond; step)` (non-empty `continuing` plus a loop exit)
                // or `continuing { break if cond; }` is admitted; raw `loop {}` and `while`
                // constructs have empty `continuing` with `break_if: None` and are refused.
                let has_bounded_structure =
                    break_if.is_some() || (!continuing.is_empty() && block_has_loop_exit(body));
                if !has_bounded_structure {
                    return Err(FragmentShaderError::UnboundedLoop);
                }
                validate_naga_block(body)?;
                validate_naga_block(continuing)?;
            }
            Statement::Kill => {
                return Err(FragmentShaderError::ReservedHostIdentifier {
                    ident: "discard".to_owned(),
                });
            }
            _ => {
                return Err(FragmentShaderError::ForbiddenStageAttribute);
            }
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn block_has_loop_exit(block: &naga::Block) -> bool {
    use naga::Statement;
    block.iter().any(|stmt| match stmt {
        Statement::Break | Statement::Return { .. } => true,
        Statement::Block(inner) => block_has_loop_exit(inner),
        Statement::If { accept, reject, .. } => {
            block_has_loop_exit(accept) || block_has_loop_exit(reject)
        }
        Statement::Switch { cases, .. } => {
            // A `break` inside `switch` exits the switch, only `return` exits the enclosing loop.
            cases.iter().any(|c| block_has_return(&c.body))
        }
        _ => false,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn block_has_return(block: &naga::Block) -> bool {
    use naga::Statement;
    block.iter().any(|stmt| match stmt {
        Statement::Return { .. } => true,
        Statement::Block(inner) => block_has_return(inner),
        Statement::If { accept, reject, .. } => {
            block_has_return(accept) || block_has_return(reject)
        }
        Statement::Switch { cases, .. } => cases.iter().any(|c| block_has_return(&c.body)),
        Statement::Loop {
            body, continuing, ..
        } => block_has_return(body) || block_has_return(continuing),
        _ => false,
    })
}

static EMPTY_IMAGE_SLOTS: [Option<ImageShader>; MAX_FRAGMENT_IMAGE_SLOTS] =
    [None, None, None, None];

/// Bound instance of a [`FragmentProgram`] with typed uniform payload bytes
/// and up to four [`ImageShader`] slots (ADR-0467 §1).
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FragmentShader {
    program: FragmentProgram,
    uniforms: Vec<u8>,
    #[cfg_attr(feature = "serde", serde(default))]
    images: Option<Box<[Option<ImageShader>; MAX_FRAGMENT_IMAGE_SLOTS]>>,
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for FragmentShader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Repr {
            program: FragmentProgram,
            uniforms: Vec<u8>,
            #[serde(default)]
            images: Option<Box<[Option<ImageShader>; MAX_FRAGMENT_IMAGE_SLOTS]>>,
        }
        let repr = Repr::deserialize(deserializer)?;
        let mut shader =
            Self::try_new(repr.program, repr.uniforms).map_err(serde::de::Error::custom)?;
        if let Some(images) = repr.images {
            for (idx, slot) in images.into_iter().enumerate() {
                if let Some(img) = slot {
                    if !img
                        .transform
                        .as_ref()
                        .is_none_or(|rows| rows.iter().flatten().all(|value| value.is_finite()))
                    {
                        return Err(serde::de::Error::custom(
                            FragmentShaderError::NonFiniteUniform,
                        ));
                    }
                    shader = shader
                        .try_image(idx, img)
                        .map_err(serde::de::Error::custom)?;
                }
            }
        }
        Ok(shader)
    }
}

impl PartialEq for FragmentShader {
    fn eq(&self, other: &Self) -> bool {
        self.program == other.program
            && self.uniforms == other.uniforms
            && self.images() == other.images()
    }
}

impl FragmentShader {
    /// Construct a shader instance from validated raw uniform bytes.
    ///
    /// # Errors
    /// Returns [`FragmentShaderError`] if `uniforms.len()` differs from
    /// `program.uniform_bytes()` or any 4-byte `f32` lane is non-finite.
    pub fn try_new(
        program: FragmentProgram,
        uniforms: Vec<u8>,
    ) -> Result<Self, FragmentShaderError> {
        if uniforms.len() != program.uniform_bytes() {
            return Err(FragmentShaderError::UniformSizeMismatch {
                expected: program.uniform_bytes(),
                provided: uniforms.len(),
            });
        }
        if !uniforms
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&b| f32::from_ne_bytes(b).is_finite())
        {
            return Err(FragmentShaderError::NonFiniteUniform);
        }
        Ok(Self {
            program,
            uniforms,
            images: None,
        })
    }

    /// Write one finite `f32` scalar at 4-byte-aligned `byte_offset` (`byte_offset + 4 <= uniform_bytes`).
    ///
    /// # Errors
    /// Returns [`FragmentShaderError::NonFiniteUniform`] for a non-finite `value`,
    /// or [`FragmentShaderError::UniformOffsetOutOfBounds`] for a misaligned or
    /// out-of-range offset.
    pub fn try_f32(mut self, byte_offset: usize, value: f32) -> Result<Self, FragmentShaderError> {
        if !value.is_finite() {
            return Err(FragmentShaderError::NonFiniteUniform);
        }
        if !byte_offset.is_multiple_of(4) {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset,
                size: 4,
                uniform_bytes: self.uniforms.len(),
            });
        }
        let Some(end) = byte_offset.checked_add(4) else {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset,
                size: 4,
                uniform_bytes: self.uniforms.len(),
            });
        };
        let Some(slot) = self.uniforms.get_mut(byte_offset..end) else {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset,
                size: 4,
                uniform_bytes: self.uniforms.len(),
            });
        };
        slot.copy_from_slice(&value.to_ne_bytes());
        Ok(self)
    }

    /// Write a finite `vec4<f32>` at `vec4_index * 16` (`(vec4_index + 1) * 16 <= uniform_bytes`).
    ///
    /// # Errors
    /// Returns [`FragmentShaderError::NonFiniteUniform`] if any component is non-finite,
    /// or [`FragmentShaderError::UniformOffsetOutOfBounds`] if `vec4_index` exceeds the
    /// program's declared uniform size.
    pub fn try_vec4(
        mut self,
        vec4_index: usize,
        values: [f32; 4],
    ) -> Result<Self, FragmentShaderError> {
        if !values.iter().all(|v| v.is_finite()) {
            return Err(FragmentShaderError::NonFiniteUniform);
        }
        let Some(base) = vec4_index.checked_mul(16) else {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset: usize::MAX,
                size: 16,
                uniform_bytes: self.uniforms.len(),
            });
        };
        let Some(end) = base.checked_add(16) else {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset: base,
                size: 16,
                uniform_bytes: self.uniforms.len(),
            });
        };
        let Some(slot) = self.uniforms.get_mut(base..end) else {
            return Err(FragmentShaderError::UniformOffsetOutOfBounds {
                byte_offset: base,
                size: 16,
                uniform_bytes: self.uniforms.len(),
            });
        };
        for (chunk, v) in slot.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *chunk = v.to_ne_bytes();
        }
        Ok(self)
    }

    /// Bind an [`ImageShader`] to `slot` (`0..4`), sampled in WGSL via `flui_image(slot, uv)`.
    ///
    /// # Errors
    /// Returns [`FragmentShaderError::InvalidImageSlot`] when `slot` is past 3.
    pub fn try_image(
        mut self,
        slot: impl TryInto<ImageSlot, Error: Into<FragmentShaderError>>,
        image: ImageShader,
    ) -> Result<Self, FragmentShaderError> {
        let slot = slot.try_into().map_err(Into::into)?;
        let slots = self
            .images
            .get_or_insert_with(|| Box::new([None, None, None, None]));
        slots[slot.index()] = Some(image);
        Ok(self)
    }

    /// Borrow the underlying [`FragmentProgram`].
    #[inline]
    #[must_use]
    pub fn program(&self) -> &FragmentProgram {
        &self.program
    }

    /// Borrow the packed uniform bytes (`len() == program.uniform_bytes()`).
    #[inline]
    #[must_use]
    pub fn uniform_bytes(&self) -> &[u8] {
        &self.uniforms
    }

    /// Borrow the four image shader slots.
    #[inline]
    #[must_use]
    pub fn images(&self) -> &[Option<ImageShader>; MAX_FRAGMENT_IMAGE_SLOTS] {
        self.images.as_deref().unwrap_or(&EMPTY_IMAGE_SLOTS)
    }

    /// Borrow the image shader bound to `slot`, if any.
    #[inline]
    #[must_use]
    pub fn image(&self, slot: ImageSlot) -> Option<&ImageShader> {
        self.images()[slot.index()].as_ref()
    }

    /// Whether every uniform float and every bound slot's transform is finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.uniforms
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&b| f32::from_ne_bytes(b).is_finite())
            && self.images().iter().all(|slot| {
                slot.as_ref().is_none_or(|img| {
                    img.transform
                        .as_ref()
                        .is_none_or(|rows| rows.iter().flatten().all(|value| value.is_finite()))
                })
            })
    }
}
