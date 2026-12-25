//! The gallery the driver's input scenarios act on (`crates/flui-driver/tests/apps/controls.rs`)
//! as an application of the root package, which `flui build web` takes. The nightly web lane plays
//! the `web-input` scenario on its page, in Chrome.
//!
//! Build with: flui build web --example scenario_page --output target/scenario-page

#[path = "../crates/flui-driver/tests/apps/controls.rs"]
mod controls;

fn main() -> Result<(), flui::prelude::LaunchError> {
    flui::prelude::run_app(controls::Controls)
}
