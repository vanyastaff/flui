//! The text styles and surfaces the screens share.

use flui::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration};
use flui::painting::typography::{FontWeight, SharedText, TextStyle};
use flui::prelude::*;

/// A line of text at `size` points in `color` and `weight`.
pub(crate) fn label(
    text: impl Into<SharedText>,
    size: f64,
    color: Color,
    weight: FontWeight,
) -> Text {
    Text::new(text).style(
        TextStyle::new()
            .with_font_size(size)
            .with_color(color)
            .with_font_weight(weight),
    )
}

/// A rounded surface of `color` with `radius` corners.
pub(crate) fn surface(color: Color, radius: f64) -> BoxDecoration {
    BoxDecoration::with_color(color).set_border_radius(Some(BorderRadius::circular(radius)))
}

/// A Material Icons glyph at `size` in `color`.
pub(crate) fn icon(code_point: u32, size: f64, color: Color) -> Icon {
    Icon::new(IconData::new(code_point).with_font_family("Material Icons"))
        .size(size)
        .color(color)
}
