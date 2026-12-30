//! The gradients a style names: where a [`ColorRamp`] runs in the box it is painted over.

use super::color_ramp::ColorRamp;
use crate::paint::TileMode;
use crate::{Alignment, AlignmentDirectional, styling::Color};

/// A description of a color gradient.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend draws each gradient, and a `_` arm would draw a new one as nothing"
)]
pub enum Gradient<A: Copy = Alignment> {
    /// A linear gradient.
    Linear(LinearGradient<A>),

    /// A radial gradient.
    Radial(RadialGradient<A>),

    /// A sweep gradient.
    Sweep(SweepGradient<A>),
}

impl From<LinearGradient> for Gradient {
    fn from(gradient: LinearGradient) -> Self {
        Self::Linear(gradient)
    }
}

impl From<RadialGradient> for Gradient {
    fn from(gradient: RadialGradient) -> Self {
        Self::Radial(gradient)
    }
}

impl From<SweepGradient> for Gradient {
    fn from(gradient: SweepGradient) -> Self {
        Self::Sweep(gradient)
    }
}

impl<A: Copy> Gradient<A> {
    /// The colours along this gradient.
    #[inline]
    #[must_use]
    pub fn ramp(&self) -> &ColorRamp {
        match self {
            Gradient::Linear(LinearGradient { ramp, .. })
            | Gradient::Radial(RadialGradient { ramp, .. })
            | Gradient::Sweep(SweepGradient { ramp, .. }) => ramp,
        }
    }
}

impl Gradient {
    /// The colours along this gradient, to change them in place.
    pub(crate) fn ramp_mut(&mut self) -> &mut ColorRamp {
        match self {
            Gradient::Linear(LinearGradient { ramp, .. })
            | Gradient::Radial(RadialGradient { ramp, .. })
            | Gradient::Sweep(SweepGradient { ramp, .. }) => ramp,
        }
    }

    /// This gradient with every stop in `color`.
    pub(crate) fn in_one_color(&self, color: Color) -> Self {
        let mut gradient = self.clone();
        let ramp = gradient.ramp_mut();
        *ramp = ramp.map_colors(|_| color);
        gradient
    }

    /// Linearly interpolate between two gradients.
    ///
    /// Returns `None` if the gradients are of different kinds, or their geometry does not
    /// interpolate (see [`LinearGradient::lerp`]).
    #[inline]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        match (a, b) {
            (Gradient::Linear(a), Gradient::Linear(b)) => {
                LinearGradient::lerp(a, b, t).map(Gradient::Linear)
            }
            (Gradient::Radial(a), Gradient::Radial(b)) => {
                RadialGradient::lerp(a, b, t).map(Gradient::Radial)
            }
            (Gradient::Sweep(a), Gradient::Sweep(b)) => {
                SweepGradient::lerp(a, b, t).map(Gradient::Sweep)
            }
            _ => None,
        }
    }

    fn tiling(&self) -> TileMode {
        match self {
            Self::Linear(linear) => linear.tile_mode,
            Self::Radial(radial) => radial.tile_mode,
            Self::Sweep(sweep) => sweep.tile_mode,
        }
    }

    /// Whether it colours every point, however far out. A cone, between two circles of which neither
    /// holds the other, does not; whether an off-centre focal circle lies inside depends on the shape of
    /// the box, so one that is off-centre counts as outside.
    pub(crate) fn covers_the_plane(&self) -> bool {
        let is_cone = matches!(
            self,
            Self::Radial(radial) if
                radial.focal.is_some_and(|focal| focal != radial.center)
                    || radial.focal_radius.is_some_and(|inner| inner >= radial.radius)
        );
        self.tiling() != TileMode::Decal && !is_cone
    }

    /// Whether [`Self::lerp`] between the two switches nothing on the way.
    pub(crate) fn blends_evenly_with(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
            && self.tiling() == other.tiling()
            && self.ramp().blends_as(other.ramp())
            && match (self, other) {
                (Self::Radial(own), Self::Radial(other)) => {
                    own.focal.is_some() == other.focal.is_some()
                        && own.focal_radius.is_some() == other.focal_radius.is_some()
                }
                _ => true,
            }
    }

    /// `t` of the way between two gradients of different kinds: up to the half `a` evens out into the
    /// colour between the middles of both, clear where either leaves some of the plane bare, and from
    /// there `b` comes out of it. `None` for two of one kind.
    pub(crate) fn through_one_color(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if std::mem::discriminant(a) == std::mem::discriminant(b) {
            return None;
        }
        let mut middle = Color::lerp(a.ramp().color_at(0.5), b.ramp().color_at(0.5), 0.5);
        if !a.covers_the_plane() || !b.covers_the_plane() {
            middle = middle.with_alpha(0);
        }
        if t < 0.5 {
            Self::lerp(a, &a.in_one_color(middle), 2.0 * t)
        } else {
            Self::lerp(&b.in_one_color(middle), b, 2.0 * t - 1.0)
        }
    }
}

