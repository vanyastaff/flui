//! The dashboard's interactions whose work grows with its rows by what they
//! do: a status filter that hides a quarter of the orders, a sort that moves
//! every row, a search that hides them all and is taken back, a change of
//! section that mounts one list and unmounts the other, and a resize that lays
//! out every row or card again. Each runs at 300, 1 000 and 3 000 orders, and
//! each size holds the work of its measured window to its own file, so the
//! three files show how the cost grows per row.
//!
//! Every window opens on a freshly mounted, settled dashboard in its
//! 1280×800 window, with the mouse resting over the orders table, as a user's
//! does while working the page. Taps are touches, so the mouse stays where it
//! rests and its hover is checked again after each frame, as a device's is.

use std::num::NonZeroU32;

use flui::geometry::Rect;
use flui::painting::typography::InlineSpan;
use flui::rendering::objects::{RenderEditable, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::FrameReport;
use flui_testing::perf::Cost;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer, tap_at};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::dashboard::page::{DashboardApp, Rows, WINDOW_HEIGHT, WINDOW_WIDTH};
use super::{UnobservedTester, baselines};

/// Where the mouse rests in every window: over the orders table, in the
/// visible part of its rows, right of the sidebar.
const RESTING_MOUSE: (f64, f64) = (760.0, 700.0);

/// The height of an order's row, whose number is centred in it.
const ROW_HEIGHT: f64 = 48.0;

/// The window a resize starts from and the one it ends at, in logical pixels,
/// and the frames it spans: one second at 60 Hz.
const RESIZED_FROM: (u32, u32) = (640, 480);
const RESIZED_TO: (u32, u32) = (1200, 800);
const RESIZE_FRAMES: NonZeroU32 = NonZeroU32::new(60).expect("BUG: 60 is not zero");

/// A character no customer's name holds, so typing it hides every order.
const MATCHES_NO_ORDER: &str = "q";

/// Elements a sort of the table builds again, the same at every size: the
/// table, its header and its card, and none of its rows. One row built again
/// adds 28.
const SORT_REBUILDS: u64 = 111;

/// The settled dashboard over `rows` orders in its 1280×800 window, the mouse
/// resting over the table.
fn settled(rows: u32) -> UnobservedTester {
    let rows = Rows::try_new(rows).expect("the scenario's row count is in range");
    let mut t = Tester::mount_unobserved(
        DashboardApp::new(rows),
        TestWindow::new(WindowSpec::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
    );
    t.settle();
    let mouse = LogicalPoint::new(RESTING_MOUSE.0, RESTING_MOUSE.1);
    t.perform(&Gesture::new().pointer(Pointer::mouse(mouse)).build());
    t.settle();
    assert!(
        order_rows(&mut t)
            .iter()
            .any(|(number, _)| (number.center().y - mouse.y).abs() < ROW_HEIGHT / 2.0),
        "the resting mouse is over a row of the table"
    );
    t
}

/// The order numbers the table shows, top to bottom, each with the rect of
/// its paragraph. A row laid out outside the window counts.
fn order_rows(t: &mut UnobservedTester) -> Vec<(Rect, u32)> {
    let mut rows = t
        .frame()
        .read_all::<RenderParagraph, Option<u32>>(|paragraph| {
            let text = InlineSpan::to_plain_text(paragraph.painter().text()?);
            text.strip_prefix('#')
                .filter(|digits| digits.starts_with('1'))
                .and_then(|digits| digits.parse::<u32>().ok())
        })
        .into_iter()
        .filter_map(|(geometry, number)| Some((geometry.rect()?, number?)))
        .collect::<Vec<(Rect, u32)>>();
    rows.sort_by(|(a, _), (b, _)| a.top().total_cmp(&b.top()));
    rows
}

/// The centre of the first paragraph, in tree order, that reads `text`: the
/// filter chip of a status comes before the rows that show it.
fn aim_first(t: &mut UnobservedTester, text: &str) -> LogicalPoint {
    let rect = t
        .frame()
        .read_all::<RenderParagraph, String>(|paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(InlineSpan::to_plain_text)
        })
        .into_iter()
        .find_map(|(geometry, shown)| (shown == text).then(|| geometry.rect()).flatten())
        .unwrap_or_else(|| panic!("a laid-out paragraph reads {text:?}"));
    let centre = rect.center();
    LogicalPoint::new(centre.x, centre.y)
}

