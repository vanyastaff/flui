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

use flui::painting::typography::InlineSpan;
use flui::rendering::objects::RenderParagraph;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use self::page::{DashboardApp, Rows, WINDOW_HEIGHT, WINDOW_WIDTH};
use super::{UnobservedTester, baselines, tree};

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

/// Whether `paragraph` shows an order's number, which each row of the table
/// shows once.
pub(super) fn shows_an_order_number(paragraph: &RenderParagraph) -> bool {
    paragraph.painter().text().is_some_and(|text| {
        let text = InlineSpan::to_plain_text(text);
        text.strip_prefix("#1")
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
    })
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
