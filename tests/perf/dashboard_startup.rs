//! The dashboard's start and its frame with nothing to do, at 300, 1 000 and
//! 3 000 orders.
//!
//! `startup` replaces an empty root with the dashboard and runs to its first
//! settled frame; its window holds the work of every frame on the way and the
//! bytes the UI thread keeps live once it settles (`live_bytes`). An order row's
//! share of the live heap is `(live_bytes(3000) - live_bytes(300)) / 2700`,
//! read from the files; `docs/gaps.md` holds it against its 22 000-byte target.
//!
//! `idle` rests a mouse over the middle of the orders table, lets the row it
//! entered settle, and pumps one frame: nothing is built, laid out, painted or
//! published, at any size. The frame still hit-tests the resting pointer
//! again (`hit_test_nodes_visited`, held by the files; `docs/gaps.md`).

use flui::geometry::Rect;
use flui::painting::typography::InlineSpan;
use flui::rendering::objects::RenderParagraph;
use flui::widgets::SizedBox;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::heap::HeapCounts;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::dashboard::page::{DashboardApp, Rows, WINDOW_HEIGHT, WINDOW_WIDTH};
use super::dashboard::settled;
use super::{UnobservedTester, baselines};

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
    let measured = t.measure(|t| {
        let (heap, ()) = HeapCounts::during(|| {
            t.replace_root(app);
            t.settle();
        });
        live_bytes = heap.live_bytes;
    });
    let report = measured
        .report()
        .expect("the dashboard's window has a window at both ends")
        .clone();
    let mut work = report.counters().to_vec();
    work.push(("live_bytes", live_bytes));
    let _held = baselines().hold_measured(scenario, &work, &measured.cost());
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

/// The middle of the order rows the window shows: the centre of the middle
/// one of the order numbers laid out inside the window, at the window's
/// horizontal centre so it lies inside the row and off its number's text.
fn middle_of_the_table(t: &mut UnobservedTester) -> LogicalPoint {
    let window = Rect::from_ltwh(0.0, 0.0, f64::from(WINDOW_WIDTH), f64::from(WINDOW_HEIGHT));
    let shown = t
        .frame()
        .read_all::<RenderParagraph, bool>(|paragraph| {
            paragraph.painter().text().is_some_and(|text| {
                InlineSpan::to_plain_text(text)
                    .strip_prefix("#1")
                    .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
            })
        })
        .into_iter()
        .filter(|(_, number)| *number)
        .filter_map(|(geometry, _)| geometry.rect())
        .filter(|rect| window.contains_rect(rect))
        .collect::<Vec<Rect>>();
    let row = shown
        .get(shown.len() / 2)
        .expect("the window shows some of the orders table");
    LogicalPoint::new(f64::from(WINDOW_WIDTH) / 2.0, row.center().y)
}

/// Holds one frame of the settled dashboard over `rows` orders, a mouse
/// resting over the table, to `scenario`'s file, and asserts that it builds,
/// lays out, paints and publishes nothing.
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
    let measured = t.measure(|t| t.pump());
    let report = measured
        .report()
        .expect("the dashboard's window has a window at both ends")
        .clone();
    let _held = baselines().hold_measured(scenario, &report.counters(), &measured.cost());
    assert_eq!(report.build.builds_run, 0, "nothing is built");
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    assert_eq!(report.pipeline.nodes_painted, 0, "nothing is painted");
    assert_eq!(report.pipeline.scene_ops, 0, "nothing is published");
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
