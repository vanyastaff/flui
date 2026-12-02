//! The colors, text styles and decorations of the spec, in FLUI's types.

use flui::geometry::{Offset, Radius};
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
};
use flui::painting::typography::{FontWeight, TextStyle};
use flui::prelude::*;

use crate::spec;

/// Returns a `0xrrggbb` color of the spec.
pub fn color(rgb: u32) -> Color {
    Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Returns a text of `size` px in `rgb` and `weight`.
pub fn text(content: impl Into<String>, size: f64, rgb: u32, weight: FontWeight) -> Text {
    Text::new(content).style(
        TextStyle::new()
            .with_font_size(size)
            .with_color(color(rgb))
            .with_font_weight(weight),
    )
}

/// White, for text and knobs over a color.
pub const WHITE: u32 = 0x00ff_ffff;

pub const REGULAR: FontWeight = FontWeight::NORMAL;
pub const SEMIBOLD: FontWeight = FontWeight::W600;
pub const BOLD: FontWeight = FontWeight::BOLD;

/// Returns a shadow of the spec.
pub fn shadow(s: spec::Shadow) -> BoxShadow {
    let rgb = color(s.color);
    BoxShadow::new(
        rgb.with_alpha((s.alpha * 255.0).round() as u8),
        Offset::new(f64::from(s.x), f64::from(s.y)),
        f64::from(s.blur),
        0.0,
    )
}

/// Returns a box filled with `rgb`, its corners rounded by `radius`.
pub fn filled(rgb: u32, radius: f64) -> BoxDecoration {
    let decoration = BoxDecoration::with_color(color(rgb));
    if radius > 0.0 {
        decoration.set_border_radius(Some(BorderRadius::circular(radius)))
    } else {
        decoration
    }
}

/// Returns the look of every card: white, rounded and with the card shadow.
pub fn card() -> BoxDecoration {
    filled(spec::CARD_BG, f64::from(spec::CARD_RADIUS))
        .set_box_shadow(Some(vec![shadow(spec::SHADOW_CARD)]))
}

/// Returns a 1 px border of `rgb` on every side.
pub fn border(rgb: u32) -> Border {
    Border::all(BorderSide::new(color(rgb), 1.0, BorderStyle::Solid))
}

/// Returns the top corners rounded by `radius`.
pub fn top_radius(radius: f64) -> BorderRadius {
    BorderRadius::top(Radius::circular(radius))
}

/// Returns the bottom corners rounded by `radius`.
pub fn bottom_radius(radius: f64) -> BorderRadius {
    BorderRadius::bottom(Radius::circular(radius))
}

/// Returns a box of `width` x `height` with `decoration`.
pub fn sized(width: f64, height: f64, decoration: BoxDecoration) -> Container {
    Container::new()
        .width(width)
        .height(height)
        .decoration(decoration)
}

/// Returns a circle of `size` in `rgb` with the `initials` centered in `font` px semibold white.
pub fn avatar(initials: &str, size: f64, font: f64, rgb: u32) -> Container {
    Container::new()
        .width(size)
        .height(size)
        .alignment(Alignment::CENTER)
        .decoration(filled(rgb, size / 2.0))
        .child(text(initials, font, WHITE, SEMIBOLD))
}

/// Returns a pill of `height` with `label` in 12 px semibold, `padding` px across.
pub fn pill(label: impl Into<String>, height: f64, padding: f64, bg: u32, fg: u32) -> Container {
    Container::new()
        .height(height)
        .padding(EdgeInsets::symmetric(0.0, padding))
        .decoration(filled(bg, height / 2.0))
        .child(Row::new((text(label, 12.0, fg, SEMIBOLD),)).main_axis_size(MainAxisSize::Min))
}

/// Returns `view` as it is, or, in the tuned edition (`GUI_BENCH_TUNED=1` in the environment),
/// under a `RepaintBoundary`, so a hover repaints its own row and not the page around it. The
/// plain edition leaves boundaries to the framework, as the suite's rule asks.
pub fn tuned(view: impl View) -> BoxedView {
    static TUNED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TUNED.get_or_init(|| std::env::var_os("GUI_BENCH_TUNED").is_some_and(|v| v == "1")) {
        RepaintBoundary::new().child(view).boxed()
    } else {
        view.boxed()
    }
}
