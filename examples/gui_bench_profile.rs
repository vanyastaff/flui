//! The gui-bench app (`examples/gui_bench/`) mounted headless, with no window system and no
//! GPU: it times the steps fakeland's probes take (a row hover, a nav hover, a page switch and
//! back, a sort, a filter) as FLUI's own frame pipeline runs them. The difference to the
//! end-to-end time under fakeland is the rasterizer and the window system.
//!
//! Run with: `cargo run --release --example gui_bench_profile --features testing -- 3000`

#[path = "gui_bench/app.rs"]
mod app;
#[path = "gui_bench/list.rs"]
#[allow(dead_code, reason = "the list scenario is not profiled")]
mod list;
#[path = "gui_bench/orders.rs"]
mod orders;
#[path = "gui_bench/overview.rs"]
mod overview;
#[path = "gui_bench/sidebar.rs"]
mod sidebar;
#[path = "gui_bench/spec.rs"]
#[allow(
    clippy::all,
    clippy::pedantic,
    dead_code,
    reason = "a copy of the suite's spec, kept as it is there"
)]
mod spec;
#[path = "gui_bench/style.rs"]
mod style;
#[path = "gui_bench/topbar.rs"]
mod topbar;

use std::time::{Duration, Instant};

use flui::testing::scenario::gesture::{Gesture, Pointer};
use flui::testing::scenario::{Headless, TestWindow, Tester, Unobserved, WindowSpec};
use flui_protocol::geometry::LogicalPoint;

pub(crate) use crate::app::{AppData, AppSignals};

/// How many times each step runs; the median is printed.
/// Set `GUI_BENCH_REPEATS` lower for a run under callgrind, and `GUI_BENCH_ONLY` to the one step
/// to run.
fn repeats() -> usize {
    std::env::var("GUI_BENCH_REPEATS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|repeats| *repeats > 0)
        .unwrap_or(15)
}

type T = Tester<Headless<Unobserved>>;

fn main() {
    let rows: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(3000);
    let started = Instant::now();
    let mut t = Tester::mount_unobserved(
        app::Dashboard { count: rows },
        TestWindow::new(WindowSpec::new(1280, 800)),
    );
    t.settle();
    println!(
        "rows {rows}: mount and first frame {:.1} ms, {} elements",
        ms(started.elapsed()),
        t.frame().element_count()
    );

    let row = |r: f64| LogicalPoint::new(760.0, 596.0 + 52.0 * r + 26.0);
    let nav = |i: f64| LogicalPoint::new(120.0, 80.0 + 44.0 * i + 20.0);
    step(&mut t, "hover-row", |t, forward| {
        let (from, to) = if forward {
            (row(3.0), row(1.0))
        } else {
            (row(1.0), row(3.0))
        };
        mouse_move(t, from, to);
    });
    step(&mut t, "hover-nav", |t, forward| {
        let (from, to) = if forward {
            (nav(5.0), nav(3.0))
        } else {
            (nav(3.0), nav(5.0))
        };
        mouse_move(t, from, to);
    });
    step(&mut t, "click-sort", |t, _| {
        click(t, LogicalPoint::new(264.0 + 848.0 + 90.0, 574.0));
    });
    step(&mut t, "click-filter", |t, _| {
        click(t, LogicalPoint::new(949.0, 384.0));
    });
    step(&mut t, "page-switch", |t, forward| {
        click(t, if forward { nav(6.0) } else { nav(0.0) });
    });
}

/// Runs `action` there and back `repeats()` times and prints the median time of each
/// direction, the input's frame and the settle after it apart, with the element count each
/// direction leaves.
fn step(t: &mut T, name: &str, action: impl Fn(&mut T, bool)) {
    if std::env::var("GUI_BENCH_ONLY").is_ok_and(|only| only != name) {
        return;
    }
    let mut times = [Vec::new(), Vec::new()];
    let mut settles = [Vec::new(), Vec::new()];
    let mut elements = [0, 0];
    for _ in 0..repeats() {
        for (side, forward) in [true, false].into_iter().enumerate() {
            let start = Instant::now();
            action(t, forward);
            times[side].push(start.elapsed());
            let start = Instant::now();
            t.settle();
            settles[side].push(start.elapsed());
            elements[side] = t.frame().element_count();
        }
    }
    for (side, dir) in ["there", "back "].into_iter().enumerate() {
        times[side].sort();
        settles[side].sort();
        println!(
            "{name:13} {dir} input {:7.2} ms  settle {:6.2} ms  {} elements",
            ms(times[side][times[side].len() / 2]),
            ms(settles[side][settles[side].len() / 2]),
            elements[side],
        );
    }
}

#[inline(never)]
fn mouse_move(t: &mut T, from: LogicalPoint, to: LogicalPoint) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(from).move_to(to, Duration::ZERO))
            .build(),
    );
}

#[inline(never)]
fn click(t: &mut T, at: LogicalPoint) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(at).down().up())
            .build(),
    );
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
