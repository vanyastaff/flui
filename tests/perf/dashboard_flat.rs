//! The dashboard's flat interactions: steps whose work should not grow with the
//! orders the table holds (design.md of the dashboard-scaling spec, table of
//! interactions). Each runs on a fresh mount at 300, 1 000 and 3 000 orders in
//! the 1280×800 window, with the mouse resting over the table's middle visible
//! row unless the step moves it, and holds the window's work counters, heap
//! counts and, in `perf-gates`, instructions to one file per size.
//!
//! Each scenario asserts what the step did and the invariant its row of the
//! table states. That the work is the same on every size is what
//! `Baselines::hold_scaling` will hold over the 300 and 3 000 files.

use std::time::Duration;

use flui::foundation::RebuildReason;
use flui::geometry::Rect;
use flui::rendering::objects::{RenderContainer, RenderEditable};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::FrameReport;
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel, tap_at};

use super::dashboard::page::{WINDOW_HEIGHT, WINDOW_WIDTH};
use super::dashboard::settled;
use super::{UnobservedTester, baselines, paragraphs};

/// The window's own rect, in logical pixels.
fn window_rect() -> Rect {
    Rect::from_ltwh(0.0, 0.0, f64::from(WINDOW_WIDTH), f64::from(WINDOW_HEIGHT))
}

/// The centre of `rect` as a pointer position.
fn centre(rect: Rect) -> LogicalPoint {
    let centre = rect.center();
    LogicalPoint::new(centre.x, centre.y)
}

/// The paragraphs that show an order's number and lie inside the window, top
/// to bottom, each with its rect and number: the table's rows a user sees.
fn visible_orders(t: &mut UnobservedTester) -> Vec<(Rect, u32)> {
    let window = window_rect();
    let mut orders = paragraphs(t)
        .into_iter()
        .filter(|(rect, _)| window.contains_rect(rect))
        .filter_map(|(rect, text)| {
            let number = text.strip_prefix('#')?.parse::<u32>().ok()?;
            Some((rect, number))
        })
        .collect::<Vec<(Rect, u32)>>();
    orders.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
    orders
}

/// Where the row of order `number` lies in the window, along the table's axis.
fn order_top(t: &mut UnobservedTester, number: u32) -> f64 {
    paragraphs(t)
        .into_iter()
        .find(|(_, text)| *text == format!("#{number}"))
        .map_or_else(
            || panic!("the row of order {number} is laid out"),
            |(rect, _)| rect.top(),
        )
}

/// The centre of the paragraph that reads `text`; the first in tree order.
fn aim(t: &mut UnobservedTester, text: &str) -> LogicalPoint {
    paragraphs(t)
        .into_iter()
        .find(|(_, shown)| shown == text)
        .map_or_else(
            || panic!("a paragraph reads {text:?}"),
            |(rect, _)| centre(rect),
        )
}

/// Move the mouse to `at` and run until the application settles.
fn move_mouse(t: &mut UnobservedTester, at: LogicalPoint) {
    t.perform(&Gesture::new().pointer(Pointer::mouse(at)).build());
    t.settle();
}

/// Rest the mouse over the middle of the table's visible rows, outside a
/// measured window, and return the visible rows, the index of the one under
/// it and where the mouse rests.
fn rest_on_table(t: &mut UnobservedTester) -> (Vec<(Rect, u32)>, usize, LogicalPoint) {
    let orders = visible_orders(t);
    assert!(orders.len() >= 2, "the window shows rows of the table");
    let middle = orders.len() / 2;
    let resting = across_row(orders[middle].0);
    move_mouse(t, resting);
    (orders, middle, resting)
}

/// The middle of the window's width on the row whose number shows in
/// `number`: inside the row, whichever column the number's cell is.
fn across_row(number: Rect) -> LogicalPoint {
    LogicalPoint::new(f64::from(WINDOW_WIDTH) / 2.0, number.center().y)
}

