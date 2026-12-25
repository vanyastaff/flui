//! The dashboard (`tests/fixtures/acceptance_app/dashboard.rs`) mounted at the
//! sizes whose costs the dashboard's scenarios compare: 300, 1 000 and 3 000
//! orders. Each size holds the elements and render objects of the settled
//! tree, so a cost per row is read against the nodes it mounts, the way an
//! outside measurement counts them.

#[path = "../fixtures/acceptance_app/dashboard.rs"]
#[allow(
    dead_code,
    reason = "the launcher's argument parsing uses the rest of the page's surface"
)]
pub(super) mod page;

use flui::geometry::Rect;
use flui::painting::typography::InlineSpan;
use flui::rendering::objects::RenderParagraph;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::FrameReport;
use flui_testing::perf::Held;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use self::page::{DashboardApp, Rows, WINDOW_HEIGHT, WINDOW_WIDTH};
use super::{UnobservedTester, baselines, measured, tree};

/// The settled dashboard over `rows` orders, in its 1280×800 window.
pub(super) fn settled(rows: u32) -> UnobservedTester {
    let rows = Rows::try_new(rows).expect("the scenario's row count is in range");
    let mut t = Tester::mount_unobserved(
        DashboardApp::new(rows),
        TestWindow::new(WindowSpec::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
    );
    t.settle();
    t
}

/// The order number `paragraph` shows ("#10001"), when it shows one: each row
/// of the table shows its number once.
pub(super) fn order_number(paragraph: &RenderParagraph) -> Option<String> {
    let text = InlineSpan::to_plain_text(paragraph.painter().text()?);
    let digits = text.strip_prefix("#1")?;
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then_some(text)
}

/// Whether `paragraph` shows an order's number.
pub(super) fn shows_an_order_number(paragraph: &RenderParagraph) -> bool {
    order_number(paragraph).is_some()
}

/// The window's own rect, in logical pixels.
pub(super) fn window_rect() -> Rect {
    Rect::from_ltwh(0.0, 0.0, f64::from(WINDOW_WIDTH), f64::from(WINDOW_HEIGHT))
}

/// Run `steps` in the scenario's measured window and hold its work and cost
/// to `scenario`'s file. The scenario binds the hold to the end of its body,
/// so a bless writes the file only once its own assertions passed, and reads
/// the window's report for them.
#[must_use = "bind the hold to the end of the scenario: dropped, it blesses before the assertions run"]
pub(super) fn hold_window(
    t: &mut UnobservedTester,
    scenario: &str,
    steps: impl FnOnce(&mut UnobservedTester),
) -> (FrameReport, Held) {
    eprintln!("MARK begin");
    let window = measured(t, scenario, steps);
    eprintln!("MARK end");
    let report = window
        .report()
        .expect("the tester's window has a host at both ends of the window")
        .clone();
    let held = baselines().hold_measured(scenario, &report.counters(), &window.cost());
    (report, held)
}

/// The order numbers laid out inside the window, top to bottom, each with its
/// rect: the rows of the table a user sees.
pub(super) fn visible_orders(t: &mut UnobservedTester) -> Vec<(Rect, String)> {
    let window = window_rect();
    let mut shown = t
        .frame()
        .read_all::<RenderParagraph, Option<String>>(order_number)
        .into_iter()
        .filter_map(|(geometry, number)| Some((geometry.rect()?, number?)))
        .filter(|(rect, _)| window.contains_rect(rect))
        .collect::<Vec<(Rect, String)>>();
    shown.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
    shown
}

/// A point inside the row whose number lies in `number`: at the window's
/// horizontal centre, inside the row and off its number's text.
pub(super) fn across_row(number: Rect) -> LogicalPoint {
    LogicalPoint::new(f64::from(WINDOW_WIDTH) / 2.0, number.center().y)
}

/// The middle of the order rows the window shows: where a scenario rests the
/// mouse over the table.
pub(super) fn middle_of_the_table(t: &mut UnobservedTester) -> LogicalPoint {
    let shown = visible_orders(t);
    let (row, _) = shown
        .get(shown.len() / 2)
        .expect("the window shows some of the orders table");
    across_row(*row)
}

/// How many paragraphs show an order's number: one per row the table built.
fn order_numbers(t: &mut UnobservedTester) -> usize {
    t.frame()
        .read_all::<RenderParagraph, bool>(shows_an_order_number)
        .into_iter()
        .filter(|(_, number)| *number)
        .count()
}

/// Mounts the dashboard over `rows` orders, holds its tree to `scenario`'s
/// file and checks that the table built every row.
fn hold_mounted(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let work = tree(&mut t);
    let _held = baselines().hold(scenario, &work);
    assert_eq!(
        order_numbers(&mut t),
        rows as usize,
        "the table builds a row for every order, not a lazy window of them"
    );
    t.finish();
}

#[test]
fn perf_the_dashboard_mounts_300_orders() {
    hold_mounted("dashboard_mounted_300", 300);
}

#[test]
fn perf_the_dashboard_mounts_1000_orders() {
    hold_mounted("dashboard_mounted_1000", 1_000);
}

#[test]
fn perf_the_dashboard_mounts_3000_orders() {
    hold_mounted("dashboard_mounted_3000", 3_000);
}
