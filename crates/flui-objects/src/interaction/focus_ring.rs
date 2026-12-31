//! [`FocusRingStyle`] — the colors and widths of the keyboard focus
//! indicator, shared by the widget that outlines a box and the render
//! objects that outline a part of themselves.

use flui_foundation::geometry::{DevicePixelRatio, RRect, Rect};
use flui_painting::Canvas;
use flui_painting::paint::Paint;
use flui_painting::styling::DecorationPaintOptions;
use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, Color};

use crate::proxy::decorated_corners;

/// The colors and widths of a focus ring: two bands, `outer` the farther
/// from what is focused and `inner` against it.
///
/// Two contrasting bands keep the ring visible on any background: against a
/// dark surface the light band carries the contrast, against a light one the
/// dark band does. A width that is negative or not finite draws no band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusRingStyle {
    /// The band farther from what is focused.
    pub outer: Color,
    /// The band against what is focused.
    pub inner: Color,
    /// Width of the outer band, in logical pixels.
    pub outer_width: f64,
    /// Width of the inner band, in logical pixels.
    pub inner_width: f64,
}

impl FocusRingStyle {
    /// The style a ring uses when nothing names one: a 2 px black band and a
    /// 3 px white band inside it.
    ///
    /// The widths meet WCAG 2.2's focus appearance (2.4.13) on any fill: over
    /// a fill of one band's colour only the other band changes its pixels, so
    /// each band alone covers at least the area of a 2 px band along the
    /// control's edge, the least indicator WCAG's Understanding document
    /// accepts. The outer band lies on that edge; the inner one, inset by 2 px,
    /// needs 3 px to match it (the document's own figure for an inset line) on
    /// a control whose width and height add up to 34 px or more, which every
    /// control of at least the 24 by 24 px target size (2.5.8) does. Around a
    /// focused link both bands lie outside its glyphs, 5 px in all.
    pub const BUILT_IN: Self = Self {
        outer: Color::BLACK,
        inner: Color::WHITE,
        outer_width: 2.0,
        inner_width: 3.0,
    };

    /// The outer band's width as it paints: finite and positive, else zero.
    #[must_use]
    pub fn outer_band(&self) -> f64 {
        band(self.outer_width)
    }

    /// The inner band's width as it paints: finite and positive, else zero.
    #[must_use]
    pub fn inner_band(&self) -> f64 {
        band(self.inner_width)
    }

    /// Paints the ring just outside `rect`: the inner band against it and
    /// the outer band around that, so the ring covers nothing inside `rect`.
    pub(crate) fn paint_around(&self, canvas: &mut Canvas, rect: Rect<f64>) {
        let (inner, outer) = (self.inner_band(), self.outer_band());
        if inner > 0.0 {
            canvas.draw_drrect(
                RRect::from_rect(rect.expand(inner)),
                RRect::from_rect(rect),
                &Paint::fill(self.inner),
            );
        }
        if outer > 0.0 {
            canvas.draw_drrect(
                RRect::from_rect(rect.expand(inner + outer)),
                RRect::from_rect(rect.expand(inner)),
                &Paint::fill(self.outer),
            );
        }
    }

    /// The two bands as borders of a box, `(outer, inner)`, for a ring drawn
    /// inside the box it marks. The inner border is as wide as both bands;
    /// the outer one is drawn over its outer part.
    #[must_use]
    pub fn bands_inside(&self) -> (BoxDecoration, BoxDecoration) {
        let (outer, inner) = (self.outer_band(), self.inner_band());
        let inner = if inner > 0.0 {
            band_border(self.inner, outer + inner)
        } else {
            BoxDecoration::new()
        };
        (band_border(self.outer, outer), inner)
    }

    /// Paints the ring just inside `shape`, over what is already drawn
    /// there: the outer band along the edge and the inner band within it.
    pub(crate) fn paint_inside(&self, canvas: &mut Canvas, shape: RRect, ratio: DevicePixelRatio) {
        let (outer, inner) = self.bands_inside();
        let corners = decorated_corners(shape);
        for band in [inner, outer] {
            band.set_border_radius(corners).paint(
                canvas,
                shape.rect,
                ratio,
                DecorationPaintOptions::default(),
            );
        }
    }
}

impl Default for FocusRingStyle {
    fn default() -> Self {
        Self::BUILT_IN
    }
}

fn band(width: f64) -> f64 {
    if width.is_finite() && width > 0.0 {
        width
    } else {
        0.0
    }
}

/// A uniform `width` border in `color`, or no border for a zero width.
fn band_border(color: Color, width: f64) -> BoxDecoration {
    if width > 0.0 {
        BoxDecoration::new().set_border(Some(Border::all(BorderSide::new(
            color,
            width,
            BorderStyle::Solid,
        ))))
    } else {
        BoxDecoration::new()
    }
}