/// A gradient that transitions colors along a line between two alignment
/// points.
///
/// ```
/// use flui_painting::{
///     paint::TileMode,
///     styling::{Color, ColorRamp, GradientColorSpace, LinearGradient},
/// };
///
/// // Red to blue, left to right.
/// let fade = LinearGradient::horizontal([Color::RED, Color::BLUE]);
/// // A band of white a tenth of the way down, blended as a design tool does, again and again.
/// let ramp = ColorRamp::from([(0.0, Color::RED), (0.1, Color::WHITE), (1.0, Color::BLUE)]);
/// let bands = LinearGradient::vertical(ramp.in_color_space(GradientColorSpace::Srgb))
///     .tile_mode(TileMode::Repeat);
/// # let _ = (fade, bands);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct LinearGradient<A: Copy = Alignment> {
    /// The offset at which the gradient begins.
    pub begin: A,

    /// The offset at which the gradient ends.
    pub end: A,

    /// The colours from [`Self::begin`] to [`Self::end`].
    pub ramp: ColorRamp,

    /// How this gradient should tile the plane beyond the region defined by
    /// begin and end.
    pub tile_mode: TileMode,
}

impl<A: Copy> LinearGradient<A> {
    /// Creates a linear gradient from `begin` to `end`, whose end colours go on beyond them.
    #[inline]
    #[must_use]
    pub fn new(begin: A, end: A, ramp: impl Into<ColorRamp>) -> Self {
        Self {
            begin,
            end,
            ramp: ramp.into(),
            tile_mode: TileMode::Clamp,
        }
    }

    /// This gradient tiled by `tile_mode` beyond its ends.
    #[inline]
    #[must_use]
    pub fn tile_mode(mut self, tile_mode: TileMode) -> Self {
        self.tile_mode = tile_mode;
        self
    }
}

impl LinearGradient {
    /// Creates a linear gradient from left to right.
    #[inline]
    #[must_use]
    pub fn horizontal(ramp: impl Into<ColorRamp>) -> Self {
        Self::new(Alignment::CENTER_LEFT, Alignment::CENTER_RIGHT, ramp)
    }

    /// Creates a linear gradient from top to bottom.
    #[inline]
    #[must_use]
    pub fn vertical(ramp: impl Into<ColorRamp>) -> Self {
        Self::new(Alignment::TOP_CENTER, Alignment::BOTTOM_CENTER, ramp)
    }

    /// Creates a linear gradient from top-left to bottom-right.
    #[inline]
    #[must_use]
    pub fn diagonal(ramp: impl Into<ColorRamp>) -> Self {
        Self::new(Alignment::TOP_LEFT, Alignment::BOTTOM_RIGHT, ramp)
    }

