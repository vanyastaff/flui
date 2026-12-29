//! The dashboard's start and its frame with nothing to do, at 300, 1 000 and
//! 3 000 orders.
//!
//! `startup` replaces an empty root with the dashboard and runs to its first
//! settled frame; its window holds the work of every frame on the way and the
//! bytes the UI thread keeps live once it settles (`live_bytes`). An order row's
//! share of the live heap is `(live_bytes(3000) - live_bytes(300)) / 2700`, read
//! from the files; `an_order_row_keeps_no_more_than_the_bar` measures and holds it.
//!
//! `reclaim` delivers the system's critical memory-pressure notice to the
//! settled dashboard: the framework gives back what it can rebuild before any
//! application subscriber hears it (ADR-0237 decision 9). The bytes it frees
//! (`freed_bytes`) are held by the files: what the text caches keep of the rows'
//! labels. The build owner's dirty queue holds no room for the rows, since a mount
//! passes it by, and the pipeline's queues hold one entry for it.
//!
//! `idle` rests a mouse over the middle of the orders table, lets the row it
//! entered settle, and pumps one frame: nothing is built, laid out, painted or
//! published, at any size. The frame still hit-tests the resting pointer
//! again (`hit_test_nodes_visited`, held by the files; `docs/gaps.md`).

use flui::widgets::SizedBox;
use flui_foundation::memory::MemoryPressureLevel;
use flui_platform::SystemNotice;
use flui_testing::heap::HeapCounts;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::dashboard::page::{DashboardApp, Rows, WINDOW_HEIGHT, WINDOW_WIDTH};
use super::dashboard::{middle_of_the_table, settled};
use super::{baselines, measured};

/// Replaces an empty root in the dashboard's window with the dashboard over
/// `rows` orders and runs until it settles, inside one measured window, and
/// holds that window to `scenario`'s file: its work, its heap and the bytes
/// it left live on the UI thread.
fn hold_start(scenario: &str, rows: u32) {
    let rows = Rows::try_new(rows).expect("the scenario's row count is in range");
    let mut t = Tester::mount_unobserved(
        SizedBox::shrink(),
        TestWindow::new(WindowSpec::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
    );
    let app = DashboardApp::new(rows);
    let mut live_bytes = 0;
    let window = measured(&mut t, scenario, |t| {
        let (heap, ()) = HeapCounts::during(|| {
            t.replace_root(app);
            t.settle();
        });
        live_bytes = heap.live_bytes;
    });
    let report = window
        .report()
        .expect("the host has a window at both ends of the measured steps")
        .clone();
    let mut work = report.counters().to_vec();
    work.push(("live_bytes", live_bytes));
    let _held = baselines().hold_measured(scenario, &work, &window.cost());
    let mounted = report.build.elements_mounted as u64;
    assert!(
        mounted > u64::from(rows.get()) * 20,
        "the start mounts every order's row, not a lazy window of them: {mounted} elements"
    );
    t.finish();
}

#[test]
fn perf_the_dashboard_starts_over_300_orders() {
    hold_start("dashboard_startup_300", 300);
}

#[test]
fn perf_the_dashboard_starts_over_1000_orders() {
    hold_start("dashboard_startup_1000", 1_000);
}

#[test]
fn perf_the_dashboard_starts_over_3000_orders() {
    hold_start("dashboard_startup_3000", 3_000);
}

/// Holds one frame of the settled dashboard over `rows` orders, a mouse
/// resting over the table, to `scenario`'s file, and asserts that it builds,
/// lays out, paints, publishes and hit-tests nothing.
fn hold_idle(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let at = middle_of_the_table(&mut t);
    let entered = t.measure(|t| {
        t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
        t.settle();
    });
    assert!(
        entered
            .report()
            .is_some_and(|report| report.build.builds_run > 0),
        "the mouse came to rest over an order row, which rebuilt for its hover"
    );
    let window = measured(&mut t, scenario, |t| t.pump());
    let report = window
        .report()
        .expect("the host has a window at both ends of the measured steps")
        .clone();
    let _held = baselines().hold_measured(scenario, &report.counters(), &window.cost());
    assert_eq!(report.build.builds_run, 0, "nothing is built");
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    assert_eq!(report.pipeline.nodes_painted, 0, "nothing is painted");
    assert_eq!(report.pipeline.scene_ops, 0, "nothing is published");
    assert_eq!(
        report.probes.hit_test_nodes_visited, 0,
        "the resting mouse is not hit-tested again: nothing it reads changed"
    );
    t.finish();
}

#[test]
fn perf_a_settled_dashboard_frame_over_300_orders_does_nothing() {
    hold_idle("dashboard_idle_300", 300);
}

#[test]
fn perf_a_settled_dashboard_frame_over_1000_orders_does_nothing() {
    hold_idle("dashboard_idle_1000", 1_000);
}

#[test]
fn perf_a_settled_dashboard_frame_over_3000_orders_does_nothing() {
    hold_idle("dashboard_idle_3000", 3_000);
}

/// Delivers the critical memory-pressure notice to the settled dashboard over
/// `rows` orders inside one measured window, and holds to `scenario`'s file the
/// bytes it gave back.
fn hold_reclaim(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let mut freed_bytes = 0;
    let window = measured(&mut t, scenario, |t| {
        let (heap, ()) = HeapCounts::during(|| {
            t.platform()
                .notify(SystemNotice::MemoryPressure(MemoryPressureLevel::Critical));
        });
        freed_bytes = heap.live_bytes.wrapping_neg();
    });
    let report = window
        .report()
        .expect("the host has a window at both ends of the measured steps")
        .clone();
    let mut work = report.counters().to_vec();
    work.push(("freed_bytes", freed_bytes));
    let _held = baselines().hold_measured(scenario, &work, &window.cost());
    // The text caches grew with the rows' labels:
    // more than 100 bytes an order row that nothing reads once it settles.
    let floor = u64::from(rows) * 100;
    assert!(
        freed_bytes >= floor,
        "the notice gives back what the text caches grew: {freed_bytes} bytes freed, \
         at least {floor} expected"
    );
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    t.finish();
}

#[test]
fn perf_memory_pressure_frees_the_settled_dashboards_caches_at_300_orders() {
    hold_reclaim("dashboard_reclaim_300", 300);
}

#[test]
fn perf_memory_pressure_frees_the_settled_dashboards_caches_at_3000_orders() {
    hold_reclaim("dashboard_reclaim_3000", 3_000);
}

/// The bytes an order row keeps live, at most: what Iced keeps for one in the dashboard of
/// gui-bench, 22 kB of process memory. The rows are the memory of a long table, so a change that
/// passes the bar finds the bytes and does not raise it.
const ROW_BYTES: u64 = 22_000;

/// Measured here and not read from the files. A run of the perf target holds it, and CI runs that
/// target on demand only (`perf.yml`).
#[test]
fn an_order_row_keeps_no_more_than_the_bar() {
    fn live_bytes(rows: u32) -> u64 {
        let mut t = Tester::mount_unobserved(
            SizedBox::shrink(),
            TestWindow::new(WindowSpec::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
        );
        let app = DashboardApp::new(Rows::try_new(rows).expect("the row count is in range"));
        let (heap, ()) = HeapCounts::during(|| {
            t.replace_root(app);
            t.settle();
        });
        t.finish();
        heap.live_bytes
    }
    let row = (live_bytes(3_000) - live_bytes(300)) / (3_000 - 300);
    assert!(
        (ROW_BYTES / 2..=ROW_BYTES).contains(&row),
        "a row keeps {row} bytes: past the bar, or so few that no row was mounted"
    );
}
