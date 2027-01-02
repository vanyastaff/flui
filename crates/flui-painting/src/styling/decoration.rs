//! Decoration types for styling

// Re-export painting types that are commonly used with decorations
use super::lerp_retained::{ImageBlend, LerpRetained};
use crate::BoxFit;
use crate::paint::{ColorFilter, FilterQuality, ImageRepeat};
use crate::{
    Alignment, BoxShape,
    paint::Image,
    styling::{Border, BorderRadius, BorderRadiusExt, BoxShadow, Color, Gradient, Physical, Sides},
};
use flui_foundation::geometry::coordinate::{CoordinateSpace, NumericUnit};

/// An image to paint as part of a decoration.
///
/// Used within `BoxDecoration` to display images with specific fit, alignment,
/// repeat, and opacity settings.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct DecorationImage<A: Copy = Alignment> {
    /// The image to paint.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub image: Image,

    /// How to inscribe the image into the space allocated during layout.
    pub fit: Option<BoxFit>,

    /// How to align the image within its bounds.
    pub alignment: A,

    /// How to repeat the image.
    pub repeat: ImageRepeat,

    /// The opacity to apply to the image.
    ///
    /// 0.0 = fully transparent, 1.0 = fully opaque.
    pub opacity: f64,

    /// A color filter to apply to the image before painting it.
    pub color_filter: Option<ColorFilter>,

    /// The sampling quality used when scaling the image.
    #[cfg_attr(feature = "serde", serde(default))]
    pub filter_quality: FilterQuality,
}

impl DecorationImage {
    /// Creates a decoration image with default settings: no fit, centered,
    /// not repeated, fully opaque, no color filter, and low filter quality.
    #[must_use]
    #[inline]
    pub fn new(image: Image) -> Self {
        Self {
            image,
            fit: None,
            alignment: Alignment::CENTER,
            repeat: ImageRepeat::NoRepeat,
            opacity: 1.0,
            color_filter: None,
            filter_quality: FilterQuality::Low,
        }
    }
}

impl<A: Copy> DecorationImage<A> {
    /// Sets how to inscribe the image into the space allocated during layout.
    #[must_use]
    #[inline]
    pub fn with_fit(mut self, fit: BoxFit) -> Self {
        self.fit = Some(fit);
        self
    }

    /// Sets how to align the image within its bounds: by an [`Alignment`], or by an
    /// [`AlignmentDirectional`](crate::AlignmentDirectional) that a text direction is still to
    /// [`resolve`](Self::resolve).
    #[must_use]
    #[inline]
    pub fn with_alignment<B: Copy>(self, alignment: B) -> DecorationImage<B> {
        DecorationImage {
            image: self.image,
            fit: self.fit,
            alignment,
            repeat: self.repeat,
            opacity: self.opacity,
            color_filter: self.color_filter,
            filter_quality: self.filter_quality,
        }
    }

    /// Sets how to repeat the image.
    #[must_use]
    #[inline]
    pub const fn with_repeat(mut self, repeat: ImageRepeat) -> Self {
        self.repeat = repeat;
        self
    }

    /// Sets the opacity to apply to the image (0.0 = fully transparent,
    /// 1.0 = fully opaque).
    #[must_use]
    #[inline]
    pub const fn with_opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    /// Sets a color filter to apply to the image before painting it.
    #[must_use]
    #[inline]
    pub const fn with_color_filter(mut self, color_filter: ColorFilter) -> Self {
        self.color_filter = Some(color_filter);
        self
    }

    /// Sets the sampling quality used when scaling the image.
    #[must_use]
    #[inline]
    pub const fn with_filter_quality(mut self, filter_quality: FilterQuality) -> Self {
        self.filter_quality = filter_quality;
        self
    }
}

/// Base trait for decorations.
pub trait Decoration: std::fmt::Debug {
    /// Returns true if this decoration is complex enough that it might
    /// change its appearance when the size changes.
    #[inline]
    fn is_complex(&self) -> bool {
        false
    }

