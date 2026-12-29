//! Compile-fail test: a decoration takes no gradient whose anchors still follow the text direction
//! (ADR-0579 §2).

use flui_painting::styling::{BoxDecoration, Color, Gradient, LinearGradient};

fn main() {
    let fade = LinearGradient::along_text([Color::RED, Color::BLUE]);
    let _ = BoxDecoration::<f64>::with_gradient(Gradient::Linear(fade));
}
