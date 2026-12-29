//! Paint and painting styles for rendering.
//!
//! This module provides the `Paint` type and related styling information
//! for controlling how shapes and paths are rendered.

use crate::{
    paint::{BlendMode, FilterQuality, Shader, StrokeCap, StrokeJoin},
    styling::Color,
};

/// Dash pattern for stroked paths.
///
/// Defines an alternating pattern of dash and gap lengths that is applied
/// when stroking a path. The pattern repeats cyclically along the path.
///
/// # Examples
///
/// ```rust
/// use flui_painting::paint::DashPattern;
///
/// // Simple dashed line: 10px dash, 5px gap
/// let dashes = DashPattern::new(vec![10.0, 5.0], 0.0);
///
/// // Dash-dot pattern: 10px dash, 3px gap, 2px dot, 3px gap
/// let dash_dot = DashPattern::new(vec![10.0, 3.0, 2.0, 3.0], 0.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct DashPattern {
    /// Alternating dash/gap lengths.
    ///
    /// Must contain an even number of entries. If an odd number is provided,
    /// the pattern is conceptually repeated to make it even (e.g., `[5, 3, 2]`
    /// becomes `[5, 3, 2, 5, 3, 2]`).
    pub intervals: Vec<f64>,

    /// Starting offset into the pattern.
    ///
    /// A phase of 0.0 starts at the beginning of the first dash.
    /// Positive values shift the pattern forward along the path.
    pub phase: f64,
}

impl DashPattern {
    /// Creates a new dash pattern with the given intervals and phase.
    #[must_use]
    #[inline]
    pub fn new(intervals: Vec<f64>, phase: f64) -> Self {
        Self { intervals, phase }
    }

    /// Returns the total length of one cycle of the dash pattern: the sum of
    /// [`Self::intervals`], doubled when the interval count is odd.
    #[must_use]
    pub fn cycle_length(&self) -> f64 {
        let sum: f64 = self.intervals.iter().sum();
        if self.intervals.len().is_multiple_of(2) {
            sum
        } else {
            sum + sum
        }
    }

    /// Whether the intervals dash a stroke: at least one, each finite and not
    /// negative, and a positive finite cycle length, as SVG's
    /// `stroke-dasharray` and Skia's dash effect require. A zero-length dash
    /// draws a dot under a round or square cap and nothing under a butt one. A
    /// canvas refuses a draw holding a non-finite pattern at record
    /// (`RefusedOps::geometry`); a stroke reaching the engine with an invalid
    /// pattern draws solid and is counted.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let cycle = self.cycle_length();
        !self.intervals.is_empty()
            && self.intervals.iter().all(|&v| v.is_finite() && v >= 0.0)
            && cycle.is_finite()
            && cycle > 0.0
    }
}

/// How a [`MaskFilter`] combines a shape's blurred alpha mask with its crisp
/// silhouette (ADR-0455 §1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "the four Gaussian mask blur composition modes"
)]
pub enum BlurStyle {
    /// Fuzzy inside and outside.
    #[default]
    Normal,
    /// Solid inside, fuzzy outside.
    Solid,
    /// Nothing inside, fuzzy outside.
    Outer,
    /// Fuzzy inside, nothing outside.
    Inner,
}

/// Gaussian blur applied to a draw's alpha mask before shading (ADR-0455 §1).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MaskFilter {
    style: BlurStyle,
    sigma: f64,
}

impl MaskFilter {
    /// Creates a Gaussian mask blur with `style` and standard deviation `sigma`
    /// in logical pixels. Returns `None` when `sigma` is not finite or not
    /// strictly positive (ADR-0447, ADR-0455 §1).
    #[must_use]
    #[inline]
    pub const fn blur(style: BlurStyle, sigma: f64) -> Option<Self> {
        if sigma.is_finite() && sigma > 0.0 {
            Some(Self { style, sigma })
        } else {
            None
        }
    }

    /// Returns the blur composition style.
    #[must_use]
    #[inline]
    pub const fn style(self) -> BlurStyle {
        self.style
    }

    /// Returns the Gaussian standard deviation in logical pixels.
    #[must_use]
    #[inline]
    pub const fn sigma(self) -> f64 {
        self.sigma
    }
}

