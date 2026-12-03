//! The acceptance application in a window, for native runs.
//!
//! Run with `cargo run --example acceptance_app --features material,serde`. The
//! application and its headless rows live in `tests/fixtures/acceptance_app/`;
//! `acceptance_app_faults` runs it with an injected fault.
//!
//! `-- --page dashboard` opens the dashboard instead of the notes, with
//! `--rows N` orders and messages (300 by default, from 1 to 100 000). An
//! argument it does not take, or a row count out of range, exits with code 2
//! before a window opens.

#[path = "../tests/fixtures/acceptance_app/app.rs"]
#[allow(
    dead_code,
    reason = "the launcher runs the application; the headless rows use the rest"
)]
mod app;

#[path = "../tests/fixtures/acceptance_app/dashboard.rs"]
#[allow(
    dead_code,
    reason = "the launcher runs the dashboard; the perf scenarios use the rest"
)]
mod dashboard;

use dashboard::{DashboardApp, Rows};

/// The page the window opens on.
enum Page {
    Notes,
    Dashboard(Rows),
}

/// The page the arguments name, or why they name none.
fn page(mut args: impl Iterator<Item = String>) -> Result<Page, String> {
    let mut dashboard = false;
    let mut rows = Rows::DEFAULT;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} takes a value"));
        match arg.as_str() {
            "--page" => match value()?.as_str() {
                "notes" => dashboard = false,
                "dashboard" => dashboard = true,
                other => {
                    return Err(format!(
                        "--page {other:?}: the pages are notes and dashboard"
                    ));
                }
            },
            "--rows" => {
                rows = value()?
                    .parse::<Rows>()
                    .map_err(|error| format!("--rows: {error}"))?;
            }
            other => {
                return Err(format!(
                    "{other:?} is not an argument; use --page and --rows"
                ));
            }
        }
    }
    Ok(if dashboard {
        Page::Dashboard(rows)
    } else {
        Page::Notes
    })
}

fn main() -> Result<(), flui::LaunchError> {
    let page = page(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("acceptance_app: {error}");
        std::process::exit(2);
    });
    match page {
        Page::Notes => app::launch().run(app::AcceptanceApp::new(app::Faults::NONE)),
        Page::Dashboard(rows) => dashboard::launch().run(DashboardApp::new(rows)),
    }
}
