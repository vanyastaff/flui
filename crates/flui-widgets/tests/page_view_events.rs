//! `PageView::on_page_changed` receives an `EventContext` (ADR-0086). The
//! controller's listener only records a change; the callback runs after the
//! frame on the local post-frame lane, outside any build, so its writes land
//! — every recorded page, in order, through whichever callback is current
//! when it runs.
//!
//! `a_panicking_page_change_does_not_discard_the_later_pages` (the Tester takes no panic out of a
//! step) and `assistive_page_scroll_settles_on_a_page` (no verb sends a node a semantic action)
//! keep the widget harness; the `lay_out` entry of `docs/gaps.md` lists both.

use flui_widgets::ScrollView;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::view::ViewportOffset as _;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{ColoredBox, ListView, PageController, PageView, SizedBox};

use crate::common::{ProbeSignals, SignalProbe, pager_alternatives};
use flui_testing::scenario::HeldPointer;

const PAGE: f64 = 300.0;

fn pages() -> Vec<BoxedView> {
    (0..4_u8)
        .map(|index| {
            ColoredBox::new(Color::rgb(10 * index, 20, 30))
                .into_view()
                .boxed()
        })
        .collect()
}

fn page_view(controller: &PageController) -> PageView {
    PageView::new(pager_alternatives(), pages()).controller(controller.clone())
}

/// The probe under a page-sized fixture. Handing the same shape to
/// `replace_root` rebuilds the mounted tree in place, so the probe's state and
/// the page view under it survive; a root of another type would replace the
/// tree and dispose them.
fn root(probe: &SignalProbe) -> Constrain {
    Constrain::tight(Size::new(PAGE, PAGE)).child(probe.view())
}

fn mounted(probe: &SignalProbe) -> Tester {
    Tester::mount(root(probe))
}

#[test]
fn page_change_writes_a_signal_after_the_frame() {
    let controller = PageController::new();
    let probe = {
        let controller = controller.clone();
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            page_view(&controller).on_page_changed(move |ctx, page| count.set(ctx, page as u32))
        })
    };
    let mut t = mounted(&probe);

    controller.jump_to_page(2).expect("no build runs");
    assert_eq!(
        probe.value(),
        Ok(0),
        "the listener records, it does not call"
    );

    let ((), log) = flui_testing::log_capture::capture(|| t.pump());
    assert_eq!(probe.value(), Ok(2), "delivered after the frame");
    assert!(
        !log.contains("refused"),
        "the write did not run inside a build: {log}"
    );

    t.pump();
    assert_eq!(probe.reads(), [0, 2], "and the reader rebuilt once");
    t.finish();
}

#[test]
fn page_changes_in_one_frame_are_delivered_in_order() {
    let controller = PageController::new();
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let probe = {
        let controller = controller.clone();
        let delivered = Rc::clone(&delivered);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let delivered = Rc::clone(&delivered);
            page_view(&controller).on_page_changed(move |ctx, page| {
                delivered.borrow_mut().push(page);
                count.update(ctx, |n| *n = *n * 10 + page as u32)
            })
        })
    };
    let mut t = mounted(&probe);

    controller.jump_to_page(1).expect("no build runs");
    controller.jump_to_page(2).expect("no build runs");
    t.pump();

    assert_eq!(*delivered.borrow(), [1, 2], "both pages, in order");
    assert_eq!(probe.value(), Ok(12), "each wrote through its own ctx");
    t.finish();
}

/// Counts its drops, so a test can see when a callback's captures go.
struct DropProbe(Rc<Cell<u32>>);

impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// A change recorded, then the page view unmounted by its parent's rebuild
/// before its own rebuild could hand the page to the post-frame lane: the
/// page is never queued, never delivered, and the callback's captures are
/// released with the state.
#[test]
fn a_page_view_unmounted_before_it_rebuilds_drops_its_recorded_change() {
    let controller = PageController::new();
    let show = Rc::new(Cell::new(true));
    let drops = Rc::new(Cell::new(0));
    let probe = {
        let controller = controller.clone();
        let show = Rc::clone(&show);
        let drops = Rc::clone(&drops);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            if !show.get() {
                return SizedBox::shrink().into_view().boxed();
            }
            let held = DropProbe(Rc::clone(&drops));
            page_view(&controller)
                .on_page_changed(move |ctx, page| {
                    let _held = &held;
                    count.set(ctx, page as u32)
                })
                .into_view()
                .boxed()
        })
    };
    let mut t = mounted(&probe);
    let drops_while_mounted = drops.get();

    controller.jump_to_page(2).expect("no build runs");
    show.set(false);
    t.replace_root(root(&probe));
    t.pump();

    assert_eq!(
        probe.value(),
        Ok(0),
        "the pending change was never delivered"
    );
    assert!(
        drops.get() > drops_while_mounted,
        "the mounted callback's capture was released"
    );
    t.finish();
}

