//! The gallery in a window.
//!
//! Run with: cargo run -p flui-gallery

use flui::app::{AppConfig, decode_window_icon};
use flui::prelude::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let icon = decode_window_icon(include_bytes!("../../../assets/brand/flui.ico"))?;
    let config = AppConfig::new()
        .title("FLUI Gallery")
        .size(480, 800)
        .icon(icon);
    Application::new()
        .config(config)
        .run(flui_gallery::Gallery::new())?;
    Ok(())
}
