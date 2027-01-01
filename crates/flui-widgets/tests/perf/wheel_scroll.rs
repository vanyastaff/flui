//! What a frame of a list wheel costs beside the same frame of a flat list, while both go on by a
//! part of an item and none comes in.

use std::cell::Cell;
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_painting::styling::Color;
use flui_testing::FrameReport;
use flui_testing::heap::HeapCounts;
use flui_testing::perf::Cost;
use flui_testing::scenario::{Headless, TestWindow, Tester, UnobservedWindow};
use flui_widgets::prelude::*;
use flui_widgets::{
    ColoredBox, CustomScrollView, ListWheelController, ListWheelScrollView, ScrollController,
    SliverFixedExtentList,
};

use crate::{baseline, counter};

const ITEMS: usize = 100;
const EXTENT: f64 = 40.0;
/// The item both stand on, far from either end.
const FROM: usize = 50;
/// The frames one item on takes, and those of them that are measured.
const FRAMES_OF_AN_ITEM: u32 = 60;
const MEASURED: usize = 8;

thread_local! {
    static ITEMS_BUILT: Cell<usize> = const { Cell::new(0) };
}

fn item(index: usize) -> impl IntoView {
    ITEMS_BUILT.with(|built| built.set(built.get() + 1));
    let shade = (index % 200) as u8;
    ColoredBox::new(Color::rgb(shade, 80, 120))
}

/// The work and the cost of [`MEASURED`] frames of `list` after `go` has sent it one item on.
fn moved(list: impl IntoView, go: impl FnOnce(Duration, SharedCurve)) -> (FrameReport, Cost) {
    let mut t: Tester<Headless<UnobservedWindow>> =
        Tester::mount_unobserved(list, TestWindow::default());
    for _ in 0..3 {
        t.pump();
    }
    go(
        super::FRAME * FRAMES_OF_AN_ITEM,
        SharedCurve::new(curves::LINEAR),
    );
    for _ in 0..MEASURED {
        t.pump();
    }
    let before = ITEMS_BUILT.with(Cell::get);
    let measured = t.measure(|t| {
        for _ in 0..MEASURED {
            t.pump();
        }
    });
    assert_eq!(ITEMS_BUILT.with(Cell::get), before, "an item came in");
    t.finish();
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    (work, measured.cost())
}

/// A wheel poses each item in sight anew in every frame and paints them out of order, the centre one
/// last, and asks nothing of the heap for it: no more than a flat list of the same items
/// (ADR-0544, "Targets").
#[test]
fn perf_wheel_scroll_within_an_item() {
    let controller = ScrollController::with_initial_scroll_offset(FROM as f64 * EXTENT);
    let (listed, flat) = moved(
        CustomScrollView::new((SliverFixedExtentList::builder(EXTENT, ITEMS, |index| {
            Some(item(index).into_view().boxed())
        }),))
        .controller(controller.clone()),
        |duration, curve| {
            controller
                .animate_to((FROM + 1) as f64 * EXTENT, duration, curve)
                .expect("no build runs");
        },
    );
    let controller = ListWheelController::with_initial_item(FROM);
    let (work, wheel) = moved(
        ListWheelScrollView::builder(ITEMS, EXTENT, item).controller(controller.clone()),
        |duration, curve| {
            controller
                .animate_to_item(FROM + 1, duration, curve)
                .expect("no build runs");
        },
    );
    let _baseline = baseline::baselines().hold_measured(
        "wheel_scroll_within_an_item",
        &work.counters(),
        &wheel,
    );
    assert!(
        counter(&listed, "layout_passes") > 0 && counter(&work, "layout_passes") > 0,
        "both moved in the frames measured"
    );
    let (flat, wheel) = (flat.heap(), wheel.heap());
    assert_eq!(
        wheel,
        HeapCounts::default(),
        "{MEASURED} frames of a wheel ask nothing of the heap; those of a flat list asked {flat:?}"
    );
}
