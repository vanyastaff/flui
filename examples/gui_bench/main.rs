//! FLUI under gui-bench (<https://github.com/zortax/gui-bench>): the analytics workbench of its
//! shared spec (`spec.rs`, a copy of `apps/shared/dashboard.rs`), so fakeland's probes time FLUI
//! from input to pixels on the same layout as the other frameworks.
//!
//! The app follows the suite's rule (its `IDIOMS.md`): FLUI's own widgets, the documented
//! pattern (a `Signal` per value, created in `create_state` and read in `build` by the view that
//! shows it, a stateful view per part that hovers, `PartialEq` on a view made of data), framework
//! defaults, no caching of its own.
//! `flui-widgets` has no checkbox, switch or menu outside the Material catalog, whose look the
//! spec does not match, so those are built from boxes and gestures, as the suite does for egui
//! and Lorelei.
//!
//! Run with: `cargo run --release --example gui_bench -- --scenario app --rows 3000`

mod app;
#[allow(
    clippy::all,
    clippy::pedantic,
    dead_code,
    reason = "a copy of the suite's command line, kept as it is there"
)]
mod cli;
mod list;
mod orders;
mod overview;
mod sidebar;
#[allow(
    clippy::all,
    clippy::pedantic,
    dead_code,
    reason = "a copy of the suite's spec, kept as it is there"
)]
mod spec;
mod style;
mod topbar;

use flui::app::AppConfig;
use flui::prelude::*;

use crate::app::Dashboard;
pub(crate) use crate::app::{AppData, AppSignals};
use crate::cli::Scenario;

const NAME: &str = "flui-bench";

fn main() -> Result<(), LaunchError> {
    let scenario = cli::from_env(NAME);
    let config = AppConfig::new()
        .title(scenario.title())
        .size(spec::WINDOW.0 as u32, spec::WINDOW.1 as u32)
        .frame(flui::platform::WindowFrame::None);
    match scenario {
        Scenario::App { count } => Application::new().config(config).run(Dashboard { count }),
        Scenario::List { count } => Application::new()
            .config(config)
            .run(list::OrderList { count }),
    }
}