    /// Linearly interpolate between two linear gradients: the result has a
    /// stop wherever either side has one, each coloured by lerping the two
    /// gradients sampled there, so gradients with different colour counts or stops interpolate.
    /// It blends and tiles as `a` does up to the middle and as `b` does from there.
    ///
    /// Returns `None` if geometry or `t` is non-finite, or extrapolated geometry overflows.
    /// Geometry extrapolates outside `0..=1`; colors saturate at the endpoints.
    /// Repeated stops preserve a hard transition.
    #[inline]
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if !t.is_finite()
            || !valid_alignment(a.begin)
            || !valid_alignment(a.end)
            || !valid_alignment(b.begin)
            || !valid_alignment(b.end)
        {
            return None;
        }
        let begin = lerp_alignment(a.begin, b.begin, t)?;
        let end = lerp_alignment(a.end, b.end, t)?;
        if !(end.x - begin.x).is_finite()
            || !(end.y - begin.y).is_finite()
            || distorted_span(a.begin.x, a.end.x, b.begin.x, b.end.x, end.x - begin.x, t)
            || distorted_span(a.begin.y, a.end.y, b.begin.y, b.end.y, end.y - begin.y, t)
        {
            return None;
        }
        Some(Self {
            begin,
            end,
            ramp: ColorRamp::lerp(&a.ramp, &b.ramp, t),
            tile_mode: if t < 0.5 { a.tile_mode } else { b.tile_mode },
        })
    }
}

impl LinearGradient<AlignmentDirectional> {
    /// Creates a linear gradient from the start of a line of text to its end: from left to right
    /// in left-to-right text, and from right to left in right-to-left text.
    ///
    /// It has to be [resolved](LinearGradient::resolve) before it is painted; a decoration does not
    /// take one that is not (`tests/compile_fail/a_gradient_along_the_text_unresolved.rs`):
    ///
    /// ```
    /// use flui_foundation::TextDirection;
    /// use flui_painting::styling::{BoxDecoration, Color, Gradient, LinearGradient};
    ///
    /// let fade = LinearGradient::along_text([Color::RED, Color::BLUE]);
    /// let decoration =
    ///     BoxDecoration::<f64>::with_gradient(Gradient::Linear(fade.resolve(TextDirection::Rtl)));
    /// # let _ = decoration;
    /// ```
    #[inline]
    #[must_use]
    pub fn along_text(ramp: impl Into<ColorRamp>) -> Self {
        Self::new(
            AlignmentDirectional::CENTER_START,
            AlignmentDirectional::CENTER_END,
            ramp,
        )
    }
}

/// A gradient that radiates outward from a center point.
///
/// ```
/// use flui_painting::styling::{Color, RadialGradient};
///
/// // White in the middle to black at the nearest edges.
/// let vignette = RadialGradient::centered(0.5, [Color::WHITE, Color::BLACK]);
/// # let _ = vignette;
/// ```
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct RadialGradient<A: Copy = Alignment> {
    /// The center of the gradient.
    pub center: A,

    /// The radius of the gradient, as a fraction of the shortest side of the
    /// paint box.
    pub radius: f64,

    /// The colours from the focal circle, or the center, out to [`Self::radius`].
    pub ramp: ColorRamp,

    /// How this gradient should tile the plane beyond the region defined by
    /// center and radius.
    pub tile_mode: TileMode,

    /// The focal point of the gradient.
    ///
    /// If specified, the gradient will appear to be focused along the vector
    /// from center to focal.
    pub focal: Option<A>,

    /// The radius of the focal point of gradient, as a fraction of the shortest
    /// side.
    pub focal_radius: Option<f64>,
}

impl<A: Copy> RadialGradient<A> {
    /// Creates a radial gradient around `center`, whose last colour goes on beyond `radius`.
    #[inline]
    #[must_use]
    pub fn new(center: A, radius: f64, ramp: impl Into<ColorRamp>) -> Self {
        Self {
            center,
            radius,
            ramp: ramp.into(),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        }
    }

    /// This gradient tiled by `tile_mode` beyond its circles.
    #[inline]
    #[must_use]
    pub fn tile_mode(mut self, tile_mode: TileMode) -> Self {
        self.tile_mode = tile_mode;
        self
    }

    /// This gradient running out from `focal` in place of its center.
    #[inline]
    #[must_use]
    pub fn focal(mut self, focal: A) -> Self {
        self.focal = Some(focal);
        self
    }

    /// This gradient running out from a circle of `radius`, a fraction of the box's shortest
    /// side, in place of a point.
    #[inline]
    #[must_use]
    pub fn focal_radius(mut self, radius: f64) -> Self {
        self.focal_radius = Some(radius);
        self
    }
}

impl RadialGradient {
    /// Creates a radial gradient around the middle of the box. A radius of 0.5 reaches the
    /// nearest edges.
    #[inline]
    #[must_use]
    pub fn centered(radius: f64, ramp: impl Into<ColorRamp>) -> Self {
        Self::new(Alignment::CENTER, radius, ramp)
    }