/// Tap the first paragraph that reads `text` and run until the page settles,
/// outside a measured window.
fn tap(t: &mut UnobservedTester, text: &str) {
    let at = aim_first(t, text);
    t.perform(&tap_at(at));
    t.settle();
}

/// Put the focus in the top bar's search field, outside a measured window.
fn focus_search(t: &mut UnobservedTester) {
    let field = t
        .frame()
        .read_all::<RenderEditable, ()>(|_| ())
        .into_iter()
        .filter_map(|(geometry, ())| geometry.rect())
        .find(|rect| rect.top() < 64.0)
        .expect("the top bar holds the search field")
        .center();
    t.perform(&tap_at(LogicalPoint::new(field.x, field.y)));
    t.settle();
}

/// Run `steps` in the scenario's measured window, hold its work and cost to
/// `scenario`'s file, and return the window's report for the scenario's own
/// assertions.
fn hold_window(
    t: &mut UnobservedTester,
    scenario: &str,
    steps: impl FnOnce(&mut UnobservedTester),
) -> FrameReport {
    let measured = t.measure(steps);
    let cost: Cost = measured.cost();
    let report = measured
        .report()
        .expect("the tester's window has a host at both ends of the window")
        .clone();
    drop(baselines().hold_measured(scenario, &report.counters(), &cost));
    report
}

/// Deselect the "Paid" filter: the table drops the paid orders' rows.
fn click_filter(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let chip = aim_first(&mut t, "Paid");
    let before = order_rows(&mut t).len();
    let report = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(chip));
        t.settle();
    });
    let after = order_rows(&mut t).len();
    assert!(
        after < before && after > before / 2,
        "the filter hides the paid orders, about a quarter: {before} rows became {after}"
    );
    assert!(
        report.build.elements_unmounted as usize >= before - after,
        "each hidden row's elements leave the tree"
    );
    t.finish();
}

/// Tap the "Amount" header: the rows move from the orders' own order to
/// ascending amounts, and none of them is built again.
fn click_sort(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let header = aim_first(&mut t, "Amount");
    let before = order_rows(&mut t)
        .into_iter()
        .map(|(_, number)| number)
        .collect::<Vec<u32>>();
    let report = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(header));
        t.settle();
    });
    let after = order_rows(&mut t)
        .into_iter()
        .map(|(_, number)| number)
        .collect::<Vec<u32>>();
    assert_ne!(after, before, "the sort moved the rows");
    let mut sorted = before;
    sorted.sort_unstable();
    let mut moved = after;
    moved.sort_unstable();
    assert_eq!(moved, sorted, "the sort keeps every row");
    assert_eq!(
        (
            report.build.elements_mounted,
            report.build.elements_unmounted
        ),
        (0, 0),
        "a keyed row moves with its element: nothing is mounted or unmounted"
    );
    assert_eq!(
        report.build.elements_built as u64, SORT_REBUILDS,
        "the sort builds the table's own elements and no row, at every size"
    );
    t.finish();
}

/// Type a character no customer's name holds into the search, which hides
/// every order, and delete it, which shows them all again.
fn key_search(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    focus_search(&mut t);
    let report = hold_window(&mut t, scenario, |t| {
        t.perform(&Gesture::new().text(MATCHES_NO_ORDER).build());
        t.settle();
        t.perform(
            &Gesture::new()
                .keys(Keys::new().down("Backspace").up("Backspace"))
                .build(),
        );
        t.settle();
    });
    assert_eq!(
        order_rows(&mut t).len(),
        rows as usize,
        "the cleared search shows every order again"
    );
    assert!(
        report.build.elements_unmounted >= rows as usize
            && report.build.elements_mounted >= rows as usize,
        "every row left the tree and came back"
    );
    t.finish();
}

/// Go from the overview to the messages: every card is mounted and every row
/// unmounted. The focus rests in the search field, which both sections show.
fn page_messages(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    focus_search(&mut t);
    let messages = aim_first(&mut t, "Messages");
    let report = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(messages));
        t.settle();
    });
    assert!(order_rows(&mut t).is_empty(), "no row is left");
    assert!(
        report.build.elements_mounted >= rows as usize
            && report.build.elements_unmounted >= rows as usize,
        "every card mounted and every row unmounted"
    );
    t.finish();
}

