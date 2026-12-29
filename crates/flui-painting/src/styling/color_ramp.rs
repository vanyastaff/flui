//! The colours along a gradient.

use flui_foundation::ShortSort as _;
use std::sync::Arc;

use super::color::{Color, Oklab, linear_to_srgb, srgb_to_linear};

/// The space the colours of a [`ColorRamp`] blend in between two stops.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a renderer decodes each space, and a `_` arm would draw a new one wrong"
)]
pub enum GradientColorSpace {
    /// Oklab: equal steps along the ramp look equal, with no dark band between two hues (the
    /// default of CSS Color 4).
    #[default]
    Oklab,
    /// Light, in proportion to its amount.
    LinearSrgb,
    /// The encoded sRGB channels, as design tools blend them.
    Srgb,
}

impl GradientColorSpace {
    /// `color` as a blend in this space takes it: its components, multiplied by its alpha where
    /// `weighed` is premultiplied, and its alpha.
    pub(super) fn encoded(self, weighed: GradientAlpha, color: Color) -> [f32; 4] {
        let [red, green, blue, alpha] = color.to_rgba_f32_array();
        let components = match self {
            Self::Srgb => [red, green, blue],
            Self::LinearSrgb => [red, green, blue].map(srgb_to_linear),
            Self::Oklab => {
                let Oklab { l, a, b } = color.to_oklab();
                [l, a, b]
            }
        };
        let weight = match weighed {
            GradientAlpha::Premultiplied => alpha,
            GradientAlpha::Straight => 1.0,
        };
        let [first, second, third] = components.map(|component| component * weight);
        [first, second, third, alpha]
    }
}

/// Whether a stop's colour weighs in a blend by its alpha.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a colour weighs in a blend by its alpha or does not"
)]
pub enum GradientAlpha {
    /// It does: the ramp to a transparent stop keeps its colour as it fades.
    #[default]
    Premultiplied,
    /// It does not: the colour a transparent stop was written with shows on the way to it.
    Straight,
}

/// A colour and where along a gradient it stands.
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(clippy::exhaustive_structs, reason = "a stop is a colour at a place")]
pub struct ColorStop {
    /// Where, from 0 at the gradient's start to 1 at its end.
    pub at: f64,
    /// The colour there.
    pub color: Color,
}

/// The colours along a gradient: one or more, each at a place from 0 to 1 that is not before the
/// one of the colour before it, and how they blend in between.
///
/// No place is refused. They are put in order as CSS Images 4 puts them, one before its
/// predecessor's, or not a number, moving to its predecessor's; and one outside `0.0..=1.0`, where
/// CSS lets a stop stand, moves to the nearer end. Two colours at one place are a hard edge. Beyond
/// the first and the last stop the ramp has their colours. A draw takes up to 4096 stops and is
/// refused with more.
///
/// Clones share the stops, so painting a gradient copies none.
///
/// ```
/// use flui_painting::styling::{Color, ColorRamp};
///
/// let even = ColorRamp::from([Color::RED, Color::WHITE, Color::BLUE]);
/// assert_eq!(even.color_at(0.5), Color::WHITE);
/// let placed = ColorRamp::from([(0.0, Color::RED), (0.2, Color::WHITE), (1.0, Color::BLUE)]);
/// assert_eq!(placed.color_at(0.2), Color::WHITE);
/// ```
///
/// An empty array does not compile (`tests/compile_fail/color_ramp_of_no_colors.rs`), and colours
/// counted at run time go through [`ColorRamp::try_even`] and [`ColorRamp::try_new`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "StoredRamp", into = "StoredRamp"))]
pub struct ColorRamp {
    /// One or more, in order.
    stops: Arc<[ColorStop]>,
    color_space: GradientColorSpace,
    alpha: GradientAlpha,
}

/// A gradient was given no colours.
#[derive(Copy, Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a gradient needs one colour or more")]
#[expect(clippy::exhaustive_structs, reason = "the error states one fact")]
pub struct EmptyColorRamp;

impl ColorRamp {
    /// Whether both blend their stops in one way.
    pub(crate) fn blends_as(&self, other: &Self) -> bool {
        self.color_space == other.color_space && self.alpha == other.alpha
    }

    /// The ramp of `stops`, blended in Oklab with premultiplied alpha.
    ///
    /// # Errors
    ///
    /// [`EmptyColorRamp`] where there is none.
    pub fn try_new(stops: impl IntoIterator<Item = ColorStop>) -> Result<Self, EmptyColorRamp> {
        let ramp = Self::in_order(stops);
        if ramp.stops.is_empty() {
            Err(EmptyColorRamp)
        } else {
            Ok(ramp)
        }
    }

