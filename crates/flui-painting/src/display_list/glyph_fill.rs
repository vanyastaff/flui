//! What a paragraph's glyphs are painted with where the display list draws them
//! (ADR-0509 §4).

use std::num::NonZeroU32;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use smallvec::SmallVec;

use crate::paint::Shader;
use crate::styling::{Color, Gradient, resolve_gradient, valid_bounds};
use crate::typography::TextFill;

/// The colour a text without a fill is drawn in.
pub(crate) const UNFILLED: Color = Color::BLACK;

/// The most stops a gradient draws a text with, as the engine takes of one draw.
const MAX_STOPS: usize = 4096;

/// What a paragraph, or a run of it, is painted with.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a reader of the display list answers for every fill a text is drawn with (ADR-0509 §4)"
)]
pub enum GlyphFill {
    /// One colour.
    Color(Color),
    /// A gradient, each glyph showing what of it lies under the glyph.
    Gradient(Arc<PlacedGradient>),
}

impl GlyphFill {
    /// `fill` over the text whose box is `bounds`, which a text without ink has none of. A
    /// gradient that cannot be drawn there is its [one colour](TextFill::flat).
    pub(crate) fn placed(fill: &TextFill, bounds: impl FnOnce() -> Option<Rect<f64>>) -> Self {
        let gradient = match fill {
            TextFill::Color(color) => return Self::Color(*color),
            TextFill::Gradient(gradient) => gradient,
        };
        bounds()
            .and_then(|bounds| PlacedGradient::try_new(gradient, bounds))
            .map(|placed| Self::Gradient(Arc::new(placed)))
            .or_else(|| fill.flat().map(Self::Color))
            .unwrap_or(Self::Color(UNFILLED))
    }

    /// The colour, where it is one.
    #[must_use]
    pub fn color(&self) -> Option<Color> {
        match self {
            Self::Color(color) => Some(*color),
            Self::Gradient(_) => None,
        }
    }

    /// The fill of a paragraph whose top-left is `by` further down than that of the text this
    /// one is laid over.
    pub(crate) fn raised(&self, by: f64) -> Self {
        let up = Offset::new(0.0, -by);
        match self {
            Self::Color(_) => self.clone(),
            Self::Gradient(placed) => Self::Gradient(Arc::new(PlacedGradient {
                shader: placed.shader_at(up),
                bounds: placed.bounds.translate_offset(up),
                flat: placed.flat,
            })),
        }
    }
}

impl From<Color> for GlyphFill {
    fn from(color: Color) -> Self {
        Self::Color(color)
    }
}

/// The place of a fill among those a paragraph's spans have of their own ([`PlacedFills`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnFill(NonZeroU32);

// Each run and each span of a paragraph holds one: four bytes, where a `GlyphFill` is 24.
const _: () = assert!(size_of::<Option<OwnFill>>() == 4);

impl OwnFill {
    /// The place `at`. No text holds 2^32 fills, which alone are 96 GiB.
    pub(crate) fn new(at: usize) -> Self {
        Self(NonZeroU32::MIN.saturating_add(u32::try_from(at).unwrap_or(u32::MAX)))
    }

    /// Its place, from 0.
    pub(crate) fn at(self) -> usize {
        self.0.get() as usize - 1
    }
}

/// What the spans of a paragraph are painted with that have a fill of their own, each fill
/// once: a run names its by the place.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlacedFills(SmallVec<[GlyphFill; 1]>);

impl PlacedFills {
    /// The fill `own` names.
    pub(crate) fn get(&self, own: OwnFill) -> Option<&GlyphFill> {
        self.0.get(own.at())
    }
}

impl FromIterator<GlyphFill> for PlacedFills {
    fn from_iter<I: IntoIterator<Item = GlyphFill>>(fills: I) -> Self {
        Self(fills.into_iter().collect())
    }
}

/// A gradient over the box of the text it fills, in the coordinates of its paragraph.
///
/// It can be drawn: its geometry is finite in the box, and its stops are in order, finite and
/// no more than one draw takes. Ink that leaves the box takes the colour of the nearest place
/// in it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedGradient {
    shader: Shader,
    bounds: Rect<f64>,
    flat: Color,
}

impl PlacedGradient {
    /// `gradient` over `bounds`; `None` where it cannot be drawn there.
    pub(crate) fn try_new(gradient: &Gradient, bounds: Rect<f64>) -> Option<Self> {
        let stops = gradient.stops().unwrap_or_default();
        if gradient.colors().len() > MAX_STOPS
            || !stops.iter().copied().all(f64::is_finite)
            || !bounds.is_finite()
            || !valid_bounds(gradient, bounds, bounds)
        {
            return None;
        }
        let flat = gradient.most_opaque_color()?;
        let shader = resolve_gradient(gradient, bounds);
        shader.check_stops().is_ok().then_some(Self {
            shader,
            bounds,
            flat,
        })
    }

    /// The gradient, its places in the paragraph's coordinates.
    #[must_use]
    pub fn shader(&self) -> &Shader {
        &self.shader
    }

    /// The box of the text it fills.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.bounds
    }

    /// The gradient in one colour, for a reader that has room for no more
    /// ([`TextFill::flat`]).
    #[must_use]
    pub fn flat(&self) -> Color {
        self.flat
    }

    /// The gradient, its places in a canvas the paragraph's top-left is at `offset` on.
    pub(crate) fn shader_at(&self, offset: Offset<f64>) -> Shader {
        let mut shader = self.shader.clone();
        let at = |place: &mut Offset<f64>| {
            *place = Offset::new(place.dx + offset.dx, place.dy + offset.dy);
        };
        match &mut shader {
            Shader::LinearGradient { from, to, .. } => {
                at(from);
                at(to);
            }
            Shader::RadialGradient { center, focal, .. } => {
                at(center);
                focal.as_mut().map(at);
            }
            Shader::SweepGradient { center, .. } => at(center),
            // `resolve_gradient` makes none of these.
            Shader::Solid { .. }
            | Shader::Image(_)
            | Shader::InColorSpace { .. }
            | Shader::Fragment(_) => {}
        }
        shader
    }
}