/// Go from the messages back to the overview: every row is mounted and every
/// card unmounted.
fn page_overview(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    tap(&mut t, "Messages");
    focus_search(&mut t);
    let overview = aim_first(&mut t, "Overview");
    let report = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(overview));
        t.settle();
    });
    assert_eq!(
        order_rows(&mut t).len(),
        rows as usize,
        "the overview shows every order again"
    );
    assert!(
        report.build.elements_mounted >= rows as usize
            && report.build.elements_unmounted >= rows as usize,
        "every row mounted and every card unmounted"
    );
    t.finish();
}

/// Resize the window from 640×480 to 1200×800 over a second of frames, from a
/// settled page at the smaller size: each frame lays the section out at the
/// next width.
fn resized(t: &mut UnobservedTester, scenario: &str) -> FrameReport {
    t.resize(RESIZED_FROM.0, RESIZED_FROM.1, NonZeroU32::MIN);
    t.settle();
    hold_window(t, scenario, |t| {
        t.resize(RESIZED_TO.0, RESIZED_TO.1, RESIZE_FRAMES);
        t.settle();
    })
}

/// The overview resized: every row is laid out again at each width.
fn resize(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let report = resized(&mut t, scenario);
    assert!(
        report.pipeline.nodes_laid_out >= u64::from(rows),
        "the resize lays every row out again"
    );
    assert_eq!(order_rows(&mut t).len(), rows as usize, "every row stays");
    t.finish();
}

/// The messages resized: every card wraps its text again at each width.
fn messages_resize(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    tap(&mut t, "Messages");
    let report = resized(&mut t, scenario);
    assert!(
        report.pipeline.nodes_laid_out >= u64::from(rows),
        "the resize lays every card out again"
    );
    t.finish();
}

#[test]
fn perf_dashboard_filter_hides_a_status_at_300_orders() {
    click_filter("dashboard_click_filter_300", 300);
}

#[test]
fn perf_dashboard_filter_hides_a_status_at_1000_orders() {
    click_filter("dashboard_click_filter_1000", 1_000);
}

#[test]
fn perf_dashboard_filter_hides_a_status_at_3000_orders() {
    click_filter("dashboard_click_filter_3000", 3_000);
}

#[test]
fn perf_dashboard_sort_moves_300_orders() {
    click_sort("dashboard_click_sort_300", 300);
}

#[test]
fn perf_dashboard_sort_moves_1000_orders() {
    click_sort("dashboard_click_sort_1000", 1_000);
}

#[test]
fn perf_dashboard_sort_moves_3000_orders() {
    click_sort("dashboard_click_sort_3000", 3_000);
}

#[test]
fn perf_dashboard_search_hides_and_shows_300_orders() {
    key_search("dashboard_key_search_300", 300);
}

#[test]
fn perf_dashboard_search_hides_and_shows_1000_orders() {
    key_search("dashboard_key_search_1000", 1_000);
}

#[test]
fn perf_dashboard_search_hides_and_shows_3000_orders() {
    key_search("dashboard_key_search_3000", 3_000);
}

#[test]
fn perf_dashboard_messages_open_over_300_orders() {
    page_messages("dashboard_page_messages_300", 300);
}

#[test]
fn perf_dashboard_messages_open_over_1000_orders() {
    page_messages("dashboard_page_messages_1000", 1_000);
}

#[test]
fn perf_dashboard_messages_open_over_3000_orders() {
    page_messages("dashboard_page_messages_3000", 3_000);
}

#[test]
fn perf_dashboard_overview_returns_with_300_orders() {
    page_overview("dashboard_page_overview_300", 300);
}

#[test]
fn perf_dashboard_overview_returns_with_1000_orders() {
    page_overview("dashboard_page_overview_1000", 1_000);
}

#[test]
fn perf_dashboard_overview_returns_with_3000_orders() {
    page_overview("dashboard_page_overview_3000", 3_000);
}

#[test]
fn perf_dashboard_overview_resizes_with_300_orders() {
    resize("dashboard_resize_300", 300);
}

#[test]
fn perf_dashboard_overview_resizes_with_1000_orders() {
    resize("dashboard_resize_1000", 1_000);
}

#[test]
fn perf_dashboard_overview_resizes_with_3000_orders() {
    resize("dashboard_resize_3000", 3_000);
}

#[test]
fn perf_dashboard_messages_resize_with_300_messages() {
    messages_resize("dashboard_messages_resize_300", 300);
}

#[test]
fn perf_dashboard_messages_resize_with_1000_messages() {
    messages_resize("dashboard_messages_resize_1000", 1_000);
}

#[test]
fn perf_dashboard_messages_resize_with_3000_messages() {
    messages_resize("dashboard_messages_resize_3000", 3_000);
}