    /// Linearly interpolate between two radial gradients. Colours and stops
    /// combine as in [`LinearGradient::lerp`], the radii never go below
    /// zero, and a missing focal radius counts as `0.0`.
    /// Non-finite geometry, negative input radii, and unrepresentable
    /// normalized circle values are rejected before paint-bounds resolution.
    ///
    /// A focal point on one side only moves to or from the other side's
    /// *center*, because a gradient without a focal point is focused on its
    /// center: the result at `t = 1` paints exactly like `b`. Lerping
    /// toward `Alignment(0, 0)` instead would jump whenever that center is
    /// anywhere else.
    #[inline]
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if !t.is_finite()
            || !valid_alignment(a.center)
            || !valid_alignment(b.center)
            || !valid_radius(a.radius)
            || !valid_radius(b.radius)
            || a.focal.is_some_and(|focal| !valid_alignment(focal))
            || b.focal.is_some_and(|focal| !valid_alignment(focal))
            || a.focal_radius.is_some_and(|radius| !valid_radius(radius))
            || b.focal_radius.is_some_and(|radius| !valid_radius(radius))
        {
            return None;
        }
        let center = lerp_alignment(a.center, b.center, t)?;
        let radius = lerp_radius(a.radius, b.radius, t)?;

        let focal = match (a.focal, b.focal) {
            (Some(a_focal), Some(b_focal)) => Some(lerp_alignment(a_focal, b_focal, t)?),
            (Some(a_focal), None) => Some(lerp_alignment(a_focal, b.center, t)?),
            (None, Some(b_focal)) => Some(lerp_alignment(a.center, b_focal, t)?),
            (None, None) => None,
        };
        let focal_radius = match (a.focal_radius, b.focal_radius) {
            (None, None) => None,
            (a_r, b_r) => Some(lerp_radius(a_r.unwrap_or(0.0), b_r.unwrap_or(0.0), t)?),
        };
        let a_focal = a.focal.unwrap_or(a.center);
        let b_focal = b.focal.unwrap_or(b.center);
        let mixed_focal = focal.unwrap_or(center);
        if distorted_span(
            a.center.x,
            a_focal.x,
            b.center.x,
            b_focal.x,
            mixed_focal.x - center.x,
            t,
        ) || distorted_span(
            a.center.y,
            a_focal.y,
            b.center.y,
            b_focal.y,
            mixed_focal.y - center.y,
            t,
        ) || !valid_normalized_circles(center, mixed_focal, radius, focal_radius.unwrap_or(0.0))
        {
            return None;
        }
        if focal.unwrap_or(center) == center
            && focal_radius.unwrap_or(0.0) == radius
            && radius != 0.0
        {
            return None;
        }
        Some(Self {
            center,
            radius,
            ramp: ColorRamp::lerp(&a.ramp, &b.ramp, t),
            tile_mode: if t < 0.5 { a.tile_mode } else { b.tile_mode },
            focal,
            focal_radius,
        })
    }
}

/// A gradient that sweeps through an arc of angles around a center point.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct SweepGradient<A: Copy = Alignment> {
    /// The center of the gradient.
    pub center: A,

    /// The colours from [`Self::start_angle`] to [`Self::end_angle`].
    pub ramp: ColorRamp,

    /// How this gradient should tile the plane beyond the region.
    pub tile_mode: TileMode,

    /// The angle in radians at which stop 0.0 of the gradient is placed.
    pub start_angle: f64,

    /// The angle in radians at which stop 1.0 of the gradient is placed.
    pub end_angle: f64,
}

impl<A: Copy> SweepGradient<A> {
    /// Creates a sweep gradient of one turn around `center`, clockwise from its right.
    #[inline]
    #[must_use]
    pub fn new(center: A, ramp: impl Into<ColorRamp>) -> Self {
        Self {
            center,
            ramp: ramp.into(),
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
        }
    }

    /// This gradient from `start` to `end`, in radians clockwise from the right.
    #[inline]
    #[must_use]
    pub fn angles(mut self, start: f64, end: f64) -> Self {
        self.start_angle = start;
        self.end_angle = end;
        self
    }

