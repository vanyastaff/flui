//! [`TableBorder`] — border specification for `Table`/`RenderTable`.
//!
//! Like [`Border`](crate::styling::Border), but with two additional interior
//! sides: the horizontal lines between rows and the vertical lines between
//! columns.
//!
//! [`TableBorder::border_radius`] rounds the outer border only when it is
//! uniform or its painted sides share one colour; see `TableBorder::paint`.

use crate::styling::{BorderRadius, BorderRadiusExt, BorderSide};

/// Border specification for a `Table`/`RenderTable`: four outer sides plus
/// two interior sides (between rows, between columns).
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct TableBorder {
    /// The top side of the outer border.
    pub top: BorderSide,

    /// The right side of the outer border.
    pub right: BorderSide,

    /// The bottom side of the outer border.
    pub bottom: BorderSide,

    /// The left side of the outer border.
    pub left: BorderSide,

    /// The interior side drawn between rows.
    pub horizontal_inside: BorderSide,

    /// The interior side drawn between columns.
    pub vertical_inside: BorderSide,

    /// Corner rounding for the outer border.
    ///
    /// Only takes effect when the outer border is uniform or its painted sides share one colour;
    /// an outer border of several colours paints square
    /// regardless. Defaults to [`BorderRadius::ZERO`] (square corners).
    pub border_radius: BorderRadius,
}

impl TableBorder {
    /// A border with every side set to [`BorderSide::NONE`] (no border drawn).
    pub const NONE: Self = Self {
        top: BorderSide::NONE,
        right: BorderSide::NONE,
        bottom: BorderSide::NONE,
        left: BorderSide::NONE,
        horizontal_inside: BorderSide::NONE,
        vertical_inside: BorderSide::NONE,
        border_radius: BorderRadius::ZERO,
    };

    /// Creates a border with explicit per-side styling.
    #[inline]
    #[must_use]
    pub const fn new(
        top: BorderSide,
        right: BorderSide,
        bottom: BorderSide,
        left: BorderSide,
        horizontal_inside: BorderSide,
        vertical_inside: BorderSide,
    ) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
            horizontal_inside,
            vertical_inside,
            border_radius: BorderRadius::ZERO,
        }
    }

    /// A uniform border: every side (outer and interior) uses `side`.
    #[inline]
    #[must_use]
    pub const fn all(side: BorderSide) -> Self {
        Self {
            top: side,
            right: side,
            bottom: side,
            left: side,
            horizontal_inside: side,
            vertical_inside: side,
            border_radius: BorderRadius::ZERO,
        }
    }

    /// A border where every outer side uses `outside` and every interior side
    /// uses `inside`.
    #[inline]
    #[must_use]
    pub const fn symmetric(inside: BorderSide, outside: BorderSide) -> Self {
        Self {
            top: outside,
            right: outside,
            bottom: outside,
            left: outside,
            horizontal_inside: inside,
            vertical_inside: inside,
            border_radius: BorderRadius::ZERO,
        }
    }

    /// Builder: round the outer border by `border_radius` (takes effect only
    /// when the outer border is uniform or of one colour; see [`Self::border_radius`]).
    #[must_use]
    pub const fn with_border_radius(mut self, border_radius: BorderRadius) -> Self {
        self.border_radius = border_radius;
        self
    }

    /// Whether every side (outer and interior) has an identical color, width,
    /// and style.
    #[must_use]
    pub fn is_uniform(&self) -> bool {
        let sides = [
            self.top,
            self.right,
            self.bottom,
            self.left,
            self.horizontal_inside,
            self.vertical_inside,
        ];
        sides.windows(2).all(|pair| {
            pair[0].color == pair[1].color
                && pair[0].width == pair[1].width
                && pair[0].style == pair[1].style
        })
    }

    /// The outer four sides (`top`/`right`/`bottom`/`left`) as a plain
    /// [`Border`](crate::styling::Border), for reuse by the shared
    /// outer-border paint routine (`TableBorder::paint`
    /// delegates the outer edge to the same uniform/non-uniform logic
    /// `BoxDecoration::paint`'s border already uses).
    #[must_use]
    pub fn outer_border(&self) -> crate::styling::Border {
        crate::styling::Border {
            top: Some(self.top),
            right: Some(self.right),
            bottom: Some(self.bottom),
            left: Some(self.left),
        }
    }
}

impl Default for TableBorder {
    /// All sides default to [`BorderSide::NONE`].
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}