    /// Linearly interpolate between two decorations.
    fn lerp_decoration(a: &Self, b: &Self, t: f64) -> Option<Self>
    where
        Self: Sized;
}

/// The two parts of a [`BoxDecoration`] a control changes with its states: what
/// fills the box and the border over it, as one `Copy` value.
///
/// A field of a [`PaintSource`](crate::PaintSource) whose value is this lets a
/// decorated box read both at paint through one subscription.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a value written out by the control that resolved both of its parts"
)]
pub struct FillAndBorder {
    /// The colour the box is filled with, beneath an image; a gradient takes its place.
    pub fill: Color,
    /// The border drawn above the background, or none.
    pub border: Option<Border>,
}

/// Box decoration with borders, shadows, and gradients.
///
/// Generic over unit type `T` for full type safety.
///
/// # Construction
///
/// This type is `#[non_exhaustive]`: build it with [`BoxDecoration::new`] (or
/// one of the `with_*` constructors) and the `set_*` chain, never with a
/// struct literal. A decoration type tends to grow fields over time
/// (`shape`, a background blend mode and `image` all arrive after the
/// basics), and each one would otherwise be a source-breaking change for
/// every caller that spelled out the braces. Keeping construction on the
/// constructors is what lets a new field be additive.
///
/// # Examples
///
/// ```
/// use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};
///
/// // Simple colored box
/// let decoration = BoxDecoration::<f64>::with_color(Color::RED);
///
/// // Box with border and shadow
/// let decoration = BoxDecoration::<f64>::new()
///     .set_color(Some(Color::WHITE))
///     .set_border(Some(Border::all(BorderSide::new(
///         Color::BLACK,
///         2.0,
///         BorderStyle::Solid,
///     ))));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(bound(
        serialize = "T: serde::Serialize, S::Border<T>: serde::Serialize, \
                     S::BorderRadius: serde::Serialize, S::Anchor: serde::Serialize",
        deserialize = "T: serde::Deserialize<'de>, S::Border<T>: serde::Deserialize<'de>, \
                       S::BorderRadius: serde::Deserialize<'de>, \
                       S::Anchor: serde::Deserialize<'de>"
    ))
)]
#[non_exhaustive]
pub struct BoxDecoration<T: CoordinateSpace = f64, S: Sides = Physical> {
    /// The color to fill the box with.
    pub color: Option<Color>,

    /// An image to paint above the background color or gradient. After a
    /// [`lerp`](Self::lerp) it is the image the lerp published, and the images
    /// it blends are painted with it while this field holds that value: like
    /// the retained gradient, the blend is matched to the field by value.
    ///
    /// Boxed, as [`gradient`](Self::gradient) is: a decoration of a colour and a border is made for
    /// every row of a table, and the two inline would nearly double it.
    pub image: Option<Box<DecorationImage<S::Anchor>>>,

    /// A border to draw above the background.
    pub border: Option<S::Border<T>>,

    /// A gradient the border is drawn in, over the box as [`gradient`](Self::gradient) is.
    ///
    /// Every side of [`border`](Self::border) that is drawn is drawn in it, whatever its color;
    /// without a border it has no effect.
    #[cfg_attr(feature = "serde", serde(default))]
    pub border_gradient: Option<Box<Gradient<S::Anchor>>>,

    /// The border radius of the box.
    pub border_radius: Option<S::BorderRadius>,

    /// A list of shadows cast by the box.
    pub box_shadow: Option<Vec<BoxShadow<T>>>,

    /// A gradient to use when filling the box.
    ///
    /// If this is specified, `color` has no effect.
    pub gradient: Option<Box<Gradient<S::Anchor>>>,

