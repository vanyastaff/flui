//! Compile-fail test: the cells of a `ColorMatrix` are private (ADR-0447 §8),
//! so a matrix that may hold NaN has no literal.

use flui_painting::paint::ColorMatrix;

fn main() {
    let _literal = ColorMatrix { values: [0.0; 20] };
}