    /// This gradient tiled by `tile_mode` beyond its angles.
    #[inline]
    #[must_use]
    pub fn tile_mode(mut self, tile_mode: TileMode) -> Self {
        self.tile_mode = tile_mode;
        self
    }
}

impl SweepGradient {
    /// Creates a sweep gradient of one turn around the middle of the box.
    #[inline]
    #[must_use]
    pub fn centered(ramp: impl Into<ColorRamp>) -> Self {
        Self::new(Alignment::CENTER, ramp)
    }

    /// Linearly interpolate between two sweep gradients. Colours and stops
    /// combine as in [`LinearGradient::lerp`]; finite signed angles extrapolate.
    /// Returns `None` when the phase-reduced angle span cannot be represented
    /// by the renderer's `f32` angles, including a nonzero span lost to rounding.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "narrowing checks the renderer's angle representation before publication"
    )]
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if !t.is_finite()
            || !valid_alignment(a.center)
            || !valid_alignment(b.center)
            || !a.start_angle.is_finite()
            || !b.start_angle.is_finite()
            || !a.end_angle.is_finite()
            || !b.end_angle.is_finite()
        {
            return None;
        }
        let center = lerp_alignment(a.center, b.center, t)?;
        let start_angle = lerp_finite(a.start_angle, b.start_angle, t)?;
        let end_angle = lerp_finite(a.end_angle, b.end_angle, t)?;
        let span = end_angle - start_angle;
        let packed_span = packed_sweep_span(start_angle, end_angle)?;
        // A box dimension can round up from just above half the smallest f32
        // subnormal. Refuse centers impossible even at that scale; smaller
        // boxes can otherwise represent centers beyond the unit-box f32 range.
        let minimum_dimension = f64::from(f32::from_bits(1)) * 0.5;
        // Extrapolation must not amplify packing error into a changed angular
        // scale. Bounded interpolation and unchanged gradients retain the
        // renderer's existing small-span representation.
        if distorted_span(
            a.start_angle,
            a.end_angle,
            b.start_angle,
            b.end_angle,
            span,
            t,
        ) || ![center.x, center.y]
            .into_iter()
            .all(|value| ((value * 0.5 * minimum_dimension) as f32).is_finite())
            || (!(0.0..=1.0).contains(&t)
                && (a.start_angle != b.start_angle || a.end_angle != b.end_angle)
                && (f64::from(packed_span) - span).abs()
                    > span.abs().max(f64::from(packed_span).abs()) * f64::from(f32::EPSILON))
        {
            return None;
        }
        Some(Self {
            center,
            ramp: ColorRamp::lerp(&a.ramp, &b.ramp, t),
            tile_mode: if t < 0.5 { a.tile_mode } else { b.tile_mode },
            start_angle,
            end_angle,
        })
    }
}

fn valid_alignment(value: Alignment) -> bool {
    value.x.is_finite() && value.y.is_finite()
}

// Coordinate interpolation can distort a span under a large common translation.
// Compare independently interpolated spans, allowing rounding below the
// renderer's relative f32 precision rather than rejecting ordinary f64 noise.
fn distorted_span(a_start: f64, a_end: f64, b_start: f64, b_end: f64, mixed: f64, t: f64) -> bool {
    if !mixed.is_finite() {
        return true;
    }
    let Some((a, a_error)) = span_parts(a_end, a_start) else {
        return false;
    };
    let Some((b, b_error)) = span_parts(b_end, b_start) else {
        return false;
    };
    let Some((span, error)) = lerp_finite(a, b, t).zip(lerp_finite(a_error, b_error, t)) else {
        return true;
    };
    let span = span + error;
    !span.is_finite()
        || (span - mixed).abs() > span.abs().max(mixed.abs()) * f64::from(f32::EPSILON)
}

// Error-free TwoDiff decomposition: keep the low part when opposite large
// endpoint spans cancel, so their finite residual is not mistaken for zero.
fn span_parts(end: f64, start: f64) -> Option<(f64, f64)> {
    let span = end - start;
    if !span.is_finite() {
        return None;
    }
    let virtual_start = end - span;
    let virtual_end = span + virtual_start;
    Some((span, (end - virtual_end) + (virtual_start - start)))
}