    // What a lerp keeps beside the public fields it published (see
    // `LerpRetained`), boxed: the state is rare, and one pointer keeps every
    // other decoration its size.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "LerpRetained::serializes_nothing")
    )]
    pub(crate) lerp_retained: Option<Box<LerpRetained>>,

    /// The shape to fill the background, gradient, and image into, and
    /// to cast as the box shadow.
    ///
    /// If this is [`BoxShape::Circle`], `border_radius` is ignored (a
    /// warning is logged — at most once per process, since resolving the
    /// silhouette runs on every paint and every hit test — rather than
    /// asserting, so the fallback is observable in every build profile).
    /// The circle is inscribed in the shorter of the paint rect's two
    /// sides.
    ///
    /// The shape cannot be interpolated: `lerp` switches discretely at
    /// `t == 0.5`.
    ///
    /// `serde(default)` is load-bearing, not decoration: this field was
    /// added after the type was already serializable, so a payload
    /// written without it would otherwise fail to deserialize with a
    /// missing-field error. Deriving `Default` on [`BoxShape`] does not
    /// give serde that behaviour on its own.
    #[cfg_attr(feature = "serde", serde(default))]
    pub shape: BoxShape,
}

impl<T: CoordinateSpace, S: Sides> BoxDecoration<T, S> {
    /// If this decoration paints at most a solid rectangular background color
    /// (no image, border, border gradient, radius, shadow, gradient, retained
    /// lerp state, or circle shape), returns `Some(self.color)` so callers can
    /// store it inline without boxing a full 312-byte [`BoxDecoration`].
    #[must_use]
    pub const fn as_color_only(&self) -> Option<Option<Color>> {
        let Self {
            color,
            image,
            border,
            border_gradient,
            border_radius,
            box_shadow,
            gradient,
            lerp_retained,
            shape,
        } = self;
        if image.is_none()
            && border.is_none()
            && border_gradient.is_none()
            && border_radius.is_none()
            && box_shadow.is_none()
            && gradient.is_none()
            && lerp_retained.is_none()
            && matches!(shape, BoxShape::Rectangle)
        {
            Some(*color)
        } else {
            None
        }
    }

    /// A decoration of nothing.
    pub(super) const EMPTY: Self = Self {
        color: None,
        image: None,
        border: None,
        border_gradient: None,
        border_radius: None,
        box_shadow: None,
        gradient: None,
        lerp_retained: None,
        shape: BoxShape::Rectangle,
    };

    /// Creates a copy of this decoration with the given color.
    #[inline]
    #[must_use]
    pub const fn set_color(mut self, color: Option<Color>) -> Self {
        self.color = color;
        self
    }

    /// Creates a copy of this decoration with the given box shadow, whose offset is physical in
    /// either frame.
    #[inline]
    #[must_use]
    pub fn set_box_shadow(mut self, box_shadow: Option<Vec<BoxShadow<T>>>) -> Self {
        self.box_shadow = box_shadow;
        self
    }

    /// Creates a copy of this decoration with the given shape.
    #[inline]
    #[must_use]
    pub const fn set_shape(mut self, shape: BoxShape) -> Self {
        self.shape = shape;
        self
    }
}

