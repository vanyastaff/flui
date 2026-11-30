//! Perf scenarios of a whole application: what the acceptance application
//! costs the way a user meets it, counted rather than timed (ADR-0396 §5).
//!
//! The application is `tests/fixtures/acceptance_app/`, the notes app every
//! platform builds and runs, mounted with no agent
//! ([`Tester::mount_unobserved`]) in the window its own rows use. Its frames
//! are the UI thread's: build, layout, paint recording, semantics and the
//! scene's publication. Rasterization is the engine's.
//!
//! The scenarios here need no aim: the start, from the first frame to the
//! loaded Home screen, and a frame of the settled application with nothing to
//! do. The scenarios that act on a screen (open a note, edit its title, toggle
//! compact rows, scroll the list, push and pop Settings) wait for a tester
//! with no agent to aim its gestures (docs/gaps.md).
//!
//! The counts are held to one file per scenario in `perf/baseline/` as
//! `FLUI_PERF_BASELINE` says; `flui_testing::perf::BLESS_COMMAND` and
//! `docs/testing.md` ("Phase counters and the perf baseline") say how CI checks
//! and blesses them.
//!
//! A target of its own, not a module of `tests/main.rs`: it installs the
//! kit's counting global allocator and reads the environment.

// A scenario's `perf::Held` writes a bless when it drops; `let _ =` would
// drop it before the scenario's assertions run.
#![deny(let_underscore_drop)]

#[path = "fixtures/acceptance_app/app.rs"]
#[expect(
    dead_code,
    reason = "the fixture's test seams (faults, planters, counters) serve its own rows, not these scenarios"
)]
mod app;

use flui::widgets::SizedBox;
use flui_testing::heap::CountingAllocator;
use flui_testing::perf::Baselines;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_testing::storage::MemoryStorage;

use crate::app::{AcceptanceApp, Faults};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &["app_idle_frame", "app_start"];

/// The window the application's own rows run it in (the fixture's `testing.rs`,
/// which drives it through the window's agent and so is not a module here).
const WIDTH: u32 = 640;
const HEIGHT: u32 = 720;

/// This target's baseline files.
fn baselines() -> Baselines {
    Baselines::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/baseline"),
        SCENARIOS,
    )
}

/// The directory holds a file for each scenario of [`SCENARIOS`] and no other,
/// and each one parses.
#[test]
fn every_baseline_file_is_a_scenario() {
    baselines().assert_files_are_scenarios();
}

/// A window of the application's size over fresh storage, as a first launch
/// finds it.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(WIDTH, HEIGHT)).storage(MemoryStorage::new())
}

/// The application's start: its root replaces an empty one, and frames run
/// until nothing keeps it busy, through Loading, the load of the notes and of
/// the session, to the Home screen with its list. The tree it settles in is
/// held as work, by its elements and render objects.
#[test]
fn perf_the_application_starts_to_its_home_screen() {
    let mut t = Tester::mount_unobserved(SizedBox::shrink(), window());
    let app = AcceptanceApp::new(Faults::NONE);
    let cost = t.measure(|t| {
        t.replace_root(app);
        t.settle();
    });
    let frame = t.frame();
    let work = [
        ("elements", frame.element_count() as u64),
        ("render_objects", frame.render_object_count() as u64),
    ];
    let _held = baselines().hold_measured("app_start", &work, &cost);
    assert!(
        work[0].1 > 100,
        "the start reaches the loaded Home screen, not the Loading screen alone"
    );
    t.finish();
}

/// A frame of the settled application with nothing changed: it builds, lays
/// out and paints nothing, and publishes nothing.
#[test]
fn perf_a_settled_application_frame_does_nothing() {
    let mut t = Tester::mount_unobserved(AcceptanceApp::new(Faults::NONE), window());
    t.settle();
    let cost = t.measure(|t| t.pump());
    let report = t.frame().report().clone();
    let _held = baselines().hold_measured("app_idle_frame", &report.counters(), &cost);
    assert_eq!(report.build.elements_built, 0, "nothing is built");
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    assert_eq!(report.pipeline.nodes_painted, 0, "nothing is painted");
    t.finish();
}
