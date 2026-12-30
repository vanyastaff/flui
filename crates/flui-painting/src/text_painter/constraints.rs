//! The box a text is laid out in.

use crate::text_layout::{TextLayoutError, error};

/// How wide and how high a text may be laid out, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TextConstraints {
    /// The least width of the box, however narrow the text is.
    pub min_width: f64,
    /// The width the lines are wrapped or cut at; infinite for none.
    pub max_width: f64,
    /// The greatest height; infinite for none. An ellipsis keeps the lines that end within
    /// it, and nothing else reads it: the text under another
    /// [`TextOverflow`](crate::typography::TextOverflow) runs past it.
    pub max_height: f64,
}

impl TextConstraints {
    /// A box between `min_width` and `max_width` wide, of any height.
    #[must_use]
    pub const fn of_width(min_width: f64, max_width: f64) -> Self {
        Self {
            min_width,
            max_width,
            max_height: f64::INFINITY,
        }
    }

    /// The same box, at most `max_height` high.
    #[must_use]
    pub const fn with_max_height(mut self, max_height: f64) -> Self {
        self.max_height = max_height;
        self
    }

    /// Whether a text laid out in this box is laid out in `other`.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        let same = |was: f64, is: f64| was == is || (was - is).abs() < f64::EPSILON;
        same(self.min_width, other.min_width)
            && same(self.max_width, other.max_width)
            && same(self.max_height, other.max_height)
    }

    /// The box as the shaper takes it.
    pub(super) fn shaped(&self) -> Result<ShapedBox, TextLayoutError> {
        let (min_width, max_width) = shaping_widths(self.min_width, self.max_width)?;
        Ok(ShapedBox {
            min_width,
            max_width,
            max_height: error::max_height(self.max_height)?,
        })
    }
}

/// The least and the greatest width of a box as the shaper takes them, `None` for no greatest.
pub(super) fn shaping_widths(
    min_width: f64,
    max_width: f64,
) -> Result<(f32, Option<f32>), TextLayoutError> {
    let min_width = error::width(min_width)?;
    let max_width = if max_width == f64::INFINITY {
        None
    } else {
        Some(error::width(max_width)?)
    };
    Ok((min_width, max_width))
}

/// [`TextConstraints`] in the shaper's numbers, `None` for no limit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapedBox {
    pub(super) min_width: f32,
    pub(super) max_width: Option<f32>,
    pub(super) max_height: Option<f32>,
}

impl ShapedBox {
    /// A box that ends no line and stretches none.
    pub(super) const UNBOUNDED: Self = Self {
        min_width: 0.0,
        max_width: None,
        max_height: None,
    };
}

/// How wide a text is whose lines reach `reach`, laid out at least `min_width` wide.
///
/// The shaper takes the least width as an `f32`, so lines that fill it reach that rounding, which
/// may be past the width itself: the text is as wide as the width asked.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the rounding `shaping_widths` gave the shaper, to know its reach by"
)]
pub(super) fn text_width(reach: f64, min_width: f64) -> f64 {
    if reach == f64::from(min_width as f32) {
        min_width
    } else {
        reach.max(min_width)
    }
}