    /// The ramp of `colors` at even steps from 0 to 1.
    ///
    /// # Errors
    ///
    /// [`EmptyColorRamp`] where there is none.
    pub fn try_even<Colors>(colors: Colors) -> Result<Self, EmptyColorRamp>
    where
        Colors: IntoIterator<Item = Color, IntoIter: ExactSizeIterator>,
    {
        Self::try_new(even(colors.into_iter()))
    }

    /// The ramp of `stops`, which the caller knows to be one or more.
    fn in_order(stops: impl IntoIterator<Item = ColorStop>) -> Self {
        let mut last = 0.0;
        Self {
            stops: stops
                .into_iter()
                .map(|ColorStop { at, color }| {
                    // Of two numbers one of which is NaN, `min` and `max` answer the other.
                    last = at.max(last).min(1.0);
                    ColorStop { at: last, color }
                })
                .collect(),
            color_space: GradientColorSpace::default(),
            alpha: GradientAlpha::default(),
        }
    }

    /// This ramp blended in `space`.
    #[must_use]
    pub fn in_color_space(mut self, space: GradientColorSpace) -> Self {
        self.color_space = space;
        self
    }

    /// This ramp blended with `alpha`.
    #[must_use]
    pub fn in_alpha(mut self, alpha: GradientAlpha) -> Self {
        self.alpha = alpha;
        self
    }

    /// The stops, one or more, in their order along the gradient.
    #[must_use]
    pub fn stops(&self) -> &[ColorStop] {
        &self.stops
    }

    /// The space the colours blend in.
    #[must_use]
    pub fn color_space(&self) -> GradientColorSpace {
        self.color_space
    }

    /// Whether a colour weighs in a blend by its alpha.
    #[must_use]
    pub fn alpha(&self) -> GradientAlpha {
        self.alpha
    }

    /// The colour at `at`: that of a stop there, the last where several are.
    #[must_use]
    pub fn color_at(&self, at: f64) -> Color {
        self.sample(self.stops.partition_point(|stop| stop.at <= at), at)
    }

    /// The colour just before `at`: as [`Self::color_at`] but on a hard edge, whose first colour
    /// it is.
    fn color_before(&self, at: f64) -> Color {
        self.sample(self.stops.partition_point(|stop| stop.at < at), at)
    }

    /// The colour at `at`, where `before` stops stand before it.
    fn sample(&self, before: usize, at: f64) -> Color {
        let Some(from) = before.checked_sub(1).map(|last| self.stops[last]) else {
            return self.stops[0].color;
        };
        match self.stops.get(before) {
            Some(to) => self.blend(from.color, to.color, (at - from.at) / (to.at - from.at)),
            None => from.color,
        }
    }

