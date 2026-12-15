//! The gui-bench build's rows: the command line, the colours at the points the harness's layout
//! check reads, and the response of each probe's region to the input the harness sends.

use flui::geometry::Rect;
use flui::testing::LogicalPoint;
use flui::painting::DrawOp;
use flui::testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui::testing::scenario::{Headless, TestWindow, Tester, Unobserved, WindowSpec};

use crate::gui_bench::{self, BenchApp, CliError, Scenario, WINDOW};

type Run = Tester<Headless<Unobserved>>;

fn parsed(args: &[&str]) -> Result<Scenario, CliError> {
    gui_bench::parse(args.iter().map(|arg| (*arg).to_owned()))
}

#[test]
fn the_command_line_names_a_scenario_and_its_size() {
    assert_eq!(parsed(&[]), Ok(Scenario::App { rows: 100 }));
    assert_eq!(
        parsed(&["--scenario", "list", "--rows", "1000000"]),
        Ok(Scenario::List { rows: 1_000_000 })
    );
    assert_eq!(
        parsed(&["--scenario=app", "--rows=3000"]),
        Ok(Scenario::App { rows: 3_000 })
    );
    assert_eq!(parsed(&["--rows", "30"]), Ok(Scenario::App { rows: 30 }));
}

#[test]
fn the_command_line_refuses_what_the_harness_never_sends() {
    assert_eq!(parsed(&["--rows"]), Err(CliError::MissingValue("--rows")));
    assert_eq!(
        parsed(&["--scenario"]),
        Err(CliError::MissingValue("--scenario"))
    );
    assert_eq!(
        parsed(&["--rows", "many"]),
        Err(CliError::NotANumber("many".to_owned()))
    );
    assert_eq!(
        parsed(&["--scenario", "menu"]),
        Err(CliError::UnknownScenario("menu".to_owned()))
    );
    assert_eq!(
        parsed(&["-v"]),
        Err(CliError::UnknownArgument("-v".to_owned()))
    );
    assert!(matches!(
        parsed(&["--rows", "0"]),
        Err(CliError::OutOfRange { rows: 0, .. })
    ));
    assert!(
        matches!(
            parsed(&["--rows", "100001"]),
            Err(CliError::OutOfRange {
                scenario: "app",
                max: 100_000,
                ..
            })
        ),
        "the unvirtualized scenario stops at the dashboard's row limit"
    );
    assert_eq!(
        parsed(&["--scenario", "list", "--rows", "100001"]),
        Ok(Scenario::List { rows: 100_001 }),
        "the virtual list takes a million"
    );
}

fn mounted(scenario: Scenario) -> Run {
    let mut t = Tester::mount_unobserved(
        BenchApp::new(scenario),
        TestWindow::new(WindowSpec::new(WINDOW.0, WINDOW.1)),
    );
    t.settle();
    t
}

fn point(x: i32, y: i32) -> LogicalPoint {
    LogicalPoint::new(f64::from(x), f64::from(y))
}

/// The colour of the topmost fill that covers `(x, y)` in the last presented frame, as
/// `0xrrggbb`, the way the compositor reads a pixel there.
fn pixel(t: &mut Run, x: i32, y: i32) -> Option<u32> {
    let at = flui::geometry::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
    let mut found = None;
    for command in t.frame().draw_list().commands() {
        let (rect, paint) = match &command.op {
            DrawOp::Rect { rect, paint } => (command.transform.transform_rect(rect), paint),
            DrawOp::RRect { rrect, paint } => {
                let rrect = command.payload(*rrect);
                (command.transform.transform_rect(&rrect.rect), paint)
            }
            _ => continue,
        };
        if !paint.color.is_transparent() && rect.contains(at) {
            found = Some(hex(paint.color));
        }
    }
    found
}

fn hex(color: flui::painting::styling::Color) -> u32 {
    let [red, green, blue, _alpha] = color.to_rgba8();
    (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue)
}

