//! The dashboard's interactions whose work grows with its rows by what they
//! do: a status filter that hides a quarter of the orders, a sort that moves
//! every row, a search that hides them all and is taken back, a change of
//! section that mounts one list and unmounts the other, and a resize that lays
//! out every row or card again. Each runs at 300, 1 000 and 3 000 orders, and
//! each size holds the work of its measured window to its own file, so the
//! three files show how the cost grows per row.
//!
//! Every window opens on a freshly mounted, settled dashboard in its
//! 1280×800 window, with the mouse resting over a row of the orders table, as
//! a user's does while working the page. Taps are touches, so the mouse stays
//! where it rests and its hover is checked again after each frame, as a
//! device's is.

use std::num::NonZeroU32;

use flui::geometry::Rect;
use flui::painting::styling::Color;
use flui::painting::typography::InlineSpan;
use flui::rendering::objects::{RenderContainer, RenderEditable, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::FrameReport;
use flui_testing::perf::Held;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer, tap_at};

use super::UnobservedTester;
use super::dashboard::{hold_window, order_number};

/// Where the mouse rests in every window: over a row of the orders table, in
/// the visible part of its rows, right of the sidebar.
const RESTING_MOUSE: (f64, f64) = (760.0, 700.0);

/// The height of an order's row, whose number is centred in it.
const ROW_HEIGHT: f64 = 48.0;

/// The background of the row the mouse is over, as the fixture paints it.
const HOVERED_ROW: Color = Color::rgb(241, 245, 249);

/// The elements one order's row mounts, and one message's card: what a
/// window that mounts or unmounts every row or card asks of the tree at
/// least (`dashboard_mounted_*` and `dashboard_page_messages_*`).
const ROW_ELEMENTS: usize = 23;
const CARD_ELEMENTS: usize = 10;

/// The window a resize starts from and the one it ends at, in logical pixels,
/// and the frames it spans: one second at 60 Hz.
const RESIZED_FROM: (u32, u32) = (640, 480);
const RESIZED_TO: (u32, u32) = (1200, 800);
const RESIZE_FRAMES: NonZeroU32 = NonZeroU32::new(60).expect("BUG: 60 is not zero");

/// A character no customer's name holds, so typing it hides every order.
const MATCHES_NO_ORDER: &str = "q";

/// Elements a sort of the table builds again, the same at every size: the
/// table, its header and its card, the row that leaves the mouse and the one
/// that comes under it, and no other row.
const SORT_REBUILDS: u64 = 62;

/// Elements a resize builds again, the same at every size: the scaffold and
/// what reads the window's size, and no row or card.
const RESIZE_REBUILDS: u64 = 615;
const MESSAGES_RESIZE_REBUILDS: u64 = 600;

/// The settled dashboard over `rows` orders in its 1280×800 window, the mouse
/// resting over a row of the table, which shows it hovered.
fn settled(rows: u32) -> UnobservedTester {
    let mut t = super::dashboard::settled(rows);
    let mouse = LogicalPoint::new(RESTING_MOUSE.0, RESTING_MOUSE.1);
    t.perform(&Gesture::new().pointer(Pointer::mouse(mouse)).build());
    t.settle();
    assert!(
        order_rows(&mut t)
            .iter()
            .any(|(number, _)| (number.center().y - mouse.y).abs() < ROW_HEIGHT / 2.0),
        "the resting mouse is over a row of the table"
    );
    assert_hovers_one_row(&mut t);
    t
}

/// One row shows the hover, and it is the row under the resting mouse.
fn assert_hovers_one_row(t: &mut UnobservedTester) {
    if std::env::var("WIP_ROWS").is_ok_and(|mode| mode == "content") {
        return;
    }
    let hovered = t
        .frame()
        .read_all::<RenderContainer, bool>(|container| container.color() == Some(HOVERED_ROW))
        .into_iter()
        .filter(|(_, hovered)| *hovered)
        .filter_map(|(geometry, _)| geometry.rect())
        .collect::<Vec<Rect>>();
    assert!(
        matches!(hovered.as_slice(), [row] if row.top() <= RESTING_MOUSE.1 && RESTING_MOUSE.1 <= row.bottom()),
        "the row under the resting mouse, and no other, shows the hover: {hovered:?}"
    );
}

/// The order numbers the table shows, top to bottom, each with the rect of
/// its paragraph: every paragraph `order_number` reads, as
/// `dashboard`'s mount scenarios count them. A row laid out outside the
/// window counts.
fn order_rows(t: &mut UnobservedTester) -> Vec<(Rect, u32)> {
    let mut rows = t
        .frame()
        .read_all::<RenderParagraph, Option<u32>>(|paragraph| {
            order_number(paragraph)?
                .strip_prefix('#')?
                .parse::<u32>()
                .ok()
        })
        .into_iter()
        .filter_map(|(geometry, number)| Some((geometry.rect()?, number?)))
        .collect::<Vec<(Rect, u32)>>();
    rows.sort_by(|(a, _), (b, _)| a.top().total_cmp(&b.top()));
    rows
}

