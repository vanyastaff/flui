//! The showcase screens in a window.
//!
//! Run with: `cargo run -p flui-showcase -- <pulse|trips|home|hero>` (Pulse when none is named).

use flui::app::AppConfig;
use flui::prelude::*;
use flui_showcase::{ScreenSize, hero, home, pulse, trips};

fn main() -> Result<(), LaunchError> {
    let screen = std::env::args().nth(1);
    let (title, size, root): (&str, ScreenSize, BoxedView) = match screen.as_deref() {
        Some("trips") => ("Trips", trips::SIZE, trips::Trips.boxed()),
        Some("home") => ("Home", home::SIZE, home::Home.boxed()),
        Some("hero") => ("FLUI", hero::SIZE, hero::Hero.boxed()),
        _ => ("Pulse", pulse::SIZE, pulse::Pulse.boxed()),
    };
    Application::new()
        .config(AppConfig::new().title(title).size(size.width, size.height))
        .run(root)
}
