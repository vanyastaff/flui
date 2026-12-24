//! Compile-fail test: a filter's lengths and a colour adjustment's amounts are
//! typed (ADR-0447 §8), so a raw float, which may be NaN, builds none of them.

use flui_painting::paint::{ColorAdjustment, ImageFilter, TileMode};

fn main() {
    let _blur = ImageFilter::blur(4.0);
    let _literal = ImageFilter::Blur {
        sigma_x: 4.0_f64,
        sigma_y: 4.0_f64,
        tile_mode: TileMode::Decal,
    };
    let _grayscale = ColorAdjustment::Grayscale(0.5);
}
