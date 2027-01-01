//! Perf scenarios of a whole application: what the acceptance application
//! costs the way a user meets it, counted rather than timed (ADR-0396 §5).
//!
//! The application is `tests/fixtures/acceptance_app/`, the notes app every
//! platform builds and runs, mounted with no agent
//! ([`Tester::mount_unobserved`]) in the window its own rows use. Its frames
//! are the UI thread's: build, layout, paint recording, semantics and the
//! scene's publication. Rasterization is the engine's.
//!
//! The scenarios are the start, from the first frame to the loaded Home
//! screen; a frame of the settled application with nothing to do; and the
//! steps a user takes from Home: open a note, type into its title, push and
//! pop Settings, toggle compact rows, and drag the notes list. A tester with no
//! agent resolves no locator, so a step aims at a render object it picks by a
//! value read off it ([`Frame::read_all`](flui_testing::frame::Frame::read_all),
//! ADR-0400 §4): the paragraph that shows a label, the one text field.
//!
//! The module `dashboard` holds the scenarios of the fixture's dashboard, a
//! screen that grows with its rows, in its own 1280×800 window; the module
//! `dashboard_startup` holds its start and its frame with nothing to do,
//! `dashboard_linear` its interactions whose work grows with its rows by what
//! they do, and `dashboard_flat` those whose work should not grow with them. The module `lazy_table`
//! holds the steps over a table that builds the rows in view.
//!
//! The counts are held to one file per scenario in `perf/baseline/` as
//! `FLUI_PERF_BASELINE` says; `flui_testing::perf::BLESS_COMMAND` and
//! `docs/testing.md` ("Phase counters and the perf baseline") say how CI checks
//! and blesses them.
//!
//! A target of its own, not a module of `tests/main.rs`: it installs the
//! kit's counting global allocator and reads the environment.

// A binary has one allocator, and with the feature it is the facade's, which counts nothing for a scenario.
#![cfg(not(feature = "heap-count"))]
// A scenario's `perf::BaselineHold` writes a bless when it drops; `let _ =` would
// drop it before the scenario's assertions run.
#![deny(let_underscore_drop)]

#[path = "fixtures/acceptance_app/app.rs"]
#[expect(
    dead_code,
    reason = "the fixture's test seams (faults, planters, counters) serve its own rows, not these scenarios"
)]
mod app;

use std::time::Duration;

use flui::geometry::Rect;
use flui::painting::typography::InlineSpan;
use flui::rendering::objects::{RenderEditable, RenderParagraph};
use flui::widgets::SizedBox;
use flui_platform::testing::MemoryStorage;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::heap::CountingAllocator;
use flui_testing::heap::sites::SiteProfiler;
use flui_testing::perf::{Baselines, MEASURED_STEPS, WindowMeasure};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::{Headless, TestWindow, Tester, UnobservedWindow, WindowSpec};

use crate::app::{AcceptanceApp, Faults};