/// The fills that reach into the region `(x, y, w, h)`, in paint order: what the harness's
/// pixel comparison of that region sees change.
fn region(t: &mut Run, x: i32, y: i32, w: i32, h: i32) -> Vec<(Rect<f64>, u32)> {
    let roi = Rect::from_xywh(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
    let mut fills = Vec::new();
    for command in t.frame().draw_list().commands() {
        let (rect, paint) = match &command.op {
            DrawOp::Rect { rect, paint } => (command.transform.transform_rect(rect), paint),
            DrawOp::RRect { rrect, paint } => {
                let rrect = command.payload(*rrect);
                (command.transform.transform_rect(&rrect.rect), paint)
            }
            _ => continue,
        };
        if !paint.color.is_transparent() && rect.intersects(&roi) {
            fills.push((rect, hex(paint.color)));
        }
    }
    fills.sort_by(|a, b| {
        let key = |(rect, color): &(Rect<f64>, u32)| (rect.min.y, rect.min.x, rect.max.y, rect.max.x, *color);
        key(a).partial_cmp(&key(b)).expect("BUG: window geometry is finite")
    });
    fills
}

#[test]
fn the_app_draws_the_colours_the_layout_check_reads() {
    let mut t = mounted(Scenario::App { rows: 30 });
    for (x, y, color, what) in [
        (120, 600, 0x111827, "the sidebar"),
        (600, 10, 0xffffff, "the top bar"),
        (252, 400, 0xf3f4f6, "the padding of the content"),
        (700, 104, 0xffffff, "a metric card"),
        (500, 250, 0xffffff, "the chart card"),
        (1100, 574, 0xf9fafb, "the header of the orders"),
        (1060, 674, 0xffffff, "a plain order row"),
        (200, 232, 0x111827, "a plain nav item"),
        (200, 100, 0x1f2937, "the active nav item"),
    ] {
        assert_eq!(pixel(&mut t, x, y), Some(color), "{what} at ({x}, {y})");
    }
    t.finish();
}

#[test]
fn the_list_draws_the_colours_the_layout_check_reads() {
    let mut t = mounted(Scenario::List { rows: 10_000 });
    for (x, y, color, what) in [
        (1100, 22, 0xf9fafb, "the header"),
        (560, 70, 0xffffff, "the first row"),
        (560, 122, 0xffffff, "the second row"),
        (560, 95, 0xf3f4f6, "the rule under the first row"),
    ] {
        assert_eq!(pixel(&mut t, x, y), Some(color), "{what} at ({x}, {y})");
    }
    t.finish();
}

/// Moves the mouse to `from`, then onto `to`.
fn hover(t: &mut Run, from: (i32, i32), to: (i32, i32)) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(point(from.0, from.1)))
            .build(),
    );
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(point(to.0, to.1)))
            .build(),
    );
}

#[test]
fn the_regions_change_where_the_harness_probes_the_hover() {
    let mut t = mounted(Scenario::App { rows: 30 });
    hover(&mut t, (120, 80 + 44 * 5 + 20), (500, 32));
    let nav = region(&mut t, 12, 80 + 44 * 3, 216, 40);
    hover(&mut t, (120, 80 + 44 * 5 + 20), (120, 80 + 44 * 3 + 20));
    assert_ne!(
        region(&mut t, 12, 80 + 44 * 3, 216, 40),
        nav,
        "the nav item takes the hover colour"
    );
    assert_eq!(pixel(&mut t, 200, 232), Some(0x374151));

    hover(&mut t, (760, 596 + 52 * 3 + 26), (500, 32));
    let row = region(&mut t, 264, 596 + 52, 992, 52);
    hover(&mut t, (760, 596 + 52 * 3 + 26), (760, 596 + 52 + 26));
    assert_ne!(
        region(&mut t, 264, 596 + 52, 992, 52),
        row,
        "the order row takes the hover colour"
    );
    assert_eq!(pixel(&mut t, 1060, 674), Some(0xeef2ff));
    t.finish();
}

#[test]
fn the_regions_change_where_the_harness_probes_a_click() {
    let mut t = mounted(Scenario::App { rows: 30 });
    for (name, at, undo, roi) in [
        ("compare", (1216, 426), (1216, 426), (284, 288, 600, 228)),
        ("filter", (949, 384), (949, 384), (264, 596 + 52, 992, 800 - 596 - 52)),
        ("sort", (264 + 848 + 90, 552 + 22), (264 + 848 + 90, 552 + 22), (264, 596, 992, 204)),
        ("menu", (1148, 32), (1148, 32), (1100, 54, 160, 126)),
        ("page", (120, 80 + 44 * 6 + 20), (120, 100), (240, 64, 1040, 736)),
    ] {
        t.perform(&tap_at(point(500, 32)));
        let before = region(&mut t, roi.0, roi.1, roi.2, roi.3);
        t.perform(&tap_at(point(at.0, at.1)));
        assert_ne!(
            region(&mut t, roi.0, roi.1, roi.2, roi.3),
            before,
            "a click at {at:?} changes the {name} region"
        );
        t.perform(&tap_at(point(undo.0, undo.1)));
        assert_eq!(
            region(&mut t, roi.0, roi.1, roi.2, roi.3),
            before,
            "the click at {undo:?} brings the {name} region back"
        );
    }
    t.finish();
}