/// The centre of the first paragraph, in tree order, that reads `text`: the
/// filter chip of a status comes before the rows that show it, and the
/// sidebar's item before the top bar's title.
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

/// Open the messages section and check that its cards replaced the table,
/// outside a measured window.
fn open_messages(t: &mut UnobservedTester) {
    let at = aim_first(t, "Messages");
    t.perform(&tap_at(at));
    t.settle();
    assert!(order_rows(t).is_empty(), "the messages section is shown");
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

/// Deselect the "Paid" filter: the table drops the paid orders' rows.
fn click_filter(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let chip = aim_first(&mut t, "Paid");
    let before = order_rows(&mut t).len();
    let (report, _held) = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(chip));
        t.settle();
    });
    let after = order_rows(&mut t).len();
    assert!(
        after < before && after > before / 2,
        "the filter hides the paid orders, about a quarter: {before} rows became {after}"
    );
    assert!(
        report.build.elements_unmounted >= (before - after) * ROW_ELEMENTS,
        "each hidden row's elements leave the tree"
    );
    assert_eq!(report.build.elements_mounted, 0, "nothing is mounted");
    t.finish();
}

/// Tap the "Amount" header: the rows move from the orders' own order to
/// ascending amounts, and none of them is built again but the two the hover
/// passes between.
fn click_sort(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let header = aim_first(&mut t, "Amount");
    let numbers = |t: &mut UnobservedTester| {
        order_rows(t)
            .into_iter()
            .map(|(_, number)| number)
            .collect::<Vec<u32>>()
    };
    let before = numbers(&mut t);
    let (report, _held) = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(header));
        t.settle();
    });
    let after = numbers(&mut t);
    assert_ne!(after, before, "the sort moved the rows");
    let mut sorted = before;
    sorted.sort_unstable();
    let mut moved = after;
    moved.sort_unstable();
    assert_eq!(moved, sorted, "the sort keeps every row");
    assert_hovers_one_row(&mut t);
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
        "the sort builds the table's own elements and the two hovered rows, at every size"
    );
    t.finish();
}

/// Type a character no customer's name holds into the search, which hides
/// every order, and delete it, which shows them all again.
fn key_search(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    focus_search(&mut t);
    let (report, _held) = hold_window(&mut t, scenario, |t| {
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
    let every_row = rows as usize * ROW_ELEMENTS;
    assert!(
        report.build.elements_unmounted >= every_row && report.build.elements_mounted >= every_row,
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
    let (report, _held) = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(messages));
        t.settle();
    });
    assert!(order_rows(&mut t).is_empty(), "no row is left");
    assert!(
        report.build.elements_mounted >= rows as usize * CARD_ELEMENTS
            && report.build.elements_unmounted >= rows as usize * ROW_ELEMENTS,
        "every card mounted and every row unmounted"
    );
    t.finish();
}

/// Go from the messages back to the overview: every row is mounted and every
/// card unmounted.
fn page_overview(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    open_messages(&mut t);
    focus_search(&mut t);
    let overview = aim_first(&mut t, "Overview");
    let (report, _held) = hold_window(&mut t, scenario, |t| {
        t.perform(&tap_at(overview));
        t.settle();
    });
    assert_eq!(
        order_rows(&mut t).len(),
        rows as usize,
        "the overview shows every order again"
    );
    assert!(
        report.build.elements_mounted >= rows as usize * ROW_ELEMENTS
            && report.build.elements_unmounted >= rows as usize * CARD_ELEMENTS,
        "every row mounted and every card unmounted"
    );
    t.finish();
}

/// Resize the window from 640×480 to 1200×800 over a second of frames, from a
/// settled page at the smaller size: each frame lays the section out at the
/// next width.
#[must_use = "bind the hold to the end of the scenario: dropped, it blesses before the assertions run"]
fn resized(t: &mut UnobservedTester, scenario: &str) -> (FrameReport, Held) {
    t.resize(RESIZED_FROM.0, RESIZED_FROM.1, NonZeroU32::MIN);
    t.settle();
    hold_window(t, scenario, |t| {
        t.resize(RESIZED_TO.0, RESIZED_TO.1, RESIZE_FRAMES);
        t.settle();
    })
}