/// Holds `scenario`'s window, its work counters with its heap counts and
/// instructions, and returns the window's report for the scenario's
/// assertions.
fn hold(
    t: &mut UnobservedTester,
    scenario: &str,
    steps: impl FnOnce(&mut UnobservedTester),
) -> (FrameReport, flui_testing::perf::Held) {
    let measured = t.measure(steps);
    let report = measured
        .report()
        .expect("the dashboard's window reads its totals at both ends")
        .clone();
    let held = baselines().hold_measured(scenario, &report.counters(), &measured.cost());
    (report, held)
}

/// The window rebuilt no row of the table: a rebuild of the table rebuilds
/// each of its rows, at least 300, while the rest of the page holds fewer
/// elements than that.
fn assert_table_not_rebuilt(report: &FrameReport, rows: u32) {
    assert!(
        report.build.elements_built < rows as usize,
        "the step rebuilt {} elements, as many as a rebuild of the table's {rows} rows",
        report.build.elements_built
    );
}

/// The mouse moves from the row it rests on to the row below: the region it
/// leaves and the one it enters each write their row's hover, so two rows
/// rebuild and nothing else does for a signal.
fn hover_row(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let (orders, middle, _) = rest_on_table(&mut t);
    let to = across_row(orders[middle + 1].0);
    let (report, _held) = hold(&mut t, scenario, |t| move_mouse(t, to));
    assert_eq!(
        report.build.count(RebuildReason::SignalChange),
        2,
        "the row left and the row entered rebuild for their hover signals, no other"
    );
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

#[test]
fn perf_hovering_a_row_of_300_orders() {
    hover_row("dashboard_hover_row_300", 300);
}

#[test]
fn perf_hovering_a_row_of_1000_orders() {
    hover_row("dashboard_hover_row_1000", 1_000);
}

#[test]
fn perf_hovering_a_row_of_3000_orders() {
    hover_row("dashboard_hover_row_3000", 3_000);
}

/// The mouse moves from the sidebar's brand onto "Customers", an item that is
/// not the current section: the item's button takes its hover, and no row of
/// the table rebuilds.
fn hover_nav(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let brand = aim(&mut t, "Acme Admin");
    move_mouse(&mut t, brand);
    let item = aim(&mut t, "Customers");
    let (report, _held) = hold(&mut t, scenario, |t| move_mouse(t, item));
    assert!(
        report.build.elements_built > 0,
        "the item under the mouse rebuilds for its hover"
    );
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

#[test]
fn perf_hovering_a_navigation_item_over_300_orders() {
    hover_nav("dashboard_hover_nav_300", 300);
}

#[test]
fn perf_hovering_a_navigation_item_over_1000_orders() {
    hover_nav("dashboard_hover_nav_1000", 1_000);
}

#[test]
fn perf_hovering_a_navigation_item_over_3000_orders() {
    hover_nav("dashboard_hover_nav_3000", 3_000);
}

/// The chart's months: one bar each, two while comparing.
const MONTHS: usize = 12;

/// The chart's bars: the containers 12 wide. No other container of
/// the page is that narrow.
fn bars(t: &mut UnobservedTester) -> usize {
    t.frame()
        .render_all::<RenderContainer>()
        .into_iter()
        .filter_map(|bar| bar.rect())
        .filter(|rect| (rect.width() - 12.0).abs() < 0.01)
        .count()
}

/// A tap on the chart's "Compare" chip: each month gains last year's bar, and
/// the table takes no part.
fn click_compare(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    rest_on_table(&mut t);
    assert_eq!(bars(&mut t), MONTHS, "a bar a month before comparing");
    let chip = aim(&mut t, "Compare");
    let (report, _held) = hold(&mut t, scenario, |t| {
        t.perform(&tap_at(chip));
        t.settle();
    });
    assert_eq!(bars(&mut t), 2 * MONTHS, "each month gains last year's bar");
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

#[test]
fn perf_comparing_the_chart_over_300_orders() {
    click_compare("dashboard_click_compare_300", 300);
}

#[test]
fn perf_comparing_the_chart_over_1000_orders() {
    click_compare("dashboard_click_compare_1000", 1_000);
}

#[test]
fn perf_comparing_the_chart_over_3000_orders() {
    click_compare("dashboard_click_compare_3000", 3_000);
}

/// A tap on "Export": the menu's route opens over the page and its open
/// transition runs out, and the page under it does not rebuild.
fn click_menu(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    rest_on_table(&mut t);
    let export = aim(&mut t, "Export");
    let (report, _held) = hold(&mut t, scenario, |t| {
        t.perform(&tap_at(export));
        t.settle();
    });
    assert!(
        paragraphs(&mut t)
            .iter()
            .any(|(rect, text)| text == "Export as CSV" && window_rect().contains_rect(rect)),
        "the export menu is open"
    );
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

#[test]
fn perf_opening_the_export_menu_over_300_orders() {
    click_menu("dashboard_click_menu_300", 300);
}

#[test]
fn perf_opening_the_export_menu_over_1000_orders() {
    click_menu("dashboard_click_menu_1000", 1_000);
}

#[test]
fn perf_opening_the_export_menu_over_3000_orders() {
    click_menu("dashboard_click_menu_3000", 3_000);
}

/// One character typed into the reply field beside the message feed: the
/// field takes it, and no card of the feed rebuilds.
fn key_type(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    let messages = aim(&mut t, "Messages");
    t.perform(&tap_at(messages));
    t.settle();
    // The reply field is the lower of the page's two fields; the search
    // field sits in the top bar.
    let reply = t
        .frame()
        .render_all::<RenderEditable>()
        .into_iter()
        .filter_map(|field| field.rect())
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the Messages section has a reply field");
    t.perform(&tap_at(centre(reply)));
    t.settle();
    // The mouse rests over the feed, below the field.
    move_mouse(
        &mut t,
        LogicalPoint::new(reply.center().x, f64::from(WINDOW_HEIGHT) / 2.0 + 100.0),
    );
    let (report, _held) = hold(&mut t, scenario, |t| {
        t.perform(&Gesture::new().text("a").build());
        t.settle();
    });
    let typed = t
        .frame()
        .read_all::<RenderEditable, String>(|field| field.plain_text().to_owned())
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<String>>();
    assert!(
        typed.iter().any(|text| text == "a"),
        "the character went into the reply field: {typed:?}"
    );
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

#[test]
fn perf_typing_a_reply_beside_300_messages() {
    key_type("dashboard_key_type_300", 300);
}

#[test]
fn perf_typing_a_reply_beside_1000_messages() {
    key_type("dashboard_key_type_1000", 1_000);
}

#[test]
fn perf_typing_a_reply_beside_3000_messages() {
    key_type("dashboard_key_type_3000", 3_000);
}

/// How far one notch of the wheel scrolls, in logical pixels.
const NOTCH: f64 = 100.0;

/// The page scrolled by `dy` with the wheel at the mouse resting over the
/// table, `wheel` turning it from there: the laid-out content moves, and no
/// row rebuilds but the two the resting mouse leaves and enters.
fn scroll(scenario: &str, rows: u32, wheel: fn(LogicalPoint, f64) -> Wheel, dy: f64) {
    let mut t = settled(rows);
    let (orders, middle, resting) = rest_on_table(&mut t);
    let number = orders[middle].1;
    let before = order_top(&mut t, number);
    let (report, _held) = hold(&mut t, scenario, |t| {
        t.perform(&Gesture::new().wheel(wheel(resting, dy)).build());
        t.settle();
    });
    let moved = before - order_top(&mut t, number);
    assert!(
        (moved - dy).abs() < 0.5,
        "the page scrolled by {dy}: it moved {moved}"
    );
    assert_table_not_rebuilt(&report, rows);
    t.finish();
}

/// One notch of the wheel over the table.
fn scroll_wheel(scenario: &str, rows: u32) {
    scroll(
        scenario,
        rows,
        |at, dy| Wheel::at(at).notched().scroll(0.0, dy),
        NOTCH,
    );
}

/// The page scrolled by the window's height, as a trackpad moves it.
fn scroll_screen(scenario: &str, rows: u32) {
    scroll(
        scenario,
        rows,
        |at, dy| Wheel::at(at).precise().scroll(0.0, dy),
        f64::from(WINDOW_HEIGHT),
    );
}

#[test]
fn perf_a_wheel_notch_over_300_orders() {
    scroll_wheel("dashboard_scroll_wheel_300", 300);
}

#[test]
fn perf_a_wheel_notch_over_1000_orders() {
    scroll_wheel("dashboard_scroll_wheel_1000", 1_000);
}

#[test]
fn perf_a_wheel_notch_over_3000_orders() {
    scroll_wheel("dashboard_scroll_wheel_3000", 3_000);
}

#[test]
fn perf_scrolling_a_screen_of_300_orders() {
    scroll_screen("dashboard_scroll_screen_300", 300);
}

#[test]
fn perf_scrolling_a_screen_of_1000_orders() {
    scroll_screen("dashboard_scroll_screen_1000", 1_000);
}

#[test]
fn perf_scrolling_a_screen_of_3000_orders() {
    scroll_screen("dashboard_scroll_screen_3000", 3_000);
}

/// The "live" tick's period, as the page runs it.
const LIVE_TICK: Duration = Duration::from_millis(100);
/// Ticks the `live_tick` window runs.
const TICKS: u64 = 3;

/// The four metric values, in the cards' order: revenue, orders, visitors and
/// conversion.
fn metrics(t: &mut UnobservedTester) -> [String; 4] {
    let texts = paragraphs(t)
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<String>>();
    let revenue = texts
        .iter()
        .position(|text| text == "Revenue")
        .expect("the metric cards show revenue");
    let value = |offset: usize| texts[revenue + offset].clone();
    assert_eq!(
        [value(2), value(4), value(6)],
        ["Orders", "Visitors", "Conversion"],
        "the cards alternate label and value"
    );
    [value(1), value(3), value(5), value(7)]
}

/// The metric values after `ticks` ticks of "live" over `rows` orders,
/// computed as the page does.
fn metrics_at(rows: u32, revenue_cents: u64, ticks: u64) -> [String; 4] {
    let revenue = revenue_cents + ticks * 1_337;
    [
        format!("${}.{:02}", revenue / 100, revenue % 100),
        (u64::from(rows) + ticks).to_string(),
        (12_408 + ticks * 7).to_string(),
        format!("{:.2}%", 3.2 + (ticks % 50) as f64 / 100.0),
    ]
}

/// "Live" ticks three times with the mouse over the table: each tick rebuilds
/// the metric cards, the spinner turns, and no row rebuilds. The switch is
/// turned on and its transition run out before the window, and off after it.
fn live_tick(scenario: &str, rows: u32) {
    let mut t = settled(rows);
    rest_on_table(&mut t);
    let resting = metrics(&mut t);
    let switch = {
        let live = aim(&mut t, "Live");
        // The switch is the next control of the top bar, right of its label.
        LogicalPoint::new(live.x + 40.0, live.y)
    };
    t.perform(&tap_at(switch));
    // The spinner repeats, so the page never settles while "live" is on: the
    // switch's own transition is run out on the clock.
    t.pump_for(Duration::from_millis(500));
    let before = metrics(&mut t);
    assert_ne!(before, resting, "the switch turned \"live\" on");
    let ticked = before[1]
        .parse::<u64>()
        .expect("the orders card shows a count")
        - u64::from(rows);
    let revenue_cents = {
        let shown = metrics_at(rows, 0, ticked);
        assert_eq!(before[1..], shown[1..], "the cards show {ticked} ticks");
        let dollars = before[0].trim_start_matches('$').replace('.', "");
        dollars.parse::<u64>().expect("revenue is in cents") - ticked * 1_337
    };
    let (report, _held) = hold(&mut t, scenario, |t| {
        t.pump_for(LIVE_TICK * u32::try_from(TICKS).expect("BUG: three ticks fit u32"));
    });
    assert_eq!(
        metrics(&mut t),
        metrics_at(rows, revenue_cents, ticked + TICKS),
        "each of the four values changed exactly {TICKS} times"
    );
    assert_table_not_rebuilt(&report, rows);
    t.perform(&tap_at(switch));
    t.settle();
    t.finish();
}

#[test]
fn perf_live_ticks_over_300_orders() {
    live_tick("dashboard_live_tick_300", 300);
}

#[test]
fn perf_live_ticks_over_1000_orders() {
    live_tick("dashboard_live_tick_1000", 1_000);
}

#[test]
fn perf_live_ticks_over_3000_orders() {
    live_tick("dashboard_live_tick_3000", 3_000);
}
