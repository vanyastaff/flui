//! Compile-fail test: a decoration that follows the text direction is neither painted nor blended
//! before `resolve` gives its sides a frame (ADR-0579 §3, §5).

use flui_foundation::geometry::Rect;
use flui_painting::Canvas;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};

fn main() {
    let logical = BoxDecoration::<f64, _>::directional();
    let mut canvas = Canvas::new();
    let rect = Rect::from_ltwh(0.0, 0.0, 10.0, 10.0);
    logical.paint(&mut canvas, rect, DecorationPaintOptions::default());
    let _ = BoxDecoration::lerp(&logical, &logical, 0.5);
}
