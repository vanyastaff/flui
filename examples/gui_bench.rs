//! The acceptance application's dashboard for the gui-bench harness.
//!
//! Run with `cargo run --release --example gui_bench --features material,serde --
//! --scenario app|list --rows N`. The harness starts the binary with those arguments in a
//! 1280×800 window and reads pixels at fixed points; the page and its geometry are
//! `tests/fixtures/acceptance_app/gui_bench.rs`. An argument it does not take exits with code 2
//! and the usage before a window opens.

#[path = "../tests/fixtures/acceptance_app/dashboard.rs"]
#[allow(
    dead_code,
    reason = "the build uses the dashboard's data and its ticking task, not its page"
)]
mod dashboard;

#[path = "../tests/fixtures/acceptance_app/gui_bench.rs"]
#[allow(dead_code, reason = "the headless rows use the rest")]
mod gui_bench;

fn main() -> Result<(), flui::LaunchError> {
    let scenario = gui_bench::parse(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("gui_bench: {error}");
        eprintln!("usage: gui_bench {}", gui_bench::USAGE);
        std::process::exit(2);
    });
    eprintln!("gui_bench: {scenario:?}");
    gui_bench::launch(scenario).run(gui_bench::BenchApp::new(scenario))
}
