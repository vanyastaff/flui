//! Border types for styling

use crate::styling::Color;
use flui_foundation::geometry::coordinate::{CoordinateSpace, NumericUnit};

/// Style of a border.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum BorderStyle {
    /// Draw the border as a solid line.
    #[default]
    Solid,

    /// Omit the border entirely.
    ///
    /// This is different from having a width of zero, as it affects
    /// how the border is rendered.
    None,

    /// Draw the border as dashes twice as long as it is wide, three times when it is thinner than
    /// three logical pixels, with gaps about as long. The gaps are fitted to the side, so a side
    /// ends as it begins, and a square corner is a whole dash. A side with no room for a gap is a
    /// solid line, and so is a border whose sides lie on one another, a round one of more than some
    /// thousands of dashes and a straight side of more than half a million.
    Dashed,

    /// Draw the border as round dots as wide as it is, with gaps about as long, fitted as those of
    /// [`Dashed`](Self::Dashed).
    Dotted,
}

impl BorderStyle {
    /// Returns true if this style is solid.
    #[inline]
    #[must_use]
    pub const fn is_solid(&self) -> bool {
        matches!(self, BorderStyle::Solid)
    }

    /// Returns true if this style is none.
    #[inline]
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, BorderStyle::None)
    }
}

/// A single side of a border.
///
/// Generic over unit type `T` for full type safety. Use `BorderSide`
/// for UI borders.
///
/// # Examples
///
/// ```
/// use flui_painting::styling::{BorderSide, BorderStyle, Color};
///
/// // Simple solid border
/// let side = BorderSide::new(Color::BLACK, 2.0, BorderStyle::Solid);
///
/// // A ring around the box that covers nothing of it
/// let side = BorderSide::new(Color::RED, 2.0, BorderStyle::Solid).with_stroke_align(1.0);
/// ```
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct BorderSide<T: CoordinateSpace = f64> {
    /// The color of this side of the border.
    pub color: Color,

    /// The width of this side of the border.
    pub width: T,

    /// The style of this side of the border.
    pub style: BorderStyle,

    /// The share of the width that lies outside the box: 0 for a side inside it, 0.5 for one
    /// centred on its edge, 1 for one around it. A number past either end is taken as that end.
    ///
    /// The part inside is a whole number of device pixels, and so is the part outside; of an odd
    /// width centred on the edge the extra pixel is inside. A child is inset by the part inside.
    ///
    /// The painters of a [`Border`](super::Border) and a [`TableBorder`](super::TableBorder) place
    /// each side so; a painter that draws a ring from one side by itself places it itself.
    pub stroke_align: f64,
}

impl<T: CoordinateSpace> BorderSide<T> {
    /// Creates a border side.
    ///
    /// # Arguments
    ///
    /// * `color` - The color of the border
    /// * `width` - The width of the border
    /// * `style` - The style of the border
    #[inline]
    pub const fn new(color: Color, width: T, style: BorderStyle) -> Self {
        Self {
            color,
            width,
            style,
            stroke_align: 0.0, // inside by default
        }
    }

    /// Creates a border side with no border.
    #[inline]
    #[must_use]
    pub fn none() -> Self {
        Self {
            color: Color::BLACK,
            width: T::zero(),
            style: BorderStyle::None,
            stroke_align: 0.0,
        }
    }

    /// Creates a copy of this border side with the given color.
    #[inline]
    #[must_use]
    pub const fn with_color(self, color: Color) -> Self {
        Self { color, ..self }
    }

    /// Creates a copy of this border side with the given width.
    #[inline]
    #[must_use]
    pub const fn with_width(self, width: T) -> Self {
        Self { width, ..self }
    }

    /// Creates a copy of this border side with the given style.
    #[inline]
    #[must_use]
    pub const fn with_style(self, style: BorderStyle) -> Self {
        Self { style, ..self }
    }

    /// Creates a copy of this border side with [`Self::stroke_align`] set.
    #[inline]
    #[must_use]
    pub const fn with_stroke_align(self, stroke_align: f64) -> Self {
        Self {
            stroke_align,
            ..self
        }
    }
}