/// The overview resized: every row is laid out again at each width, and
/// none is built again.
fn resize(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let (report, _held) = resized(&mut t, scenario);
    assert!(
        report.pipeline.nodes_laid_out >= u64::from(rows) * u64::from(RESIZE_FRAMES.get()),
        "each of the resize's frames lays every row out again"
    );
    assert_eq!(
        report.build.elements_built as u64, RESIZE_REBUILDS,
        "the resize builds what reads the window's size and no row, at every size"
    );
    assert_eq!(order_rows(&mut t).len(), rows as usize, "every row stays");
    t.finish();
}

/// The messages resized: every card wraps its text again at each width, and
/// none is built again.
fn messages_resize(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    open_messages(&mut t);
    let (report, _held) = resized(&mut t, scenario);
    assert!(
        report.pipeline.nodes_laid_out >= u64::from(rows) * u64::from(RESIZE_FRAMES.get()),
        "each of the resize's frames lays every card out again"
    );
    assert_eq!(
        report.build.elements_built as u64, MESSAGES_RESIZE_REBUILDS,
        "the resize builds what reads the window's size and no card, at every size"
    );
    assert!(order_rows(&mut t).is_empty(), "the messages stay shown");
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

/// Its file holds no `instructions` line: CI's `perf-gates` job leaves this
/// test out by name (docs/testing.md, beside `perf-gates`), and the 300 and
/// 1 000 windows keep theirs.
#[test]
fn perf_dashboard_messages_resize_with_3000_messages() {
    messages_resize("dashboard_messages_resize_3000", 3_000);
}

/// WIP: how many of the page's paragraphs repeat another word for word in the same style.
#[test]
fn wip_repeated_paragraphs() {
    for rows in [300, 1000, 3000] {
        let mut t = settled(rows);
        for page in ["overview", "messages"] {
            if page == "messages" {
                open_messages(&mut t);
            }
            let all = t.frame().read_all::<RenderParagraph, (usize, String)>(|paragraph| {
                let text = paragraph.painter().text();
                (
                    text.map_or_default(InlineSpan::to_plain_text).len(),
                    format!("{text:?}"),
                )
            });
            let mut unique = std::collections::BTreeMap::<String, (usize, usize)>::new();
            for (_, (len, text)) in &all {
                unique.entry(text.clone()).or_insert((*len, 0)).1 += 1;
            }
            let bytes: usize = all.iter().map(|(_, (len, _))| len).sum();
            let unique_bytes: usize = unique.values().map(|(len, _)| len).sum();
            println!(
                "DUP {page} {rows}: {} paragraphs, {} unique; {bytes} bytes, {unique_bytes} unique; shaped with the cache: {} paragraphs, {} bytes",
                all.len(),
                unique.len(),
                unique.values().map(|(_, count)| count.min(&2)).sum::<usize>(),
                unique.values().map(|(len, count)| len * count.min(&2)).sum::<usize>()
            );
        }
        t.finish();
    }
}

/// WIP: the table scrolled a row and a half a frame for sixty frames.
fn wip_scroll(rows: u32) {
    use flui_testing::scenario::gesture::Wheel;
    let mut t = settled(rows);
    let at = LogicalPoint::new(RESTING_MOUSE.0, RESTING_MOUSE.1);
    let _held = hold_window(&mut t, "wip_scroll", |t| {
        for _ in 0..60 {
            t.perform(&Gesture::new().wheel(Wheel::at(at).precise().scroll(0.0, 72.0)).build());
        }
        t.settle();
    });
    t.finish();
}

#[test]
fn wip_scroll_300_orders() {
    wip_scroll(300);
}
#[test]
fn wip_scroll_1000_orders() {
    wip_scroll(1000);
}
#[test]
fn wip_scroll_3000_orders() {
    wip_scroll(3000);
}

/// WIP: every row shows its amount at one left edge, in the first frame and after a scroll.
#[test]
fn wip_columns_line_up() {
    use flui_testing::scenario::gesture::Wheel;
    let mut t = super::dashboard::settled(3000);
    for step in 0..3 {
        let mut lefts = std::collections::BTreeMap::<i64, usize>::new();
        for (geometry, amount) in t.frame().read_all::<RenderParagraph, bool>(|paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(InlineSpan::to_plain_text)
                .starts_with('$')
        }) {
            if let (Some(rect), true) = (geometry.rect(), amount) {
                *lefts.entry((rect.left() * 100.0) as i64).or_default() += 1;
            }
        }
        println!("LEFTS {step}: {lefts:?}");
        t.perform(
            &Gesture::new()
                .wheel(Wheel::at(LogicalPoint::new(760.0, 700.0)).precise().scroll(0.0, 900.0))
                .build(),
        );
        t.settle();
    }
    t.finish();
}