fn valid_radius(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn valid_normalized_circles(
    center: Alignment,
    focal: Alignment,
    radius: f64,
    focal_radius: f64,
) -> bool {
    // Normalize relative to a unit paint box, using the engine's shared circle
    // scale. A raw radius above f32::MAX can still pack successfully. Actual
    // bounds remain engine checks.
    let positions = [center.x, center.y, focal.x, focal.y].map(|value| value.mul_add(0.5, 0.5));
    valid_circles(positions, radius, focal_radius, [1.0, 1.0])
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "validate normalized renderer packing"
)]
fn valid_circles(positions: [f64; 4], radius: f64, focal_radius: f64, bounds: [f64; 2]) -> bool {
    if !positions.into_iter().chain(bounds).all(f64::is_finite)
        || !valid_radius(radius)
        || !valid_radius(focal_radius)
        || (radius != 0.0
            && radius == focal_radius
            && positions[0] == positions[2]
            && positions[1] == positions[3])
    {
        return false;
    }
    let scale = positions.iter().fold(
        radius
            .max(focal_radius)
            .max(bounds[0].abs())
            .max(bounds[1].abs()),
        |scale, value| scale.max(value.abs()),
    );
    let scale = if scale == 0.0 { 1.0 } else { scale };
    let values = [
        positions[0] / scale,
        positions[1] / scale,
        radius / scale,
        positions[2] / scale,
        positions[3] / scale,
        focal_radius / scale,
        scale.recip(),
    ];
    if !values
        .into_iter()
        .all(|value| (value as f32).is_finite() && (value == 0.0 || value as f32 != 0.0))
    {
        return false;
    }
    let packed = values.map(|value| value as f32);
    if ![(bounds[0], packed[3]), (bounds[1], packed[4])]
        .into_iter()
        .all(|(dimension, focal)| {
            let normalized = dimension as f32 * packed[6];
            normalized.is_finite()
                && (dimension == 0.0 || (normalized != 0.0 && normalized - focal != -focal))
        })
    {
        return false;
    }
    let dx = packed[0] - packed[3];
    let dy = packed[1] - packed[4];
    let dr = packed[2] - packed[5];
    let quadratic = dx * dx + dy * dy - dr * dr;
    let native_dx = values[0] - values[3];
    let native_dy = values[1] - values[4];
    let native_dr = values[2] - values[5];
    let native_quadratic = native_dx * native_dx + native_dy * native_dy - native_dr * native_dr;
    if !quadratic.is_finite()
        || (native_quadratic == 0.0) != (quadratic == 0.0)
        || (native_quadratic > 0.0 && quadratic < 0.0)
        || (native_quadratic < 0.0 && quadratic > 0.0)
    {
        return false;
    }
    [(0, 3), (1, 4), (2, 5)].into_iter().all(|(outer, inner)| {
        values[outer] - values[inner] == 0.0 || packed[outer] - packed[inner] != 0.0
    })
}

/// The signed span of a sweep from `start` to `end` as the renderer packs it. It takes the
/// whole turns out of the start before narrowing: absolute angles can exceed `f32` while
/// their span remains representable. `None` for angles it refuses: one that is not finite,
/// and a span `f32` cannot hold or loses to rounding.
#[expect(
    clippy::cast_possible_truncation,
    reason = "narrowing checks the renderer's angle representation"
)]
fn packed_sweep_span(start: f64, end: f64) -> Option<f32> {
    let span = end - start;
    let phase = start.rem_euclid(std::f64::consts::TAU);
    let packed_end = (phase + span) as f32;
    let packed_span = packed_end - phase as f32;
    let representable =
        span.is_finite() && packed_span.is_finite() && (span == 0.0 || packed_span != 0.0);
    (start.is_finite() && end.is_finite() && representable).then_some(packed_span)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "validate bounds-local renderer packing"
)]
pub(crate) fn valid_bounds(
    gradient: &Gradient,
    rect: flui_foundation::geometry::Rect<f64>,
    bounds: flui_foundation::geometry::Rect<f64>,
) -> bool {
    let center = rect.center();
    let local = |alignment: Alignment| {
        [
            (center.x + alignment.x * (rect.width() / 2.0)) - bounds.left(),
            (center.y + alignment.y * (rect.height() / 2.0)) - bounds.top(),
        ]
    };
    match gradient {
        Gradient::Linear(linear) => valid_linear_bounds(linear, rect, bounds),
        Gradient::Radial(radial) => {
            let center = local(radial.center);
            let focal = local(radial.focal.unwrap_or(radial.center));
            let half_side = (rect.width() / 2.0).min(rect.height() / 2.0);
            valid_circles(
                [center[0], center[1], focal[0], focal[1]],
                radial.radius * half_side * 2.0,
                radial.focal_radius.unwrap_or(0.0) * half_side * 2.0,
                [bounds.width(), bounds.height()],
            )
        }
        Gradient::Sweep(sweep) => {
            packed_sweep_span(sweep.start_angle, sweep.end_angle).is_some()
                && local(sweep.center).into_iter().all(|value| {
                    value.is_finite()
                        && (value as f32).is_finite()
                        && (value == 0.0 || value as f32 != 0.0)
                })
        }
    }
}