#[path = "perf/cut_labels.rs"]
mod cut_labels;
#[path = "perf/dashboard.rs"]
mod dashboard;
#[path = "perf/dashboard_flat.rs"]
mod dashboard_flat;
#[path = "perf/dashboard_linear.rs"]
mod dashboard_linear;
#[path = "perf/dashboard_startup.rs"]
mod dashboard_startup;
#[path = "perf/lazy_table.rs"]
mod lazy_table;
#[path = "perf/resized_pages.rs"]
mod resized_pages;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "app_idle_frame",
    "app_open_note",
    "app_scroll_notes",
    "app_settings_close",
    "app_settings_open",
    "app_start",
    "app_toggle_compact",
    "app_type_title",
    "cut_labels",
    "dashboard_click_compare_1000",
    "dashboard_click_compare_300",
    "dashboard_click_compare_3000",
    "dashboard_click_filter_1000",
    "dashboard_click_filter_300",
    "dashboard_click_filter_3000",
    "dashboard_click_menu_1000",
    "dashboard_click_menu_300",
    "dashboard_click_menu_3000",
    "dashboard_click_sort_1000",
    "dashboard_click_sort_300",
    "dashboard_click_sort_3000",
    "dashboard_hover_nav_1000",
    "dashboard_hover_nav_300",
    "dashboard_hover_nav_3000",
    "dashboard_hover_row_1000",
    "dashboard_hover_row_300",
    "dashboard_hover_row_3000",
    "dashboard_idle_1000",
    "dashboard_idle_300",
    "dashboard_idle_3000",
    "dashboard_key_search_1000",
    "dashboard_key_search_300",
    "dashboard_key_search_3000",
    "dashboard_key_type_1000",
    "dashboard_key_type_300",
    "dashboard_key_type_3000",
    "dashboard_live_tick_1000",
    "dashboard_live_tick_300",
    "dashboard_live_tick_3000",
    "dashboard_messages_resize_1000",
    "dashboard_messages_resize_300",
    "dashboard_messages_resize_3000",
    "dashboard_mounted_1000",
    "dashboard_mounted_300",
    "dashboard_mounted_3000",
    "dashboard_page_messages_1000",
    "dashboard_page_messages_300",
    "dashboard_page_messages_3000",
    "dashboard_page_overview_1000",
    "dashboard_page_overview_300",
    "dashboard_page_overview_3000",
    "dashboard_reclaim_300",
    "dashboard_reclaim_3000",
    "dashboard_resize_1000",
    "dashboard_resize_300",
    "dashboard_resize_3000",
    "dashboard_scroll_screen_1000",
    "dashboard_scroll_screen_300",
    "dashboard_scroll_screen_3000",
    "dashboard_scroll_wheel_1000",
    "dashboard_scroll_wheel_300",
    "dashboard_scroll_wheel_3000",
    "dashboard_startup_1000",
    "dashboard_startup_300",
    "dashboard_startup_3000",
    "lazy_table_filter_300",
    "lazy_table_filter_3000",
    "lazy_table_returns_300",
    "lazy_table_returns_3000",
    "lazy_table_scroll_300",
    "lazy_table_scroll_3000",
    "resized_ideographs",
    "resized_links",
    "resized_words",
];

/// The window the application's own rows run it in (the fixture's `testing.rs`,
/// which drives it through the window's agent and so is not a module here).
const WIDTH: u32 = 640;
const HEIGHT: u32 = 720;

/// How far the scroll scenario drags, in logical pixels: most of the list's height.
const DRAG: f64 = 480.0;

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

/// Run `steps` in the scenario's measured window and return what they cost and did.
///
/// Built with flui-testing's `dhat` feature, the window also records the stack of every
/// allocation and prints the lines of FLUI code that asked most, after the scenario's name;
/// the whole profile lands in `target/dhat/<scenario>.json` for DHAT's viewer. That is where a
/// cost a baseline holds is traced to its source:
/// `cargo nextest run -p flui --features material,serde,flui-testing/dhat --test perf --no-capture`.
/// The counts are the same either way; without the feature nothing is recorded.
fn measured(
    t: &mut UnobservedTester,
    scenario: &str,
    steps: impl FnOnce(&mut UnobservedTester),
) -> WindowMeasure {
    let profiler = SiteProfiler::start(format!(
        "{}/target/dhat/{scenario}.json",
        env!("CARGO_MANIFEST_DIR")
    ));
    let window = t.measure(steps);
    if let Some(profiler) = profiler {
        match profiler.finish(MEASURED_STEPS) {
            Ok(sites) => println!("{scenario}: where the measured steps allocated\n{sites}"),
            Err(error) => eprintln!("{scenario}: {error}"),
        }
    }
    window
}

/// The tester every scenario drives: no agent, so its counts are the application's.
type UnobservedTester = Tester<Headless<UnobservedWindow>>;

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
    let window = measured(&mut t, "app_start", |t| {
        t.replace_root(app);
        t.settle();
    });
    let frame = t.frame();
    let work = [
        ("elements", frame.element_count() as u64),
        ("render_objects", frame.render_object_count() as u64),
    ];
    let _held = baselines().hold_measured("app_start", &work, &window.cost());
    assert!(
        work[0].1 > 100,
        "the start reaches the loaded Home screen, not the Loading screen alone"
    );
    t.finish();
}