/// A page view that queues a page in its own `build` and is then unmounted
/// later in the same frame delivers nothing. Here it is the first item of a
/// lazy list whose offset jumps in the same frame: the build phase rebuilds
/// it (queueing the page), then the list's layout evicts it. `finalize_tree`
/// drops the state before the post-frame lane runs, and the queued entry
/// holds only a weak reference to the delivery target.
#[test]
fn a_page_view_unmounted_after_queueing_a_change_delivers_nothing() {
    const ITEMS: usize = 20;
    let controller = PageController::new();
    let offset = Rc::new(Cell::new(0.0));
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let drops = Rc::new(Cell::new(0));
    let probe = {
        let controller = controller.clone();
        let offset = Rc::clone(&offset);
        let delivered = Rc::clone(&delivered);
        let drops = Rc::clone(&drops);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let controller = controller.clone();
            let delivered = Rc::clone(&delivered);
            let drops = Rc::clone(&drops);
            ListView::builder(ITEMS, PAGE, move |index| {
                if index >= ITEMS {
                    return None;
                }
                if index > 0 {
                    return Some(SizedBox::new(PAGE, PAGE).into_view().boxed());
                }
                let delivered = Rc::clone(&delivered);
                let held = DropProbe(Rc::clone(&drops));
                let pages = page_view(&controller).on_page_changed(move |ctx, page| {
                    let _held = &held;
                    delivered.borrow_mut().push(page);
                    count.set(ctx, page as u32)
                });
                Some(SizedBox::new(PAGE, PAGE).child(pages).into_view().boxed())
            })
            .controller(flui_widgets::ScrollController::with_initial_scroll_offset(
                offset.get(),
            ))
        })
    };
    let mut t = mounted(&probe);
    let drops_while_mounted = drops.get();

    // The page is recorded now. The pump rebuilds the root, moving the
    // list's offset far past the first item; the build phase still reaches
    // the mounted page view, whose `build` queues the page, and the list's
    // layout then evicts it.
    controller.jump_to_page(2).expect("no build runs");
    offset.set(PAGE * 10.0);
    let ((), log) = flui_testing::log_capture::capture(|| t.replace_root(root(&probe)));
    t.pump();

    assert!(
        !log.contains("dropping page changes"),
        "premise: the page was queued, not dropped for want of a lane: {log}"
    );
    assert_eq!(
        *delivered.borrow(),
        [] as [usize; 0],
        "the queued page did not reach the unmounted page view's callback"
    );
    assert_eq!(probe.value(), Ok(0), "and nothing was written");
    assert!(
        drops.get() > drops_while_mounted,
        "the mounted callback's capture was released"
    );
    t.finish();
}

/// A change recorded before a rebuild that installs a new callback reaches
/// the new one: delivery reads the callback when it runs.
#[test]
fn the_latest_callback_receives_a_queued_page_change() {
    let controller = PageController::new();
    let generation = Rc::new(Cell::new(1_u32));
    let probe = {
        let controller = controller.clone();
        let generation = Rc::clone(&generation);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let base = generation.get() * 100;
            page_view(&controller)
                .on_page_changed(move |ctx, page| count.set(ctx, base + page as u32))
        })
    };
    let mut t = mounted(&probe);

    controller.jump_to_page(2).expect("no build runs");
    generation.set(2);
    t.replace_root(root(&probe));
    t.pump();
    assert_eq!(
        probe.value(),
        Ok(202),
        "the rebuilt closure ran, not the old one"
    );
    t.finish();
}