impl<T: CoordinateSpace> BoxDecoration<T> {
    /// Creates a new box decoration.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self::EMPTY
    }

    /// Creates a box decoration with a color.
    #[inline]
    #[must_use]
    pub const fn with_color(color: Color) -> Self {
        Self {
            color: Some(color),
            image: None,
            border: None,
            border_gradient: None,
            border_radius: None,
            box_shadow: None,
            gradient: None,
            lerp_retained: None,
            shape: BoxShape::Rectangle,
        }
    }

    /// Creates a box decoration with a gradient.
    #[inline]
    #[must_use]
    pub fn with_gradient(gradient: Gradient) -> Self {
        Self {
            color: None,
            image: None,
            border: None,
            border_gradient: None,
            border_radius: None,
            box_shadow: None,
            gradient: Some(Box::new(gradient)),
            lerp_retained: None,
            shape: BoxShape::Rectangle,
        }
    }

    /// Creates a box decoration with an image.
    #[inline]
    #[must_use]
    pub fn with_image(image: DecorationImage) -> Self {
        Self {
            color: None,
            image: Some(Box::new(image)),
            border: None,
            border_gradient: None,
            border_radius: None,
            box_shadow: None,
            gradient: None,
            lerp_retained: None,
            shape: BoxShape::Rectangle,
        }
    }

    /// Creates a copy of this decoration with the given border.
    #[inline]
    #[must_use]
    pub const fn set_border(mut self, border: Option<Border<T>>) -> Self {
        self.border = border;
        self
    }

    /// Creates a copy of this decoration whose border is drawn in the given gradient.
    ///
    /// ```
    /// use flui_painting::Alignment;
    /// use flui_painting::styling::{
    ///     Border, BorderSide, BorderStyle, BoxDecoration, Color, Gradient, LinearGradient,
    /// };
    ///
    /// let side = BorderSide::new(Color::BLACK, 2.0, BorderStyle::Solid);
    /// let decoration = BoxDecoration::<f64>::new()
    ///     .set_border(Some(Border::all(side)))
    ///     .set_border_gradient(Some(Gradient::Linear(LinearGradient::new(
    ///         Alignment::TOP_LEFT,
    ///         Alignment::BOTTOM_RIGHT,
    ///         [Color::RED, Color::BLUE],
    ///     ))));
    /// ```
    #[inline]
    #[must_use]
    pub fn set_border_gradient(mut self, gradient: Option<Gradient>) -> Self {
        self.border_gradient = gradient.map(Box::new);
        self
    }

    /// Creates a copy of this decoration with the given border radius.
    #[inline]
    #[must_use]
    pub const fn set_border_radius(mut self, border_radius: Option<BorderRadius>) -> Self {
        self.border_radius = border_radius;
        self
    }

    /// The image layers a lerp blends, while [`image`](Self::image) equals the
    /// value the lerp published; any other value leaves the blend unused.
    fn image_blend(&self) -> Option<&ImageBlend> {
        self.lerp_retained
            .as_deref()?
            .image
            .as_ref()
            .filter(|blend| self.image.as_deref() == Some(&blend.published))
    }

    /// Creates a copy of this decoration with the given gradient.
    #[inline]
    #[must_use]
    pub fn set_gradient(mut self, gradient: Option<Gradient>) -> Self {
        self.gradient = gradient.map(Box::new);
        // The gradient fallback goes with the gradient; a stale image blend
        // goes too, so the new decoration does not carry it on.
        let live = self.image_blend().cloned();
        self.lerp_retained = LerpRetained::boxed(None, live);
        self
    }
}

