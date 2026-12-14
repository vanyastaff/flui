//! A standard-range display carries no headroom.

fn main() {
    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    // A standard-range display takes no headroom.
    let _ = DisplayColor::Standard(ColorGamut::Srgb, Ok(Headroom::try_new(4.0).unwrap()));
}
