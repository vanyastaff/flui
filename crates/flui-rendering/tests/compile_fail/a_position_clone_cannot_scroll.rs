//! A clone of a scroll position cannot scroll.

fn main() {
    let position = flui_rendering::view::ScrollPosition::fixed(0.0);
    position.set_pixels(10.0);
}