impl<T: NumericUnit> BoxDecoration<T>
where
    T: std::ops::Mul<f64, Output = T>,
{
    /// Linearly interpolate between two box decorations.
    ///
    /// The exact endpoints return `a` and `b`, less an image blend their `image`
    /// no longer publishes; every endpoint drops such a blend. A paired gradient's geometry
    /// extrapolates with `t`; other fields clamp `t` to `0..=1`.
    /// Extrapolation retains a bounded endpoint for painting when the resolved
    /// geometry cannot be represented at the actual box size.
    /// A gradient whose other side is filled with a color alone starts, or ends, in that color at
    /// every stop, over what the gradient covers: a tiled-off or a cone gradient leaves the rest of the
    /// box bare. One of another kind passes through a single color half way, or through nothing where
    /// either may leave some of the box bare, as a radial one with an off-centre focal point may.
    /// A field set on only one side fades toward nothing: a lone
    /// color or gradient scales its alpha, a lone border, radius or shadow
    /// list scales its geometry (by `1 - t` for `a`'s, `t` for `b`'s). A lone gradient of a border goes
    /// to the one color of the other border as that of the fill does. Images
    /// crossfade: the result keeps `a`'s image layers at `1 - t` of their
    /// opacity and `b`'s at `t`, painted added together in a layer, so an
    /// opaque crossfade covers the box at every `t`. The same image on both
    /// sides is one layer, a lerped endpoint brings the layers it blends, and
    /// past four layers the weakest go and the kept ones take up their shares.
    /// `image` holds `b`'s own image as the blend paints it, or, when `b`'s image
    /// is in no layer (none, invisible or of NaN opacity), the strongest
    /// layer; with no layer at all (every image absent, invisible or of NaN
    /// opacity, or a NaN `t` between different images) it holds no image. The same image and live blend on both sides are kept as they
    /// are, whatever `t`. A layer's opacity is clamped to one before its share
    /// is taken. The shape is not interpolated and switches at `t = 0.5`.
    #[inline]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Self {
        if t == 0.0 || t == 1.0 {
            let mut endpoint = if t == 0.0 { a.clone() } else { b.clone() };
            endpoint.drop_stale_image_blend();
            return endpoint;
        }
        let gradient_t = t;
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 || t == 1.0 {
            let mut endpoint = if t == 0.0 { a.clone() } else { b.clone() };
            endpoint.drop_stale_image_blend();
            if let (Some(a_gradient), Some(b_gradient)) = (&a.gradient, &b.gradient)
                && let Some(mut gradient) = Gradient::lerp(a_gradient, b_gradient, gradient_t)
            {
                if let Some(bounded) = endpoint.gradient.as_deref() {
                    // Only geometry extrapolates. Keep the saturated endpoint's
                    // ramp instead of merging disjoint stop positions again.
                    *gradient.ramp_mut() = bounded.ramp().clone();
                    if &gradient != bounded {
                        let terminal = endpoint.terminal_gradient().unwrap_or(bounded);
                        let fallback = (gradient.clone(), terminal.clone());
                        LerpRetained::set_gradient(&mut endpoint.lerp_retained, Some(fallback));
                    }
                }
                endpoint.gradient = Some(Box::new(gradient));
            }
            return endpoint;
        }
        let (fade_a, fade_b) = (1.0 - t, t);

        let color = match (a.color, b.color) {
            (Some(a_color), Some(b_color)) => Some(Color::lerp(a_color, b_color, t)),
            (Some(color), None) => Some(scale_alpha(color, fade_a)),
            (None, Some(color)) => Some(scale_alpha(color, fade_b)),
            (None, None) => None,
        };
        let border = match (a.border, b.border) {
            (Some(a_border), Some(b_border)) => Some(Border::lerp(a_border, b_border, t)),
            (Some(border), None) => Some(scale_border(border, fade_a)),
            (None, Some(border)) => Some(scale_border(border, fade_b)),
            (None, None) => None,
        };
        let border_gradient = lerp_border_gradient(a, b, t);
        let zero = <BorderRadius as BorderRadiusExt>::ZERO;
        let border_radius = match (a.border_radius, b.border_radius) {
            (Some(a_radius), Some(b_radius)) => Some(BorderRadius::lerp(a_radius, b_radius, t)),
            (Some(radius), None) => Some(BorderRadius::lerp(radius, zero, t)),
            (None, Some(radius)) => Some(BorderRadius::lerp(zero, radius, t)),
            (None, None) => None,
        };
        let scale_shadows = |shadows: &[BoxShadow<T>], factor: f64| {
            shadows.iter().map(|shadow| shadow.scale(factor)).collect()
        };
        let box_shadow = match (&a.box_shadow, &b.box_shadow) {
            (Some(a_shadows), Some(b_shadows)) => {
                Some(BoxShadow::lerp_list(a_shadows, b_shadows, t))
            }
            (Some(shadows), None) => Some(scale_shadows(shadows, fade_a)),
            (None, Some(shadows)) => Some(scale_shadows(shadows, fade_b)),
            (None, None) => None,
        };
        let mix_gradient = |from: Option<&Gradient>, to: Option<&Gradient>| match (from, to) {
            (Some(a_grad), Some(b_grad)) => Gradient::lerp(a_grad, b_grad, gradient_t)
                .or_else(|| Gradient::lerp(a_grad, b_grad, t))
                .or_else(|| Gradient::through_one_color(a_grad, b_grad, t)),
            (Some(gradient), None) => (b.color)
                .and_then(|color| Gradient::lerp(gradient, &gradient.in_one_color(color), t))
                .or_else(|| Some(scale_gradient(gradient, fade_a))),
            (None, Some(gradient)) => (a.color)
                .and_then(|color| Gradient::lerp(&gradient.in_one_color(color), gradient, t))
                .or_else(|| Some(scale_gradient(gradient, fade_b))),
            (None, None) => None,
        };
        let gradient = mix_gradient(a.gradient.as_deref(), b.gradient.as_deref());
        let bounded = if a.gradient_fallback().is_some() || b.gradient_fallback().is_some() {
            mix_gradient(a.terminal_gradient(), b.terminal_gradient())
        } else {
            None
        };
        let (gradient, gradient_fallback) = match (gradient, bounded) {
            (Some(raw), Some(bounded)) if raw != bounded => {
                (Some(raw.clone()), Some((raw, bounded)))
            }
            (raw, bounded) => (raw.or(bounded), None),
        };

        // Images crossfade at constant coverage: each side's image layers keep
        // their share, `1 - t` of `a`'s and `t` of `b`'s, and paint adds them
        // up. The same image on both sides is one layer whose shares add back
        // to its own opacity, so it does not dim; the same image and live
        // blend on both sides are kept as they are, so no opacity drifts by
        // rounding.
        let (image, image_blend) = if a.image == b.image && a.image_blend() == b.image_blend() {
            (a.image.as_deref().cloned(), a.image_blend().cloned())
        } else {
            ImageBlend::mix(a.image_layers(), b.image_layers(), b.image.as_deref(), t)
        };
        // Not interpolatable: a discrete switch at the midpoint.
        let shape = if t < 0.5 { a.shape } else { b.shape };

        Self {
            color,
            image: image.map(Box::new),
            border,
            border_gradient: border_gradient.map(Box::new),
            border_radius,
            box_shadow,
            gradient: gradient.map(Box::new),
            lerp_retained: LerpRetained::boxed(gradient_fallback, image_blend),
            shape,
        }
    }

    /// Whether a [`lerp`](Self::lerp) between the two moves every field evenly, with no switch on the
    /// way: both have a color, a gradient, a gradient of the border and each side of a border or neither
    /// has, in the same shape, with gradients of one kind, tiling and color space, sides of one style and
    /// place, and as many shadows, on the same side of the edge. Corners and images may be on one side
    /// alone: they grow evenly from nothing.
    ///
    /// Between such decorations a lerp may start from one that itself moves, as another lerp does.
    ///
    /// ```
    /// use flui_painting::BoxShape;
    /// use flui_painting::styling::{BoxDecoration, Color};
    ///
    /// let red = BoxDecoration::<f64>::with_color(Color::RED);
    /// let blue = BoxDecoration::with_color(Color::BLUE);
    /// assert!(red.blends_evenly_with(&blue));
    /// assert!(!red.blends_evenly_with(&blue.set_shape(BoxShape::Circle)));
    /// ```
    #[must_use]
    pub fn blends_evenly_with(&self, other: &Self) -> bool {
        fn insets<T: CoordinateSpace>(of: &BoxDecoration<T>) -> impl Iterator<Item = bool> {
            of.box_shadow.iter().flatten().map(|shadow| shadow.inset)
        }
        let sides = |of: &Self| {
            let border = of.border?;
            let drawn = |side: Option<crate::styling::BorderSide<T>>| {
                side.map(|side| (side.style, side.stroke_align, side.width <= T::zero()))
            };
            Some([border.top, border.right, border.bottom, border.left].map(drawn))
        };
        let gradients =
            |own: &Option<Box<Gradient>>, other: &Option<Box<Gradient>>| match (own, other) {
                (Some(own), Some(other)) => own.blends_evenly_with(other),
                (None, None) => true,
                _ => false,
            };
        self.shape == other.shape
            && self.color.is_some() == other.color.is_some()
            && gradients(&self.gradient, &other.gradient)
            && gradients(&self.border_gradient, &other.border_gradient)
            && sides(self) == sides(other)
            && insets(self).eq(insets(other))
    }

    /// The images this decoration paints, each with its share folded into its
    /// opacity: a lerp's blend while [`image`](Self::image) is still the one
    /// the lerp published, else `image` alone.
    pub(crate) fn image_layers(&self) -> &[DecorationImage] {
        let own = self.image.as_deref().map_or(&[][..], std::slice::from_ref);
        self.image_blend()
            .map_or(own, |blend| blend.layers.as_slice())
    }

    /// Drops an image blend the public `image` no longer holds the published
    /// value of, so a decoration built from this one does not carry it on.
    fn drop_stale_image_blend(&mut self) {
        let gradient = self.gradient_fallback().cloned();
        let image = self.image_blend().cloned();
        self.lerp_retained = LerpRetained::boxed(gradient, image);
    }

    /// The raw gradient a lerp published and its bounded endpoint.
    pub(crate) fn gradient_fallback(&self) -> Option<&(Gradient, Gradient)> {
        self.lerp_retained.as_deref()?.gradient.as_ref()
    }

    /// Ignore retained state after direct replacement of the public gradient.
    fn terminal_gradient(&self) -> Option<&Gradient> {
        self.gradient.as_deref().map(|gradient| {
            self.gradient_fallback()
                .filter(|(raw, _)| raw == gradient)
                .map_or(gradient, |(_, bounded)| bounded)
        })
    }
}