/// Paint style and properties for rendering shapes and paths.
///
/// Contains all the information needed to render a shape, including color,
/// stroke/fill style, blend mode, and optional shader (gradient, pattern).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct Paint {
    /// Paint style (fill or stroke).
    pub style: PaintStyle,

    /// Color (RGBA). Under a [`shader`](Self::shader) only its alpha is
    /// read: it scales a gradient's, an image's and a fragment program's
    /// colours alike, as Flutter's `Paint.color` opacity does. A solid shader
    /// supplies its whole colour and reads none of this one.
    pub color: Color,

    /// Stroke width (only used for stroke style).
    pub stroke_width: f64,

    /// Stroke cap style.
    pub stroke_cap: StrokeCap,

    /// Stroke join style.
    pub stroke_join: StrokeJoin,

    /// The longest a miter join may be, from its inner corner to its outer
    /// tip, as a multiple of the stroke width, before it is bevelled (default
    /// `4.0`, SVG's `stroke-miterlimit`, ADR-0455 §3): a right angle keeps its
    /// miter from √2, and a limit of 1 or less bevels every join.
    pub stroke_miter_limit: f64,

    /// Blend mode.
    pub blend_mode: BlendMode,

    /// Whether an edge between pixels is smooth: a pixel it cuts is drawn by the part covered. Two
    /// shapes or images that share such an edge leave a part of what is under them along it.
    pub anti_alias: bool,

    /// Draws a filled path so that fills that share an edge leave no seam
    /// (default `false`).
    ///
    /// The edge of a fill is smoothed by the exact share of each pixel the
    /// fill covers. Two fills that share an edge, drawn one after the other,
    /// then let a hairline of what lies under them through, since each
    /// blends its own share of a pixel. With this set the edge is smoothed by
    /// four samples a pixel, in five steps, and the two fills cover the
    /// pixels of their edge between them: the slices of a chart, the regions
    /// of a map. Each of the fills that meet sets it. It is read for an
    /// anti-aliased fill of a path, and for nothing else: an aliased fill
    /// has no part pixel, and a rectangle or a circle drawn as itself keeps
    /// its own edge. On a device or a target format without four samples
    /// the fill is drawn with an aliased edge.
    #[cfg_attr(feature = "serde", serde(default))]
    pub shares_edges: bool,

    /// How an image this paint draws is sampled: [`FilterQuality::None`]
    /// reads the nearest texel, [`FilterQuality::Low`] filters bilinearly,
    /// and [`FilterQuality::Medium`] and [`FilterQuality::High`] read a mip
    /// chain the engine builds once per image, so an image drawn smaller than
    /// its pixels does not alias. An image shader samples by its own
    /// [`ImageShader::filter_quality`](crate::paint::ImageShader::filter_quality).
    pub filter_quality: FilterQuality,

    /// Optional shader (gradient, image pattern, etc.).
    pub shader: Option<Shader>,

    /// Optional mask blur filter applied to the draw's alpha mask (ADR-0455 §1).
    pub mask_filter: Option<MaskFilter>,

    /// Optional dash pattern for stroked paths.
    ///
    /// When set and `style` is `PaintStyle::Stroke`, the stroke will be
    /// rendered as a dashed line following this pattern.
    pub dash_pattern: Option<DashPattern>,
}

impl Paint {
    /// Creates a fill paint with the given color.
    #[must_use]
    #[inline]
    pub const fn fill(color: Color) -> Self {
        Self {
            style: PaintStyle::Fill,
            color,
            stroke_width: 0.0,
            stroke_cap: StrokeCap::Butt,
            stroke_join: StrokeJoin::Miter,
            stroke_miter_limit: 4.0,
            blend_mode: BlendMode::SrcOver,
            anti_alias: true,
            shares_edges: false,
            filter_quality: FilterQuality::Low,
            shader: None,
            mask_filter: None,
            dash_pattern: None,
        }
    }

    /// Creates a stroke paint with the given color and width.
    #[must_use]
    #[inline]
    pub fn stroke(color: Color, width: f64) -> Self {
        debug_assert!(
            width >= 0.0 && !width.is_nan(),
            "Stroke width must be non-negative and not NaN, got: {width}",
        );
        Self {
            style: PaintStyle::Stroke,
            color,
            stroke_width: width,
            stroke_cap: StrokeCap::Butt,
            stroke_join: StrokeJoin::Miter,
            stroke_miter_limit: 4.0,
            blend_mode: BlendMode::SrcOver,
            anti_alias: true,
            shares_edges: false,
            filter_quality: FilterQuality::Low,
            shader: None,
            mask_filter: None,
            dash_pattern: None,
        }
    }