/// A frame of the settled application with nothing changed: it builds, lays
/// out and paints nothing, publishes nothing and asks the heap for nothing.
#[test]
fn perf_a_settled_application_frame_does_nothing() {
    let mut t = Tester::mount_unobserved(AcceptanceApp::new(Faults::NONE), window());
    t.settle();
    let window = measured(&mut t, "app_idle_frame", |t| t.pump());
    let report = t.frame().report().clone();
    let _held = baselines().hold_measured("app_idle_frame", &report.counters(), &window.cost());
    assert_eq!(report.build.elements_built, 0, "nothing is built");
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    assert_eq!(report.pipeline.nodes_painted, 0, "nothing is painted");
    assert_eq!(
        window.cost().heap().allocations,
        0,
        "a frame with nothing to do asks the heap for nothing"
    );
    t.finish();
}

/// The paragraphs the frame lays out, in tree order, each with its rect in the window and its
/// text: how a tester with no agent finds what to aim at (ADR-0400 §4). A paragraph the frame
/// holds but has not laid out, under a page another covers, has no rect and is left out.
fn paragraphs(t: &mut UnobservedTester) -> Vec<(Rect, String)> {
    t.frame()
        .read_all::<RenderParagraph, String>(|paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(InlineSpan::to_plain_text)
                .to_string()
        })
        .into_iter()
        .filter_map(|(geometry, text)| Some((geometry.rect()?, text)))
        .collect::<Vec<(Rect, String)>>()
}

/// Whether a paragraph reading `text` is laid out inside the window. A row the list lays out
/// in its cache, past its viewport but inside the window, counts.
fn shows(t: &mut UnobservedTester, text: &str) -> bool {
    let window = Rect::from_ltwh(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT));
    paragraphs(t)
        .iter()
        .any(|(rect, shown)| shown == text && window.contains_rect(rect))
}

/// The centre of the paragraph that reads `text`. Of several, the last in tree order is taken:
/// the page on top of the router's stack is built after the pages it covers.
///
/// A scenario aims before its measured window opens: the read walks the render tree and copies
/// every paragraph's text, which is the test's work, not the application's.
fn aim(t: &mut UnobservedTester, text: &str) -> LogicalPoint {
    let rect = paragraphs(t)
        .into_iter()
        .filter(|(_, shown)| shown == text)
        .map(|(rect, _)| rect)
        .next_back()
        .unwrap_or_else(|| panic!("a paragraph reads {text:?}"));
    let centre = rect.center();
    LogicalPoint::new(centre.x, centre.y)
}

/// Tap `at`, then run until the application settles.
fn tap_and_settle(t: &mut UnobservedTester, at: LogicalPoint) {
    t.perform(&tap_at(at));
    t.settle();
}

/// Tap the paragraph that reads `text`, outside a measured window.
fn tap(t: &mut UnobservedTester, text: &str) {
    let at = aim(t, text);
    tap_and_settle(t, at);
}

/// The settled application on its Home screen.
fn settled_home() -> UnobservedTester {
    let mut t = Tester::mount_unobserved(AcceptanceApp::new(Faults::NONE), window());
    t.settle();
    assert!(shows(&mut t, "Compact rows: off"), "the start reaches Home");
    t
}