/// The gradient of the border between `a` and `b`. One whose other side draws its border in a color
/// alone starts, or ends, in that color; one with no border there is as it is, on a border that
/// grows from nothing. Else it comes or goes half way.
fn lerp_border_gradient<T: NumericUnit>(
    a: &BoxDecoration<T>,
    b: &BoxDecoration<T>,
    t: f64,
) -> Option<Gradient> {
    let to_colors = |gradient: &Gradient, border: Option<Border<T>>, share: f64| {
        let drawn: Vec<Color> = border
            .iter()
            .flat_map(|border| [border.top, border.right, border.bottom, border.left])
            .flatten()
            .filter(|side| !side.style.is_none() && side.width > T::zero())
            .map(|side| side.color)
            .collect();
        match drawn[..] {
            [] => Some(gradient.clone()),
            [first, ref rest @ ..] if rest.iter().all(|color| *color == first) => {
                Gradient::lerp(gradient, &gradient.in_one_color(first), share)
            }
            _ => (share < 0.5).then(|| gradient.clone()),
        }
    };
    match (a.border_gradient.as_deref(), b.border_gradient.as_deref()) {
        (Some(from), Some(to)) => {
            Gradient::lerp(from, to, t).or_else(|| Gradient::through_one_color(from, to, t))
        }
        (Some(from), None) => to_colors(from, b.border, t),
        (None, Some(to)) => to_colors(to, a.border, 1.0 - t),
        (None, None) => None,
    }
}