// The decoration producer knows the real paint box, unlike interpolation.
fn valid_linear_bounds(
    gradient: &LinearGradient,
    rect: flui_foundation::geometry::Rect<f64>,
    bounds: flui_foundation::geometry::Rect<f64>,
) -> bool {
    let center = rect.center();
    let at = |alignment: Alignment| {
        [
            center.x + alignment.x * (rect.width() / 2.0),
            center.y + alignment.y * (rect.height() / 2.0),
        ]
    };
    let from = at(gradient.begin);
    let to = at(gradient.end);
    valid_resolved_linear_projection(
        [from[0] - bounds.left(), from[1] - bounds.top()],
        [to[0] - from[0], to[1] - from[1]],
        [bounds.width(), bounds.height()],
    )
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "validate renderer projection packing"
)]
fn valid_resolved_linear_projection(start: [f64; 2], delta: [f64; 2], bounds: [f64; 2]) -> bool {
    if !start.into_iter().chain(delta).all(f64::is_finite) {
        return false;
    }
    let scale = delta[0].abs().max(delta[1].abs());
    if scale == 0.0 {
        return true;
    }
    let normalized = delta.map(|value| value / scale);
    let norm = normalized[0] * normalized[0] + normalized[1] * normalized[1];
    if scale <= 0.01 && scale * scale * norm <= 0.0001 {
        return true;
    }
    let [a, b] = normalized.map(|value| (value / norm) / scale);
    let c = -(start[0] * a + start[1] * b);
    let coefficients = [a, b, c];
    if !coefficients.into_iter().all(|value| {
        value.is_finite() && (value as f32).is_finite() && (value == 0.0 || value as f32 != 0.0)
    }) {
        return false;
    }
    let packed = coefficients.map(|value| value as f32);
    let bound = f64::from(packed[0]).abs() * f64::from(bounds[0] as f32)
        + f64::from(packed[1]).abs() * f64::from(bounds[1] as f32)
        + f64::from(packed[2]).abs();
    bound.is_finite() && bound <= f64::from(f32::MAX) * 0.5
}

fn lerp_radius(a: f64, b: f64, t: f64) -> Option<f64> {
    // Admitted radii are nonnegative, so subtraction cannot overflow.
    // Clamp negative infinity before checking the published radius.
    let value = (b - a).mul_add(t, a).max(0.0);
    valid_radius(value).then_some(value)
}

fn lerp_alignment(a: Alignment, b: Alignment, t: f64) -> Option<Alignment> {
    Some(Alignment::new(
        lerp_finite(a.x, b.x, t)?,
        lerp_finite(a.y, b.y, t)?,
    ))
}

fn lerp_finite(a: f64, b: f64, t: f64) -> Option<f64> {
    let value = if t == 0.0 || a == b {
        a
    } else if t == 1.0 {
        b
    } else {
        let span = b - a;
        if span.is_finite() {
            span.mul_add(t, a)
        } else {
            // Opposite finite extremes can overflow the subtraction even
            // though their weighted interpolation is representable.
            a * (1.0 - t) + b * t
        }
    };
    value.is_finite().then_some(value)
}
