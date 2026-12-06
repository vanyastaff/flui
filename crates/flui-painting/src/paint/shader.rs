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
    /// Gamma-encoded sRGB interpolation (legacy CSS / Skia default).
    #[default]
    Srgb,
    /// Physically linear sRGB light interpolation (premultiplied alpha).
    LinearSrgb,
    /// Perceptually uniform Oklab interpolation (CSS Color 4, premultiplied alpha).
    Oklab,
}

/// A shader (or gradient) to use when filling a shape.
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
        /// The starting angle in radians.
        start_angle: f64,
        /// The ending angle in radians.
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
        shader: Box<Shader>,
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
        match self {
            Shader::LinearGradient { colors, .. }
            | Shader::RadialGradient { colors, .. }
            | Shader::SweepGradient { colors, .. } => colors.len(),
            Shader::Solid { .. } => 1,
            Shader::Image(_) | Shader::Fragment(_) => 0,
            Shader::InColorSpace { shader, .. } => shader.color_count(),
        }
    }

    /// Evaluate a gradient's color stops in `color_space` (`Srgb`, `LinearSrgb`, or `Oklab`).
    #[must_use]
    pub fn with_color_space(self, color_space: GradientColorSpace) -> Self {
        let base = match self {
            Shader::InColorSpace { shader, .. } => *shader,
            other => other,
        };
        if color_space == GradientColorSpace::Srgb {
            return base;
        }
        match base {
            Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => Shader::InColorSpace {
                shader: Box::new(base),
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
            } => (shader.as_ref(), *color_space),
            other => (other, GradientColorSpace::Srgb),
        }
    }

    /// Creates a custom WGSL fragment shader.
    #[inline]
    #[must_use]
    pub fn fragment(shader: FragmentShader) -> Self {
        Shader::Fragment(shader)
    }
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

/// Admission error returned when constructing a [`FragmentProgram`] or [`FragmentShader`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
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
    /// Supplied uniform slice contains non-finite `f32` values.
    #[error("fragment uniform buffer contains non-finite f32 values")]
    NonFiniteUniform,
    /// Source references a reserved engine host symbol or `@` attribute.
    #[error("fragment program uses a reserved host identifier (`{ident}`)")]
    ReservedHostIdentifier {
        /// Offending identifier.
        ident: String,
    },
    /// Program identity counter exhausted.
    #[error("fragment program identity space exhausted")]
    IdExhausted,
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

    /// Instantiate a [`FragmentShader`] with zero-initialized uniforms.
    #[must_use]
    pub fn shader(&self) -> FragmentShader {
        FragmentShader {
            program: self.clone(),
            uniforms: vec![0_u8; self.inner.uniform_bytes],
        }
    }
}

/// Lexically validates untrusted user WGSL source (after stripping line and
/// nested block comments) so whitespace/comment tricks cannot smuggle `@`
/// attributes (`@vertex`, `@fragment`, `@compute`, `@group`, `@binding`),
/// looping constructs (`loop`, `while`, `for`, `continuing`), `discard`, or
/// engine-internal host bindings.
fn validate_user_wgsl(source: &str) -> Result<(), FragmentShaderError> {
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut prev_ident_was_fn = false;
    let mut saw_flui_fragment_fn = false;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `// ...`
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment `/* ... */` (WGSL §2.4 nests block comments).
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
        // User fragment functions never need `@` attributes; rejecting `@`
        // prevents entry-point (`@fragment`/`@compute`/`@vertex`) and resource
        // (`@group`/`@binding`) escapes regardless of whitespace or comments.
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
            match ident {
                "loop" | "while" | "for" | "continuing" => {
                    return Err(FragmentShaderError::UnboundedLoop);
                }
                "flui_host"
                | "viewport"
                | "final_clip_mask"
                | "final_clip_consumer"
                | "clip_table"
                | "shadeFragment"
                | "fs_main"
                | "vs_main"
                | "sdRoundedBox"
                | "sdfToAlpha"
                | "clipAlpha"
                | "clipAlphaFromTable"
                | "discard" => {
                    return Err(FragmentShaderError::ReservedHostIdentifier {
                        ident: ident.to_owned(),
                    });
                }
                _ => {}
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

/// Bound instance of a [`FragmentProgram`] with typed uniform payload bytes.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FragmentShader {
    program: FragmentProgram,
    uniforms: Vec<u8>,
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
        Ok(Self { program, uniforms })
    }

    /// Write one finite `f32` scalar at 4-byte-aligned `byte_offset` (`byte_offset + 4 <= uniform_bytes`).
    #[must_use]
    pub fn with_f32(mut self, byte_offset: usize, value: f32) -> Self {
        if value.is_finite()
            && byte_offset.is_multiple_of(4)
            && let Some(end) = byte_offset.checked_add(4)
            && let Some(slot) = self.uniforms.get_mut(byte_offset..end)
        {
            slot.copy_from_slice(&value.to_ne_bytes());
        }
        self
    }

    /// Write a finite `vec4<f32>` at `vec4_index * 16` (`(vec4_index + 1) * 16 <= uniform_bytes`).
    #[must_use]
    pub fn with_vec4(mut self, vec4_index: usize, values: [f32; 4]) -> Self {
        if values.iter().all(|v| v.is_finite())
            && let Some(base) = vec4_index.checked_mul(16)
            && let Some(end) = base.checked_add(16)
            && let Some(slot) = self.uniforms.get_mut(base..end)
        {
            for (chunk, v) in slot.as_chunks_mut::<4>().0.iter_mut().zip(values) {
                *chunk = v.to_ne_bytes();
            }
        }
        self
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
}
