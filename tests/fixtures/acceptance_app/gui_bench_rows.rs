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