    /// Sets the stroke miter limit (default `4.0`, ADR-0455 §3).
    #[must_use]
    #[inline]
    pub const fn with_stroke_miter_limit(mut self, limit: f64) -> Self {
        self.stroke_miter_limit = limit;
        self
    }

    /// Sets an optional mask blur filter (ADR-0455 §1).
    #[must_use]
    #[inline]
    pub const fn with_mask_filter(mut self, filter: MaskFilter) -> Self {
        self.mask_filter = Some(filter);
        self
    }

    /// Creates a paint builder for fluent construction.
    #[must_use]
    #[inline]
    pub const fn builder() -> PaintBuilder {
        PaintBuilder::new()
    }

    /// Sets the paint style.
    #[must_use]
    #[inline]
    pub const fn with_style(mut self, style: PaintStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets the color.
    #[must_use]
    #[inline]
    pub const fn with_color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Sets the stroke width.
    #[must_use]
    #[inline]
    pub fn with_stroke_width(mut self, width: f64) -> Self {
        debug_assert!(
            width >= 0.0 && !width.is_nan(),
            "Stroke width must be non-negative and not NaN, got: {width}",
        );
        self.stroke_width = width;
        self
    }

    /// Sets the stroke cap style.
    #[must_use]
    #[inline]
    pub const fn with_stroke_cap(mut self, cap: StrokeCap) -> Self {
        self.stroke_cap = cap;
        self
    }

    /// Sets the stroke join style.
    #[must_use]
    #[inline]
    pub const fn with_stroke_join(mut self, join: StrokeJoin) -> Self {
        self.stroke_join = join;
        self
    }

    /// Sets the blend mode.
    #[must_use]
    #[inline]
    pub const fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// Sets anti-aliasing.
    #[must_use]
    #[inline]
    pub const fn with_anti_alias(mut self, aa: bool) -> Self {
        self.anti_alias = aa;
        self
    }

    /// Sets whether a filled path is drawn so that fills sharing an edge
    /// leave no seam ([`Self::shares_edges`]).
    #[must_use]
    #[inline]
    pub const fn with_shared_edges(mut self, shares_edges: bool) -> Self {
        self.shares_edges = shares_edges;
        self
    }

    /// Sets how an image this paint draws is sampled.
    #[must_use]
    #[inline]
    pub const fn with_filter_quality(mut self, quality: FilterQuality) -> Self {
        self.filter_quality = quality;
        self
    }

    /// Sets the shader.
    #[must_use]
    #[inline]
    pub fn with_shader(mut self, shader: Shader) -> Self {
        self.shader = Some(shader);
        self
    }

    /// Sets the dash pattern for stroked paths.
    ///
    /// The dash pattern defines alternating dash/gap lengths.
    /// This only has an effect when `style` is `PaintStyle::Stroke`.
    ///
    /// # Arguments
    ///
    /// * `intervals` - Alternating dash and gap lengths (must be non-empty)
    /// * `phase` - Starting offset into the pattern
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_painting::paint::Paint;
    /// use flui_painting::styling::Color;
    ///
    /// // Dashed line: 10px dash, 5px gap
    /// let paint = Paint::stroke(Color::BLACK, 2.0)
    ///     .with_dash(vec![10.0, 5.0], 0.0);
    /// ```
    #[must_use]
    #[inline]
    pub fn with_dash(mut self, intervals: Vec<f64>, phase: f64) -> Self {
        self.dash_pattern = Some(DashPattern::new(intervals, phase));
        self
    }

    /// Returns true if a shader is set.
    #[must_use]
    #[inline]
    pub const fn has_shader(&self) -> bool {
        self.shader.is_some()
    }

    /// Returns the effective stroke width (0 for fill).
    #[must_use]
    #[inline]
    pub const fn effective_stroke_width(&self) -> f64 {
        match self.style {
            PaintStyle::Stroke => self.stroke_width,
            PaintStyle::Fill => 0.0,
        }
    }

    /// Returns true if the paint is known to be fully opaque: an opaque
    /// color, a blend mode that replaces what is below, and no shader (a
    /// shader's own colors may be translucent whatever `color` says).
    #[must_use]
    #[inline]
    pub const fn is_opaque(&self) -> bool {
        self.color.is_opaque()
            && matches!(self.blend_mode, BlendMode::SrcOver | BlendMode::Src)
            && self.shader.is_none()
    }

    /// Returns true if the paint is fully transparent.
    #[must_use]
    #[inline]
    pub const fn is_transparent(&self) -> bool {
        self.color.is_transparent()
    }

    /// Sets the alpha channel.
    #[must_use]
    #[inline]
    pub fn with_alpha(mut self, alpha: u8) -> Self {
        self.color = self.color.with_alpha(alpha);
        self
    }

    /// Sets the opacity (0.0 to 1.0).
    #[must_use]
    #[inline]
    pub fn with_opacity(mut self, opacity: f64) -> Self {
        self.color = self.color.with_opacity(opacity);
        self
    }
}

impl Default for Paint {
    #[inline]
    fn default() -> Self {
        Self::fill(Color::BLACK)
    }
}

/// Paint style: fill or stroke.
#[derive(Clone, Debug, Default, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(clippy::exhaustive_enums, reason = "a paint fills or strokes")]
pub enum PaintStyle {
    /// Fill the interior.
    #[default]
    Fill,
    /// Stroke the outline.
    Stroke,
}

/// Builder for constructing `Paint` instances.
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaintBuilder {
    paint: Paint,
}

impl PaintBuilder {
    /// Creates a new paint builder with default values.
    #[must_use]
    #[inline]
    pub const fn new() -> Self {
        Self {
            paint: Paint::fill(Color::BLACK),
        }
    }