/// Scale alpha without introducing a byte export boundary.
fn scale_alpha(color: Color, factor: f64) -> Color {
    color.with_opacity(f64::from(color.opacity()) * factor)
}

/// Every side's width scaled by `factor`.
fn scale_border<T>(border: Border<T>, factor: f64) -> Border<T>
where
    T: NumericUnit + std::ops::Mul<f64, Output = T>,
{
    let side = |side: Option<crate::styling::BorderSide<T>>| side.map(|s| s.scale(factor));
    Border::new(
        side(border.top),
        side(border.right),
        side(border.bottom),
        side(border.left),
    )
}

/// Every color's alpha scaled by `factor`.
fn scale_gradient(gradient: &Gradient, factor: f64) -> Gradient {
    let mut scaled = gradient.clone();
    let ramp = scaled.ramp_mut();
    *ramp = ramp.map_colors(|color| scale_alpha(color, factor));
    scaled
}

impl<T: CoordinateSpace> Default for BoxDecoration<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T: NumericUnit> Decoration for BoxDecoration<T>
where
    T: std::ops::Mul<f64, Output = T>,
{
    #[inline]
    fn is_complex(&self) -> bool {
        self.gradient.is_some() || self.border_gradient.is_some() || self.box_shadow.is_some()
    }

    #[inline]
    fn lerp_decoration(a: &Self, b: &Self, t: f64) -> Option<Self> {
        Some(BoxDecoration::lerp(a, b, t))
    }
}
