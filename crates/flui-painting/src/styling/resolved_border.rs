//! A border whose side widths are whole device pixels at one ratio (ADR-0425 §5).
//!
//! An authored [`Border`] has no paint and no insets: a painter or a layout resolves it at the
//! presentation's ratio first, so the band it paints and the inset a child is placed at are
//! one number, and the engine fits both edges of each band `width × ratio` pixels apart, but for the
//! sides of a border under a radius that differ where one is of dashes (ADR-0628).

use flui_foundation::geometry::{
    DevicePixelRatio, EdgeInsets, RRect, Radius, Rect, StrokeWidth, resolve_stroke_width,
};

use crate::display_list::BorderBand;
use crate::styling::{Border, BorderSide, BorderStyle, Color};

/// One side of a [`ResolvedBorder`]: the colour it paints and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedSide {
    pub(crate) color: Color,
    /// [`StrokeWidth::ZERO`] for a side that paints nothing.
    pub(crate) width: StrokeWidth,
    /// How much of the width lies outside the box, in logical pixels: a whole number of device
    /// pixels, as what is left inside is.
    outside: f64,
    pub(crate) style: BorderStyle,
}

impl ResolvedSide {
    const NONE: Self = Self {
        color: Color::TRANSPARENT,
        width: StrokeWidth::ZERO,
        outside: 0.0,
        style: BorderStyle::None,
    };

    /// A side paints when it has a style and a positive finite width; such a side takes at least one
    /// device pixel. A missing side, a side whose style is none and a side whose width is not
    /// positive paint nothing and inset nothing, as they did before widths were resolved.
    fn resolve(side: Option<BorderSide>, ratio: DevicePixelRatio) -> Self {
        match side {
            Some(side) if !side.style.is_none() && side.width > 0.0 && side.width.is_finite() => {
                let width = resolve_stroke_width(side.width, ratio);
                Self {
                    color: side.color,
                    width,
                    outside: outside(width, side.stroke_align, ratio),
                    style: side.style,
                }
            }
            _ => Self::NONE,
        }
    }

    /// The width in logical pixels.
    pub(crate) fn logical(self) -> f64 {
        self.width.get()
    }

    /// How much of the width lies outside the box.
    pub(crate) fn outside(self) -> f64 {
        self.outside
    }

    /// How much of the width lies inside the box, where it covers what is under it.
    pub(crate) fn inside(self) -> f64 {
        if self.outside == 0.0 {
            self.logical()
        } else {
            (self.logical() - self.outside).max(0.0)
        }
    }

    /// Whether the side paints a band.
    pub(crate) fn paints(self) -> bool {
        self.width.get() > 0.0
    }
}

/// The part of `width` that `align` puts outside the box, in whole device pixels: the nearest
/// number of them, and of a half the lower.
fn outside(width: StrokeWidth, align: f64, ratio: DevicePixelRatio) -> f64 {
    // Not a number is taken as inside, where a side stands by default.
    if align.is_nan() || align <= 0.0 {
        return 0.0;
    }
    if align >= 1.0 {
        return width.get();
    }
    let device = (width.get() * ratio.get()).round();
    let whole = (device * align - 0.5).ceil();
    if whole <= 0.0 {
        0.0
    } else if whole >= device {
        width.get()
    } else {
        whole / ratio.get()
    }
}

/// A [`Border`] resolved at one device pixel ratio: each side that paints is a whole number of
/// device pixels wide (ADR-0425 §5).
///
/// Made by [`Border::resolve`]. [`Self::insets`] is the inset a child of the bordered box is
/// placed at, and the decoration painters paint the same widths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedBorder {
    pub(crate) top: ResolvedSide,
    pub(crate) right: ResolvedSide,
    pub(crate) bottom: ResolvedSide,
    pub(crate) left: ResolvedSide,
    /// The authored width of a side with a style was not finite: the painters refuse the border, as the
    /// canvas refuses any draw whose geometry is not finite.
    pub(crate) non_finite: bool,
}

impl Border {
    /// This border at `ratio`: each side that paints takes [`resolve_stroke_width`] of its width,
    /// so a side of one logical pixel is one device pixel at 1.25, 1.5 and 1.75 and two at 2.
    #[must_use]
    pub fn resolve(&self, ratio: DevicePixelRatio) -> ResolvedBorder {
        ResolvedBorder {
            top: ResolvedSide::resolve(self.top, ratio),
            right: ResolvedSide::resolve(self.right, ratio),
            bottom: ResolvedSide::resolve(self.bottom, ratio),
            left: ResolvedSide::resolve(self.left, ratio),
            non_finite: [self.top, self.right, self.bottom, self.left]
                .into_iter()
                .flatten()
                .any(|side| !side.style.is_none() && !side.width.is_finite()),
        }
    }
}