    /// Sets the paint style.
    #[must_use]
    #[inline]
    pub const fn style(mut self, style: PaintStyle) -> Self {
        self.paint.style = style;
        self
    }

    /// Sets the color.
    #[must_use]
    #[inline]
    pub const fn color(mut self, color: Color) -> Self {
        self.paint.color = color;
        self
    }

    /// Sets the stroke width.
    #[must_use]
    #[inline]
    pub const fn stroke_width(mut self, width: f64) -> Self {
        self.paint.stroke_width = width;
        self
    }

    /// Sets the stroke cap.
    #[must_use]
    #[inline]
    pub const fn stroke_cap(mut self, cap: StrokeCap) -> Self {
        self.paint.stroke_cap = cap;
        self
    }

    /// Sets the stroke join.
    #[must_use]
    #[inline]
    pub const fn stroke_join(mut self, join: StrokeJoin) -> Self {
        self.paint.stroke_join = join;
        self
    }

    /// Sets the stroke miter limit.
    #[must_use]
    #[inline]
    pub const fn stroke_miter_limit(mut self, limit: f64) -> Self {
        self.paint.stroke_miter_limit = limit;
        self
    }

    /// Sets the mask filter.
    #[must_use]
    #[inline]
    pub const fn mask_filter(mut self, filter: MaskFilter) -> Self {
        self.paint.mask_filter = Some(filter);
        self
    }

    /// Sets the blend mode.
    #[must_use]
    #[inline]
    pub const fn blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.paint.blend_mode = blend_mode;
        self
    }

    /// Sets anti-aliasing.
    #[must_use]
    #[inline]
    pub const fn anti_alias(mut self, aa: bool) -> Self {
        self.paint.anti_alias = aa;
        self
    }

    /// Sets whether a filled path is drawn so that fills sharing an edge
    /// leave no seam ([`Paint::shares_edges`]).
    #[must_use]
    #[inline]
    pub const fn shares_edges(mut self, shares_edges: bool) -> Self {
        self.paint.shares_edges = shares_edges;
        self
    }

    /// Sets the shader.
    #[must_use]
    #[inline]
    pub fn shader(mut self, shader: Shader) -> Self {
        self.paint.shader = Some(shader);
        self
    }

    /// Sets the dash pattern.
    #[must_use]
    #[inline]
    pub fn dash(mut self, intervals: Vec<f64>, phase: f64) -> Self {
        self.paint.dash_pattern = Some(DashPattern::new(intervals, phase));
        self
    }

    /// Builds the paint.
    #[must_use]
    #[inline]
    pub fn build(self) -> Paint {
        self.paint
    }
}

impl Default for PaintBuilder {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}