/// The work a step left the application in: the elements and render objects of its tree.
fn tree(t: &mut UnobservedTester) -> [(&'static str, u64); 2] {
    let frame = t.frame();
    [
        ("elements", frame.element_count() as u64),
        ("render_objects", frame.render_object_count() as u64),
    ]
}

/// A tap on a note's row on Home: the Note page is pushed over Home, its editor built with the
/// note's title as the draft, and the page's transition runs to its end.
#[test]
fn perf_a_note_opens_from_the_list() {
    let mut t = settled_home();
    let row = aim(&mut t, "Note 1");
    let window = measured(&mut t, "app_open_note", |t| tap_and_settle(t, row));
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_open_note", &work, &window.cost());
    assert!(shows(&mut t, "Editing note 1"), "the Note page is on top");
    t.finish();
}

/// Settings pushed over Home: the page is built and its transition runs to its end.
#[test]
fn perf_settings_opens_over_home() {
    let mut t = settled_home();
    let settings = aim(&mut t, "Settings");
    let window = measured(&mut t, "app_settings_open", |t| tap_and_settle(t, settings));
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_settings_open", &work, &window.cost());
    assert!(shows(&mut t, "Compact rows are off"), "Settings is on top");
    t.finish();
}

/// Settings popped back to Home: the page's transition runs out and the page is disposed,
/// leaving Home's tree as it was before Settings opened.
#[test]
fn perf_settings_closes_to_home() {
    let mut t = settled_home();
    let home = tree(&mut t);
    tap(&mut t, "Settings");
    let back = aim(&mut t, "Back");
    let window = measured(&mut t, "app_settings_close", |t| tap_and_settle(t, back));
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_settings_close", &work, &window.cost());
    assert!(shows(&mut t, "Compact rows: off"), "Back returns to Home");
    assert_eq!(work, home, "the popped page leaves nothing in the tree");
    t.finish();
}

/// The compact toggle on Home: the list's rows rebuild at the shorter extent, and the flag is
/// written to storage.
#[test]
fn perf_compact_rows_toggle() {
    let mut t = settled_home();
    let toggle = aim(&mut t, "Compact rows: off");
    let window = measured(&mut t, "app_toggle_compact", |t| tap_and_settle(t, toggle));
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_toggle_compact", &work, &window.cost());
    assert!(shows(&mut t, "Compact rows: on"), "the toggle took");
    t.finish();
}

/// Where the row of `title` lies in the window, along the list's axis.
fn row_top(t: &mut UnobservedTester, title: &str) -> f64 {
    paragraphs(t)
        .into_iter()
        .find(|(_, shown)| shown == title)
        .map_or_else(
            || panic!("the row of {title:?} is laid out"),
            |(rect, _)| rect.top(),
        )
}

/// A drag of the notes list up by most of a screen, held still before it lifts so that no
/// fling follows: rows leave the top, rows below are built and laid out.
#[test]
fn perf_the_notes_list_scrolls() {
    let mut t = settled_home();
    let before = row_top(&mut t, "Note 12");
    let start = LogicalPoint::new(f64::from(WIDTH) / 2.0, f64::from(HEIGHT) - 80.0);
    let window = measured(&mut t, "app_scroll_notes", |t| {
        t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(start)
                        .down()
                        .move_by(0.0, -DRAG, Duration::from_millis(240))
                        .hold(Duration::from_millis(200))
                        .up(),
                )
                .build(),
        );
        t.settle();
    });
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_scroll_notes", &work, &window.cost());
    let moved = before - row_top(&mut t, "Note 12");
    assert!(
        moved > DRAG / 2.0 && moved <= DRAG,
        "the list followed the drag and did not fling: it moved {moved}"
    );
    t.finish();
}

/// A title typed into the open note's field: the input method commits the text, the field
/// lays out the new line, and the draft is written to the session.
#[test]
fn perf_a_title_is_typed() {
    let mut t = settled_home();
    tap(&mut t, "Note 1");
    let field = t
        .frame()
        .only::<RenderEditable>()
        .expect("the Note page has one text field")
        .rect()
        .expect("the field is laid out")
        .center();
    t.perform(&tap_at(LogicalPoint::new(field.x, field.y)));
    t.settle();
    let window = measured(&mut t, "app_type_title", |t| {
        t.perform(&Gesture::new().text(" and groceries").build());
        t.settle();
    });
    let work = tree(&mut t);
    let _held = baselines().hold_measured("app_type_title", &work, &window.cost());
    let title = t
        .frame()
        .read_all::<RenderEditable, String>(|field| field.plain_text().to_owned());
    assert_eq!(
        title
            .into_iter()
            .map(|(_, text)| text)
            .collect::<Vec<String>>(),
        ["Note 1 and groceries"],
        "the text went into the title"
    );
    t.finish();
}
