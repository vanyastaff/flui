//! What the glyphs of a text are painted with (ADR-0509 §1).

use std::sync::Arc;

use flui_foundation::geometry::Lerp;

use crate::styling::{Color, Gradient, LinearGradient, RadialGradient, SweepGradient};

/// What the glyphs of a text are painted with, and its decorations that name no colour.
///
/// ```
/// use flui_painting::styling::{Color, LinearGradient};
/// use flui_painting::typography::{TextFill, TextStyle};
///
/// let sunrise = LinearGradient::horizontal(vec![Color::RED, Color::YELLOW]);
/// let heading = TextStyle::new().with_gradient(sunrise);
/// assert!(matches!(heading.fill, Some(TextFill::Gradient(_))));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum TextFill {
    /// One colour.
    Color(Color),
    /// A gradient laid over the box of the text it was set for: from the left of its leftmost
    /// line to the right of its rightmost, from the top of its first line to the bottom of its
    /// last.
    Gradient(Arc<Gradient>),
}

impl TextFill {
    /// The fill in one colour, for a reader that has room for no more: the colour of a flat
    /// one, and of a gradient the stop with the most opacity, the first of equals. `None` for a
    /// gradient of no colour.
    #[must_use]
    pub fn flat(&self) -> Option<Color> {
        match self {
            Self::Color(color) => Some(*color),
            Self::Gradient(gradient) => gradient.most_opaque_color(),
        }
    }
}

impl From<Color> for TextFill {
    fn from(color: Color) -> Self {
        Self::Color(color)
    }
}

impl From<Gradient> for TextFill {
    fn from(gradient: Gradient) -> Self {
        Self::Gradient(Arc::new(gradient))
    }
}

impl From<LinearGradient> for TextFill {
    fn from(gradient: LinearGradient) -> Self {
        Gradient::Linear(gradient).into()
    }
}

impl From<RadialGradient> for TextFill {
    fn from(gradient: RadialGradient) -> Self {
        Gradient::Radial(gradient).into()
    }
}

impl From<SweepGradient> for TextFill {
    fn from(gradient: SweepGradient) -> Self {
        Gradient::Sweep(gradient).into()
    }
}

/// Two colours and two gradients of one kind blend as themselves. A colour and a gradient blend
/// as that gradient whose every stop starts, or ends, in the colour. Gradients that do not
/// blend ([`Gradient::lerp`]) change over at the half.
impl Lerp for TextFill {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        let blend = |from: &Gradient, to: &Gradient| Gradient::lerp(from, to, t).map(Self::from);
        let blended = match (self, other) {
            (Self::Color(from), Self::Color(to)) => Some(Self::Color(from.lerp_to(to, t))),
            (Self::Gradient(from), Self::Gradient(to)) => blend(from, to),
            (Self::Color(from), Self::Gradient(to)) => blend(&to.in_one_color(*from), to),
            (Self::Gradient(from), Self::Color(to)) => blend(from, &from.in_one_color(*to)),
        };
        blended.unwrap_or_else(|| if t < 0.5 { self } else { other }.clone())
    }
}