#[test]
fn a_refused_page_change_write_is_reported_not_panicked() {
    let controller = PageController::new();
    let probe = {
        let controller = controller.clone();
        SignalProbe::new(move |ProbeSignals { released, .. }| {
            page_view(&controller).on_page_changed(move |ctx, _page| released.set(ctx, 1))
        })
    };
    let mut t = mounted(&probe);

    controller.jump_to_page(1).expect("no build runs");
    let ((), log) = flui_testing::log_capture::capture(|| t.pump());

    assert!(
        log.contains("an event callback's signal write was refused"),
        "the refusal is logged at the dispatch boundary: {log}"
    );
    t.pump();
    assert_eq!(probe.value(), Ok(0), "other state is intact");
    assert_eq!(
        controller.page().map(f64::round),
        Some(1.0),
        "and the page view kept its page"
    );
    t.finish();
}

/// A drag that crosses the halfway point changes the page mid-drag; the
/// frame that delivers the change rebuilds the page view and its
/// `Scrollable`, and the drag must keep scrolling afterwards.
#[test]
fn a_page_change_mid_drag_keeps_the_drag() {
    let controller = PageController::new();
    let probe = {
        let controller = controller.clone();
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            page_view(&controller).on_page_changed(move |ctx, page| count.set(ctx, page as u32))
        })
    };
    let mut t = mounted(&probe);
    let pixels = || controller.position().pixels();

    let touch = HeldPointer::touch();
    let at = |x: f64| LogicalPoint::new(x, 150.0);
    touch.press(&mut t, at(280.0));
    for x in [250.0, 200.0, 100.0] {
        touch.move_to(&mut t, at(x));
    }
    t.pump();
    assert_eq!(probe.value(), Ok(1), "premise: the page changed mid-drag");
    t.pump();

    let before = pixels();
    touch.move_to(&mut t, at(60.0));
    let after = pixels();
    assert!(
        (after - before - 40.0).abs() < 1e-6,
        "the drag still scrolls after the rebuild: {before} -> {after}"
    );
    touch.release(&mut t);
    t.finish();
}

/// Each recorded page is its own post-frame entry, so a callback that
/// panics on one page does not take the pages after it with it: the lane
/// recovers and the next frame delivers the rest, in order. It stays on the widget
/// harness: a step that unwinds poisons the Tester, which takes no panic out of a step
/// (the `lay_out` entry of `docs/gaps.md`).
#[test]
fn a_panicking_page_change_does_not_discard_the_later_pages() {
    let controller = PageController::new();
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let probe = {
        let controller = controller.clone();
        let delivered = Rc::clone(&delivered);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let delivered = Rc::clone(&delivered);
            page_view(&controller).on_page_changed(move |ctx, page| {
                assert_ne!(page, 1, "intentional page-change panic");
                delivered.borrow_mut().push(page);
                count.set(ctx, page as u32)
            })
        })
    };
    let mut app = crate::common::lay_out(probe.view(), crate::common::tight(PAGE, PAGE));

    controller.jump_to_page(1).expect("no build runs");
    controller.jump_to_page(2).expect("no build runs");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()));
    assert!(panicked.is_err(), "the callback's panic propagates");
    app.tick();

    assert_eq!(*delivered.borrow(), [2], "the later page still ran");
    assert_eq!(probe.value(), Ok(2));
}

#[test]
fn assistive_page_scroll_settles_on_a_page() {
    use flui_testing::a11y::{Action, ActionRequest};
    let controller = PageController::new();
    let mut app = crate::common::lay_out(page_view(&controller), crate::common::tight(PAGE, PAGE));
    app.enable_semantics();
    app.tick();
    let tree = app.a11y_tree().expect("semantics");
    let node = tree
        .nodes()
        .find(|node| node.supports_action(Action::ScrollRight))
        .expect("page scroll action")
        .id();
    app.invoke_semantics_action(ActionRequest {
        action: Action::ScrollRight,
        target_tree: flui_testing::a11y::TreeId::ROOT,
        target_node: node,
        data: None,
    })
    .expect("scroll");
    assert!(
        controller.scroll_controller().position().is_scrolling(),
        "assistive motion has an activity"
    );
    for _ in 0..100 {
        app.pump_for(std::time::Duration::from_millis(16));
    }
    let page = controller.page().expect("page");
    assert!(
        (page - 1.0).abs() < 1e-6,
        "page physics settles the assistive step, at page {page}"
    );
    assert!(!controller.scroll_controller().position().is_scrolling());
}