impl BorderSide {
    /// A hairline border side (width = 0.0).
    ///
    /// This is the default border side, with black color.
    pub const HAIRLINE: Self = Self {
        color: Color::BLACK,
        width: 0.0,
        style: BorderStyle::Solid,
        stroke_align: 0.0,
    };

    /// A border side with no border.
    pub const NONE: Self = Self {
        color: Color::BLACK,
        width: 0.0,
        style: BorderStyle::None,
        stroke_align: 0.0,
    };

    /// Returns true if this border side is effectively visible.
    ///
    /// A border is visible if its style is not none and its width is greater than
    /// 0.
    #[inline]
    #[must_use]
    pub fn is_visible(&self) -> bool {
        !self.style.is_none() && self.width > 0.0
    }
}

impl<T: NumericUnit> BorderSide<T>
where
    T: std::ops::Mul<f64, Output = T>,
{
    /// Linearly interpolate between two border sides (`t` clamped to `0..=1`).
    ///
    /// Two styles that both draw change places half way. A `None` side takes part as its own color
    /// made fully transparent and the result has the style of the other, so a border fades
    /// in or out instead of vanishing at `t = 0.5`.
    #[inline]
    pub fn lerp(a: Self, b: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 {
            return a;
        }
        if t == 1.0 {
            return b;
        }
        // What is alike on both sides stays as it is, to the last bit.
        let width = if a.width == b.width {
            a.width
        } else {
            a.width * (1.0 - t) + b.width * t
        };
        if width < T::zero() {
            return Self::none();
        }
        // A side that is not drawn stands nowhere, and one that grows from it or shrinks to it stays
        // on its own side of the edge.
        let is_hidden = |side: &Self| side.width <= T::zero() || side.style.is_none();
        // Where a side of this share stands: past either end it is at that end.
        let share = |side: &Self| {
            if side.stroke_align.is_nan() {
                0.0
            } else {
                side.stroke_align.clamp(0.0, 1.0)
            }
        };
        let stroke_align = if is_hidden(&a) {
            b.stroke_align
        } else if is_hidden(&b) {
            a.stroke_align
        } else {
            share(&a) + (share(&b) - share(&a)) * t
        };
        #[expect(
            clippy::float_cmp,
            reason = "exact-equality shortcut for identical styles"
        )]
        if a.style == b.style && a.stroke_align == b.stroke_align {
            return Self {
                color: Color::lerp(a.color, b.color, t),
                width,
                style: a.style,
                stroke_align,
            };
        }
        let visible = |side: &Self| {
            if side.style.is_none() {
                side.color.with_alpha(0)
            } else {
                side.color
            }
        };
        let style = if is_hidden(&b) || (t < 0.5 && !is_hidden(&a)) {
            a.style
        } else {
            b.style
        };
        Self {
            color: Color::lerp(visible(&a), visible(&b), t),
            width,
            style,
            stroke_align,
        }
    }

    /// Scale the width of this border side by the given factor.
    #[inline]
    #[must_use]
    pub fn scale(&self, factor: f64) -> Self {
        Self {
            width: self.width * factor,
            ..*self
        }
    }
}

impl<T: CoordinateSpace> Default for BorderSide<T> {
    #[inline]
    fn default() -> Self {
        Self {
            color: Color::BLACK,
            width: T::zero(),
            style: BorderStyle::Solid,
            stroke_align: 0.0,
        }
    }
}

/// Physical position of a border side on a box.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum BorderPosition {
    /// Top side of the border
    Top,
    /// Right side of the border
    Right,
    /// Bottom side of the border
    Bottom,
    /// Left side of the border
    Left,
}

impl BorderPosition {
    /// Returns all border positions in order: Top, Right, Bottom, Left
    #[inline]
    #[must_use]
    pub const fn all() -> [Self; 4] {
        [Self::Top, Self::Right, Self::Bottom, Self::Left]
    }

    /// Returns true if this is a horizontal position (Top or Bottom)
    #[inline]
    #[must_use]
    pub const fn is_horizontal(&self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    /// Returns true if this is a vertical position (Left or Right)
    #[inline]
    #[must_use]
    pub const fn is_vertical(&self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}