    /// The colour `share` of the way from `from` to `to`, blended as between two stops of this
    /// ramp.
    fn blend(&self, from: Color, to: Color, share: f64) -> Color {
        if (self.color_space, self.alpha) == Default::default() {
            return Color::lerp(from, to, share);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a share from 0 to 1; f32 is the precision of colour arithmetic"
        )]
        let share = share.clamp(0.0, 1.0) as f32;
        if share == 0.0 {
            return from;
        }
        if share == 1.0 {
            return to;
        }
        let (start, end) = (self.encoded(from), self.encoded(to));
        let mixed =
            std::array::from_fn(|channel| start[channel] + (end[channel] - start[channel]) * share);
        self.decoded(mixed, from, to)
    }

    /// `color` as this ramp blends it: its components in the ramp's space, multiplied by its
    /// alpha where that is premultiplied, and its alpha. What a renderer interpolates.
    #[must_use]
    pub fn encoded(&self, color: Color) -> [f32; 4] {
        self.color_space.encoded(self.alpha, color)
    }

    /// The colour between `from` and `to` that is encoded as `mixed`, each channel clipped as
    /// [`Color::lerp`] clips it.
    fn decoded(&self, mixed: [f32; 4], from: Color, to: Color) -> Color {
        let [first, second, third, alpha] = mixed;
        let components = match self.alpha {
            GradientAlpha::Premultiplied if alpha > 0.0 => {
                [first, second, third].map(|component| component / alpha)
            }
            GradientAlpha::Premultiplied | GradientAlpha::Straight => [first, second, third],
        };
        let of_channels = |[red, green, blue]: [f32; 3]| {
            Color::clipped_between([red, green, blue, alpha], from, to)
        };
        match self.color_space {
            GradientColorSpace::Srgb => of_channels(components),
            GradientColorSpace::LinearSrgb => of_channels(components.map(linear_to_srgb)),
            GradientColorSpace::Oklab => {
                let [l, a, b] = components;
                Color::from_oklab_between(Oklab { l, a, b }, alpha, from, to)
            }
        }
    }

    /// The ramp `t` of the way from `a` to `b`: a stop wherever either has one, of the colours
    /// of both there, all blended as `a` is up to the middle and as `b` is from there.
    pub(crate) fn lerp(a: &Self, b: &Self, t: f64) -> Self {
        if a == b {
            return a.clone();
        }
        let blended_as = if t < 0.5 { a } else { b };
        let mut places: Vec<f64> = a
            .stops
            .iter()
            .chain(&*b.stops)
            .map(|stop| stop.at)
            .collect();
        places.sort_short_by(f64::total_cmp);
        places.dedup();
        let has_edge = |ramp: &Self, at: f64| {
            let there = |stop: &&ColorStop| stop.at == at;
            ramp.stops.iter().filter(there).count() > 1
        };
        let mut stops = Vec::with_capacity(places.len());
        for at in places {
            if has_edge(a, at) || has_edge(b, at) {
                let color = blended_as.blend(a.color_before(at), b.color_before(at), t);
                stops.push(ColorStop { at, color });
            }
            let color = blended_as.blend(a.color_at(at), b.color_at(at), t);
            stops.push(ColorStop { at, color });
        }
        blended_as.with_stops(stops.into())
    }

    /// The colour of the stop with the most opacity, the first of equals.
    pub(crate) fn most_opaque_color(&self) -> Color {
        let first = self.stops[0].color;
        self.stops.iter().fold(first, |most, stop| {
            if stop.color.opacity() > most.opacity() {
                stop.color
            } else {
                most
            }
        })
    }

    /// This ramp with the colour of every stop changed by `change`.
    pub(crate) fn map_colors(&self, change: impl Fn(Color) -> Color) -> Self {
        let changed = |&ColorStop { at, color }: &ColorStop| ColorStop {
            at,
            color: change(color),
        };
        self.with_stops(self.stops.iter().map(changed).collect())
    }

    /// `stops`, one or more in order, blended as this ramp's.
    fn with_stops(&self, stops: Arc<[ColorStop]>) -> Self {
        Self {
            stops,
            color_space: self.color_space,
            alpha: self.alpha,
        }
    }
}

/// `colors` at even steps from 0 to 1.
fn even(colors: impl ExactSizeIterator<Item = Color>) -> impl Iterator<Item = ColorStop> {
    let steps = colors.len().saturating_sub(1).max(1);
    colors.enumerate().map(move |(step, color)| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a count of colours is far below 2^53"
        )]
        let at = step as f64 / steps as f64;
        ColorStop { at, color }
    })
}

/// `colors` at even steps from 0 to 1.
impl<const N: usize> From<[Color; N]> for ColorRamp {
    fn from(colors: [Color; N]) -> Self {
        const { assert!(N > 0, "a gradient needs one colour or more") };
        Self::in_order(even(colors.into_iter()))
    }
}

/// Each colour at its place.
impl<const N: usize> From<[(f64, Color); N]> for ColorRamp {
    fn from(stops: [(f64, Color); N]) -> Self {
        const { assert!(N > 0, "a gradient needs one colour or more") };
        Self::in_order(stops.map(|(at, color)| ColorStop { at, color }))
    }
}

/// How a ramp is stored: as it is, and read back through [`ColorRamp::try_new`].
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename = "ColorRamp")]
struct StoredRamp {
    stops: Vec<ColorStop>,
    #[serde(default)]
    color_space: GradientColorSpace,
    #[serde(default)]
    alpha: GradientAlpha,
}

#[cfg(feature = "serde")]
impl TryFrom<StoredRamp> for ColorRamp {
    type Error = EmptyColorRamp;

    fn try_from(stored: StoredRamp) -> Result<Self, EmptyColorRamp> {
        let ramp = Self::try_new(stored.stops)?;
        Ok(ramp
            .in_color_space(stored.color_space)
            .in_alpha(stored.alpha))
    }
}

#[cfg(feature = "serde")]
impl From<ColorRamp> for StoredRamp {
    fn from(ramp: ColorRamp) -> Self {
        Self {
            stops: ramp.stops.to_vec(),
            color_space: ramp.color_space,
            alpha: ramp.alpha,
        }
    }
}
