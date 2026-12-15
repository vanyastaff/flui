//! The showcase screens in a window.
//!
//! Run with: `cargo run -p flui-showcase -- <pulse|trips|home|hero>`

use flui::app::AppConfig;
use flui::prelude::*;
use flui_showcase::{ScreenSize, pulse};

fn main() -> Result<(), LaunchError> {
    let screen = std::env::args()
        .nth(1)
        .unwrap_or_else(|| String::from("pulse"));
    let (title, size, root): (&str, ScreenSize, BoxedView) = match screen.as_str() {
        _ => ("Pulse", pulse::SIZE, pulse::Pulse.boxed()),
    };
    Application::new()
        .config(AppConfig::new().title(title).size(size.width, size.height))
        .run(root)
}