/// The views each probe that changes no order builds, over `rows` orders: a hover in the sidebar,
/// the export menu opened and a sort by a column. Each is a step on a page that settled from its
/// previous one.
fn builds_of_probes(rows: u32) -> [(&'static str, usize); 3] {
    let mut t = mounted(Scenario::App { rows });
    let builds = |t: &mut Run, name: &'static str, step: &dyn Fn(&mut Run)| {
        let measured = t.measure(|t| step(t));
        let report = measured
            .report()
            .unwrap_or_else(|| panic!("{name} ran with the window's host at both ends"));
        (name, report.build.builds_run)
    };
    let move_to = |t: &mut Run, at: (i32, i32)| {
        t.perform(
            &Gesture::new()
                .pointer(Pointer::mouse(point(at.0, at.1)))
                .build(),
        );
    };
    let tap = |t: &mut Run, at: (i32, i32)| t.perform(&tap_at(point(at.0, at.1)));
    let (nav_item, export, sort_header) = ((120, 80 + 44 * 3 + 20), (1148, 32), (1202, 574));

    move_to(&mut t, (120, 30));
    let nav = builds(&mut t, "the sidebar hover", &|t| move_to(t, nav_item));
    move_to(&mut t, export);
    let closed = region(&mut t, 1100, 54, 160, 126);
    let menu = builds(&mut t, "the export menu", &|t| tap(t, export));
    assert_ne!(
        region(&mut t, 1100, 54, 160, 126),
        closed,
        "the measured tap opens the export menu"
    );
    tap(&mut t, export);
    move_to(&mut t, sort_header);
    let sort = builds(&mut t, "the sort", &|t| tap(t, sort_header));
    t.finish();
    [nav, menu, sort]
}

/// A probe that changes no order builds the same views over 1 000 orders as over 100: the sidebar
/// hover and the export menu rebuild the page, whose orders card compares equal and keeps its
/// rows, and a sort moves the keyed rows without building them again (ADR-0412).
#[test]
fn a_probe_that_changes_no_order_builds_the_same_over_any_table() {
    let small = builds_of_probes(100);
    let large = builds_of_probes(1_000);
    assert_eq!(large, small, "views built per probe, 1 000 orders against 100");
    for (name, builds) in large {
        assert!(builds > 0, "{name} builds the views it changes");
    }
}

#[test]
fn the_harness_probes_find_the_data_they_expect() {
    use crate::dashboard::{Order, Status};
    assert_eq!(
        Order::generate(1).status,
        Status::Refunded,
        "the filter probe hides the refunded orders and expects the first of them in row 1"
    );
    assert!(
        (0..3_000)
            .map(|row| Order::generate(row).customer().to_lowercase())
            .all(|name| !name.contains('z')),
        "the search probe types a `z` that hides every order"
    );
}

#[test]
fn the_live_switch_shows_the_spinner_and_turning_it_off_restores_the_values() {
    let mut t = mounted(Scenario::App { rows: 30 });
    let off = region(&mut t, 240, 0, 1040, 200);
    t.perform(&tap_at(point(996, 32)));
    t.pump_for(std::time::Duration::from_millis(350));
    let on = region(&mut t, 240, 0, 1040, 200);
    assert_ne!(on, off, "the spinner exists while live is on");
    t.perform(&tap_at(point(996, 32)));
    t.pump_for(std::time::Duration::from_millis(500));
    assert_eq!(
        region(&mut t, 240, 0, 1040, 200),
        off,
        "off hides the spinner and shows the startup values"
    );
    t.finish();
}

#[test]
fn the_list_probes_change_their_regions() {
    let mut t = mounted(Scenario::List { rows: 10_000 });
    hover(&mut t, (760, 226), (500, 32));
    let row = region(&mut t, 0, 96, 1280, 52);
    hover(&mut t, (760, 226), (760, 122));
    assert_ne!(
        region(&mut t, 0, 96, 1280, 52),
        row,
        "the list row takes the hover colour"
    );
    hover(&mut t, (760, 122), (500, 32));
    let rows = region(&mut t, 0, 44, 1280, 756);
    t.perform(&tap_at(point(1280 - 24 - 30, 22)));
    assert_ne!(
        region(&mut t, 0, 44, 1280, 756),
        rows,
        "the amount title sorts the list"
    );
    t.perform(&tap_at(point(1280 - 24 - 30, 22)));
    let back = region(&mut t, 0, 44, 1280, 756);
    let only_before = rows.iter().filter(|fill| !back.contains(fill)).collect::<Vec<_>>();
    let only_after = back.iter().filter(|fill| !rows.contains(fill)).collect::<Vec<_>>();
    assert!(
        only_before.is_empty() && only_after.is_empty(),
        "sorting back leaves the first frame's fills: before only {only_before:?}, after only {only_after:?}"
    );
    t.finish();
}

#[test]
fn the_page_follows_the_window_when_it_is_resized() {
    let mut t = mounted(Scenario::App { rows: 30 });
    t.resize(640, 480, std::num::NonZeroU32::MIN);
    t.settle();
    let near = region(&mut t, 0, 200, 1280, 40);
    let orders_right = near
        .iter()
        .find(|(rect, _)| rect.min.y == 216.0 && rect.min.x > 264.0 && rect.max.x - rect.min.x == 336.0)
        .map(|(rect, _)| rect.max.x);
    assert_eq!(
        orders_right,
        Some(640.0 - 24.0),
        "the filter card keeps the content's padding from the new right edge; fills near it: {near:?}"
    );
    t.finish();
}
