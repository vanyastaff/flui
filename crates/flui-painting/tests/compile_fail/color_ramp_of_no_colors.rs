//! Compile-fail test: a gradient holds one colour or more, so a ramp of an empty array does not
//! compile. Colours counted at run time go through `ColorRamp::try_even` and `ColorRamp::try_new`.

use flui_painting::styling::{Color, ColorRamp};

fn main() {
    let none: [Color; 0] = [];
    let _ramp = ColorRamp::from(none);
}