impl ResolvedBorder {
    /// How far the band of each side reaches into the box, in logical pixels, and so where a child
    /// inset by the border starts: the width of a side, less what of it lies outside
    /// ([`BorderSide::stroke_align`]).
    #[must_use]
    pub fn insets(&self) -> EdgeInsets {
        EdgeInsets::new(
            self.top.inside(),
            self.right.inside(),
            self.bottom.inside(),
            self.left.inside(),
        )
    }

    /// The four sides, left, top, right, bottom.
    pub(crate) fn sides(&self) -> [ResolvedSide; 4] {
        [self.left, self.top, self.right, self.bottom]
    }

    /// Whether this border about `shape` is drawn as dashes or dots: a side that paints is of them,
    /// and the box has room for its sides beside each other. Where two of them lie on one another the
    /// band is drawn whole.
    pub(crate) fn is_broken(&self, shape: &RRect) -> bool {
        let [left, top, right, bottom] = self.sides();
        let is_styled = |side: ResolvedSide| side.paints() && !side.style.is_solid();
        if ![left, top, right, bottom].into_iter().any(is_styled) {
            return false;
        }
        let outer = self.outer_edge(shape).rect;
        let across = left.logical() + right.logical() < outer.width();
        let down = top.logical() + bottom.logical() < outer.height();
        // A side alone in its direction is as wide as it says, as a line under a box of no height.
        let is_upright = left.paints() || right.paints();
        (across || !(left.paints() && right.paints()))
            && (down || !(is_upright || top.paints() && bottom.paints()))
    }

    /// The one side every side equals, when all four are alike and paint.
    pub(crate) fn uniform_side(&self) -> Option<ResolvedSide> {
        let [left, top, right, bottom] = self.sides();
        (left == top && top == right && right == bottom && top.paints()).then_some(top)
    }

    /// The one colour every side that paints shares, when at least one side paints.
    pub(crate) fn shared_color(&self) -> Option<Color> {
        let mut painting = self.sides().into_iter().filter(|side| side.paints());
        let first = painting.next()?.color;
        painting.all(|side| side.color == first).then_some(first)
    }

    /// Whether two sides that meet in a corner paint in different colours.
    pub(crate) fn has_joint(&self) -> bool {
        let [left, top, right, bottom] = self.sides();
        [(left, top), (top, right), (right, bottom), (bottom, left)]
            .into_iter()
            .any(|(a, b)| a.paints() && b.paints() && a.color != b.color)
    }

    /// The band this border paints about `shape`, each side in its own colour.
    pub(crate) fn band(&self, shape: &RRect) -> BorderBand {
        let [left, top, right, bottom] = self.sides().map(ResolvedSide::logical);
        BorderBand::new(
            self.outer_edge(shape),
            EdgeInsets::new(top, right, bottom, left),
            self.sides().map(|side| side.color),
        )
    }

    /// The outer edge of the band this border paints about `shape`: each side moved out by what of
    /// its width lies outside the box, each round corner grown by the sides beside it. A square
    /// corner stays square.
    pub(crate) fn outer_edge(&self, shape: &RRect) -> RRect {
        let [left, top, right, bottom] = self.sides().map(ResolvedSide::outside);
        if [left, top, right, bottom] == [0.0; 4] {
            return *shape;
        }
        let grow = |radius: Radius<f64>, x: f64, y: f64| {
            if radius.x == 0.0 || radius.y == 0.0 {
                radius
            } else {
                Radius::new(radius.x + x, radius.y + y)
            }
        };
        RRect::from_rect_and_corners(
            Rect::from_ltrb(
                shape.rect.left() - left,
                shape.rect.top() - top,
                shape.rect.right() + right,
                shape.rect.bottom() + bottom,
            ),
            grow(shape.top_left, left, top),
            grow(shape.top_right, right, top),
            grow(shape.bottom_right, right, bottom),
            grow(shape.bottom_left, left, bottom),
        )
    }

    /// The inner edge of the band this border paints about `shape`: each side moved in by what of
    /// its width lies inside the box, each corner's radii shrunk by the sides beside it, to zero at
    /// least.
    /// A radius that is not a number stays one, so the draw it reaches is refused.
    pub(crate) fn inner_edge(&self, shape: &RRect) -> RRect {
        let [left, top, right, bottom] = self.sides().map(ResolvedSide::inside);
        let shrink = |radius: Radius<f64>, x: f64, y: f64| {
            let axis = |radius: f64, width: f64| {
                let left_over = radius - width;
                if left_over < 0.0 { 0.0 } else { left_over }
            };
            Radius::new(axis(radius.x, x), axis(radius.y, y))
        };
        RRect::from_rect_and_corners(
            Rect::from_ltrb(
                shape.rect.left() + left,
                shape.rect.top() + top,
                shape.rect.right() - right,
                shape.rect.bottom() - bottom,
            ),
            shrink(shape.top_left, left, top),
            shrink(shape.top_right, right, top),
            shrink(shape.bottom_right, right, bottom),
            shrink(shape.bottom_left, left, bottom),
        )
    }
}
