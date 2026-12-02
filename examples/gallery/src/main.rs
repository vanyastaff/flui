//! The gallery in a window.
//!
//! Run with: cargo run -p flui-gallery

use flui::app::AppConfig;
use flui::prelude::*;

fn main() -> Result<(), LaunchError> {
    Application::new()
        .config(AppConfig::new().title("FLUI Gallery").size(480, 800))
        .run(flui_gallery::Gallery::new())
}
