//! `ScrollListener`: what an ancestor hears of the scroll views at depth zero below it (a
//! start, each move, an end, a change of extents), which scroll views those are in a nested
//! list and under stacked listeners, and when its callback runs.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Axis;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::AxisDirection;
use flui_testing::scenario::Tester;
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext, IntoView, LifecycleContext, ViewExt, ViewState};
use flui_widgets::{
    Column, ScrollChange, ScrollController, ScrollListener, ScrollNotification, ScrollView,
    Scrollbar, SingleChildScrollView, SizedBox,
};

use crate::common::contact::Contact;
use crate::common::{ProbeSignals, SignalProbe};
use crate::nested_scroll::{Device, at, framed, seq, show};

/// The box every case lays out in.
const SIDE: f64 = 300.0;

/// What a listener heard, in order.
type Heard = Rc<RefCell<Vec<ScrollNotification>>>;

fn heard() -> Heard {
    Rc::new(RefCell::new(Vec::new()))
}

/// A listener over `child` that records into `log`.
fn recording(log: &Heard, child: impl IntoView) -> ScrollListener {
    let log = Rc::clone(log);
    ScrollListener::new(child).on_scroll(move |_ctx, notification| {
        log.borrow_mut().push(notification);
    })
}

/// A vertical scroll view of `extent` logical pixels of content.
fn column(controller: &ScrollController, extent: f64) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(controller.clone())
        .child(SizedBox::new(SIDE, extent))
}

fn mount(view: impl IntoView) -> Tester {
    show(SIDE, SIDE, view)
}

/// `view` as the root [`mount`] gives it, for a `replace_root` that rebuilds in place.
fn root(view: impl IntoView) -> impl IntoView {
    framed(SIDE, SIDE, view)
}

fn changes(log: &Heard) -> Vec<ScrollChange> {
    log.borrow().iter().map(|heard| heard.change).collect()
}

/// The sum of the deltas of every move in `log`.
fn travelled(log: &Heard) -> f64 {
    log.borrow()
        .iter()
        .filter_map(|heard| match heard.change {
            ScrollChange::Moved { delta } => Some(delta),
            _ => None,
        })
        .sum()
}

/// Every `Started` is followed by one `Ended` before the next, and none is left open.
fn assert_scrolls_are_paired(log: &Heard) {
    let mut open = false;
    for change in changes(log) {
        match change {
            ScrollChange::Started => {
                assert!(!open, "a scroll started inside another: {log:?}");
                open = true;
            }
            ScrollChange::Ended => {
                assert!(open, "a scroll ended that never started: {log:?}");
                open = false;
            }
            _ => {}
        }
    }
    assert!(!open, "a scroll never ended: {log:?}");
}

/// A drag is heard to start, to move by each step it scrolls, and to end, with the metrics of
/// the scroll view after each change.
#[test]
fn a_listener_hears_a_drag_start_move_and_end() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    assert_eq!(
        changes(&log),
        [ScrollChange::ExtentsChanged],
        "the first layout gives the scroll view its extents"
    );
    assert_eq!(log.borrow()[0].metrics.max_scroll_extent, 700.0);
    log.borrow_mut().clear();

    t.perform(&seq::slow(Device::Touch, at(150.0, 250.0), at(150.0, 50.0)));
    t.settle();

    let all = changes(&log);
    assert_eq!(all.first(), Some(&ScrollChange::Started), "{log:?}");
    assert_eq!(all.last(), Some(&ScrollChange::Ended), "{log:?}");
    assert_scrolls_are_paired(&log);
    assert!(
        scroll.pixels() > 100.0,
        "the drag scrolled: {}",
        scroll.pixels()
    );
    assert!(
        (travelled(&log) - scroll.pixels()).abs() < 1e-9,
        "the moves add up to where the offset is: {} against {}",
        travelled(&log),
        scroll.pixels()
    );
    let mut pixels = 0.0;
    for notification in log.borrow().iter() {
        assert_eq!(notification.axis_direction, AxisDirection::TopToBottom);
        assert_eq!(notification.metrics.max_scroll_extent, 700.0);
        assert_eq!(notification.metrics.viewport_dimension, SIDE);
        if let ScrollChange::Moved { delta } = notification.change {
            pixels += delta;
            assert!(
                (notification.metrics.pixels - pixels).abs() < 1e-9,
                "a move carries the offset it moved to: {notification:?}"
            );
        }
    }
    t.finish();
}

/// A fling keeps moving the offset after the contact lifts, and the listener hears every
/// step of it before the end.
#[test]
fn a_listener_hears_a_fling_to_its_rest() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 5000.0)));
    t.perform(&seq::fling(
        Device::Touch,
        at(150.0, 250.0),
        at(150.0, 50.0),
    ));
    let at_release = scroll.pixels();
    t.settle();
    assert!(
        scroll.pixels() > at_release + 50.0,
        "the fling carried on: {at_release} then {}",
        scroll.pixels()
    );
    assert_scrolls_are_paired(&log);
    assert_eq!(changes(&log).last(), Some(&ScrollChange::Ended), "{log:?}");
    assert!((travelled(&log) - scroll.pixels()).abs() < 1e-9, "{log:?}");
    t.finish();
}

/// A jump moves the offset outside any scroll: one move, no start and no end. A jump to
/// where the offset already is says nothing.
#[test]
fn a_jump_is_heard_as_one_move_outside_any_scroll() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    log.borrow_mut().clear();
    scroll.jump_to(120.0).expect("no build is running");
    assert_eq!(
        changes(&log),
        [ScrollChange::Moved { delta: 120.0 }],
        "heard in the call that jumped"
    );
    assert_eq!(log.borrow()[0].metrics.pixels, 120.0);
    scroll.jump_to(120.0).expect("no build is running");
    scroll.jump_to(20.0).expect("no build is running");
    t.pump();
    assert_eq!(
        changes(&log),
        [
            ScrollChange::Moved { delta: 120.0 },
            ScrollChange::Moved { delta: -100.0 }
        ]
    );
    t.finish();
}

/// A wheel notch is a scroll of its own: a start, its moves and an end.
#[test]
fn a_listener_hears_a_wheel_notch_as_a_scroll() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    log.borrow_mut().clear();
    t.perform(&seq::notch(at(150.0, 150.0), 1.0));
    t.settle();
    assert!(scroll.pixels() > 0.0, "the notch scrolled");
    assert_eq!(
        changes(&log).first(),
        Some(&ScrollChange::Started),
        "{log:?}"
    );
    assert_scrolls_are_paired(&log);
    assert!((travelled(&log) - scroll.pixels()).abs() < 1e-9, "{log:?}");
    t.finish();
}

/// Content that grows or shrinks is heard as a change of extents after the frame that laid
/// it out, and an offset the new range clamps is heard to move.
#[test]
fn a_listener_hears_the_extents_change_and_the_clamp_that_follows() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    log.borrow_mut().clear();
    t.replace_root(root(recording(&log, column(&scroll, 2000.0))));
    t.pump();
    assert_eq!(changes(&log), [ScrollChange::ExtentsChanged], "{log:?}");
    assert_eq!(log.borrow()[0].metrics.max_scroll_extent, 1700.0);

    scroll.jump_to(1700.0).expect("no build is running");
    log.borrow_mut().clear();
    t.replace_root(root(recording(&log, column(&scroll, 500.0))));
    t.pump();
    assert_eq!(
        changes(&log),
        [
            ScrollChange::ExtentsChanged,
            ScrollChange::Moved { delta: -1500.0 }
        ],
        "{log:?}"
    );
    assert!(
        log.borrow()
            .iter()
            .all(|heard| heard.metrics.max_scroll_extent == 200.0 && heard.metrics.pixels == 200.0),
        "both carry the metrics after the layout: {log:?}"
    );
    t.finish();
}

/// A horizontal strip inside a vertical list, a listener over the list and one around the
/// strip.
fn nested(
    outer: &ScrollController,
    inner: &ScrollController,
    over_list: &Heard,
    around_strip: &Heard,
) -> BoxedView {
    let strip = SingleChildScrollView::new()
        .scroll_direction(Axis::Horizontal)
        .controller(inner.clone())
        .child(SizedBox::new(3000.0, 100.0));
    recording(
        over_list,
        SingleChildScrollView::new()
            .controller(outer.clone())
            .child(Column::new(vec![
                SizedBox::new(SIDE, 100.0)
                    .child(recording(around_strip, strip))
                    .boxed(),
                SizedBox::new(SIDE, 2900.0).boxed(),
            ])),
    )
    .boxed()
}

/// In a nested list each listener hears the scroll view no other scroll view separates it
/// from: the one over the list hears the list, the one around the strip hears the strip.
#[test]
fn a_listener_hears_the_scroll_view_at_depth_zero_of_a_nested_list() {
    let (outer, inner) = (ScrollController::new(), ScrollController::new());
    let (over_list, around_strip) = (heard(), heard());
    let mut t = mount(nested(&outer, &inner, &over_list, &around_strip));
    assert_eq!(changes(&over_list), [ScrollChange::ExtentsChanged]);
    assert_eq!(changes(&around_strip), [ScrollChange::ExtentsChanged]);
    over_list.borrow_mut().clear();
    around_strip.borrow_mut().clear();

    inner.jump_to(400.0).expect("no build is running");
    assert!(
        over_list.borrow().is_empty(),
        "the strip is one scroll view deeper"
    );
    assert_eq!(
        changes(&around_strip),
        [ScrollChange::Moved { delta: 400.0 }]
    );
    assert_eq!(
        around_strip.borrow()[0].axis_direction,
        AxisDirection::LeftToRight
    );

    outer.jump_to(50.0).expect("no build is running");
    assert_eq!(changes(&over_list), [ScrollChange::Moved { delta: 50.0 }]);
    assert_eq!(
        over_list.borrow()[0].axis_direction,
        AxisDirection::TopToBottom
    );
    assert_eq!(
        around_strip.borrow().len(),
        1,
        "the list is not below the strip"
    );

    // A drag along the strip scrolls the strip alone, and only its listener hears it.
    over_list.borrow_mut().clear();
    around_strip.borrow_mut().clear();
    t.perform(&seq::slow(Device::Touch, at(250.0, 25.0), at(50.0, 25.0)));
    t.settle();
    assert!(over_list.borrow().is_empty(), "{over_list:?}");
    assert_eq!(
        changes(&around_strip).first(),
        Some(&ScrollChange::Started),
        "{around_strip:?}"
    );
    assert_scrolls_are_paired(&around_strip);
    t.finish();
}

/// Listeners stacked over one scroll view all hear it, a bar among them still follows it,
/// and one that absorbs keeps it from those above.
#[test]
fn stacked_listeners_all_hear_until_one_absorbs() {
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let stacked = |absorb: bool| {
        recording(
            &upper,
            Scrollbar::new(recording(&lower, column(&scroll, 1000.0)).absorb(absorb)),
        )
    };
    let mut t = mount(stacked(false));
    upper.borrow_mut().clear();
    lower.borrow_mut().clear();
    scroll.jump_to(10.0).expect("no build is running");
    assert_eq!(changes(&upper), [ScrollChange::Moved { delta: 10.0 }]);
    assert_eq!(changes(&lower), [ScrollChange::Moved { delta: 10.0 }]);

    t.replace_root(root(stacked(true)));
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(upper.borrow().len(), 1, "absorbed below: {upper:?}");
    assert_eq!(
        changes(&lower),
        [
            ScrollChange::Moved { delta: 10.0 },
            ScrollChange::Moved { delta: 20.0 }
        ]
    );

    t.replace_root(root(stacked(false)));
    scroll.jump_to(60.0).expect("no build is running");
    assert_eq!(
        changes(&upper),
        [
            ScrollChange::Moved { delta: 10.0 },
            ScrollChange::Moved { delta: 30.0 }
        ],
        "heard again from where the offset is now"
    );
    assert_eq!(lower.borrow().len(), 3);
    t.finish();
}

/// One listener over two lists side by side in one column hears both.
#[test]
fn a_listener_hears_every_scroll_view_at_depth_zero() {
    let (first, second) = (ScrollController::new(), ScrollController::new());
    let log = heard();
    let half = |controller: &ScrollController, extent: f64| {
        SizedBox::new(SIDE, 150.0)
            .child(column(controller, extent))
            .boxed()
    };
    let mut t = mount(recording(
        &log,
        Column::new(vec![half(&first, 1000.0), half(&second, 2000.0)]),
    ));
    log.borrow_mut().clear();
    first.jump_to(10.0).expect("no build is running");
    second.jump_to(20.0).expect("no build is running");
    let extents: Vec<(f64, f64)> = log
        .borrow()
        .iter()
        .map(|heard| (heard.metrics.pixels, heard.metrics.max_scroll_extent))
        .collect();
    assert_eq!(extents, [(10.0, 850.0), (20.0, 1850.0)]);
    t.pump();
    t.finish();
}

/// The callback writes a signal in the dispatch that scrolled, and the frame after shows it.
#[test]
fn the_callback_writes_a_signal_in_the_dispatch_that_scrolled() {
    let scroll = ScrollController::new();
    let probe = {
        let scroll = scroll.clone();
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            ScrollListener::new(column(&scroll, 1000.0)).on_scroll(move |ctx, notification| {
                count.set(ctx, notification.metrics.pixels as u32)
            })
        })
    };
    let mut t = mount(probe.view());
    scroll.jump_to(42.0).expect("no build is running");
    assert_eq!(probe.value(), Ok(42), "written before any frame");
    t.pump();
    t.finish();
}

/// A scroll view whose controller is replaced in the middle of a drag is heard to end, though
/// the replacement runs inside a build: the end waits for the frame and the callback's write
/// lands. The listener then follows the new controller.
#[test]
fn a_scroll_view_replaced_mid_scroll_is_heard_to_end_after_the_build() {
    let (first, second) = (ScrollController::new(), ScrollController::new());
    let log = heard();
    let ends = Rc::new(RefCell::new(0_u32));
    let probe_of = |controller: &ScrollController| {
        let (controller, log, ends) = (controller.clone(), Rc::clone(&log), Rc::clone(&ends));
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let (log, ends) = (Rc::clone(&log), Rc::clone(&ends));
            ScrollListener::new(column(&controller, 1000.0)).on_scroll(move |ctx, notification| {
                log.borrow_mut().push(notification);
                if notification.change == ScrollChange::Ended {
                    *ends.borrow_mut() += 1;
                    return count.set(ctx, *ends.borrow());
                }
                Ok(())
            })
        })
    };
    let probe = probe_of(&first);
    let mut t = mount(probe.view());
    log.borrow_mut().clear();
    let finger = Contact::touch();
    finger.press(&mut t, LogicalPoint::new(150.0, 250.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 200.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    assert_eq!(
        changes(&log).first(),
        Some(&ScrollChange::Started),
        "{log:?}"
    );
    assert!(first.pixels() > 0.0, "the drag scrolls");
    assert!(!changes(&log).contains(&ScrollChange::Ended), "{log:?}");

    // The same probe type with another controller: the list's state stays, its controller
    // is swapped.
    let swapped = probe_of(&second);
    t.replace_root(root(swapped.view()));
    t.pump();
    finger.release(&mut t);
    t.settle();
    assert_scrolls_are_paired(&log);
    assert_eq!(*ends.borrow(), 1, "one end for the one start: {log:?}");
    // The incoming controller's first layout is heard in the frame that laid it out.
    assert_eq!(
        changes(&log).last(),
        Some(&ScrollChange::ExtentsChanged),
        "{log:?}"
    );
    assert_eq!(
        swapped.value(),
        Ok(1),
        "the end wrote its signal after the build"
    );

    log.borrow_mut().clear();
    second.jump_to(70.0).expect("no build is running");
    first.jump_to(5.0).expect("no build is running");
    assert_eq!(
        changes(&log),
        [ScrollChange::Moved { delta: 70.0 }],
        "the new controller is followed and the old one left"
    );
    t.finish();
}

/// A scroll view unmounted in the middle of a drag is heard to end.
#[test]
fn a_scroll_view_unmounted_mid_scroll_is_heard_to_end() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0).boxed()));
    log.borrow_mut().clear();
    let finger = Contact::touch();
    finger.press(&mut t, LogicalPoint::new(150.0, 250.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 200.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    assert_eq!(
        changes(&log).first(),
        Some(&ScrollChange::Started),
        "{log:?}"
    );

    t.replace_root(root(recording(&log, SizedBox::new(SIDE, SIDE).boxed())));
    t.pump();
    assert_eq!(changes(&log).last(), Some(&ScrollChange::Ended), "{log:?}");
    assert_scrolls_are_paired(&log);
    finger.release(&mut t);
    scroll.jump_to(0.0).expect("no build is running");
    assert_eq!(
        changes(&log).last(),
        Some(&ScrollChange::Ended),
        "left for good"
    );
    t.finish();
}

/// A recording listener over a list whose content is as long as `extent` says.
#[derive(Clone, StatefulView)]
struct Resized {
    extent: SharedSignal<f64>,
    scroll: ScrollController,
    log: Heard,
}

struct ResizedState {
    extent: SharedSignal<f64>,
}

impl StatefulView for Resized {
    type State = ResizedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ResizedState {
            extent: self.extent.clone(),
        }
    }
}

impl ViewState<Resized> for ResizedState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.extent.bind(ctx);
    }

    fn build(&self, view: &Resized, ctx: &dyn BuildContext) -> impl IntoView {
        let log = Rc::clone(&view.log);
        ScrollListener::new(column(&view.scroll, view.extent.get(ctx))).on_scroll(
            move |_ctx, notification| {
                log.borrow_mut().push(notification);
                assert!(
                    notification.change != ScrollChange::ExtentsChanged
                        || notification.metrics.max_scroll_extent != 200.0,
                    "intentional scroll-listener panic"
                );
            },
        )
    }
}

impl std::fmt::Debug for Resized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resized")
    }
}

impl std::fmt::Debug for ResizedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResizedState")
    }
}

/// A callback that panics on the change of extents does not cost the move that the same
/// layout clamped: both are delivered, and the panic leaves once they are. It stays on the
/// widget harness: the scenario tester has no step that hands back the panic it raised (the
/// `lay_out` entry of `docs/gaps.md`).
#[test]
fn a_panicking_callback_does_not_cost_the_notification_beside_it() {
    let scroll = ScrollController::new();
    let log = heard();
    let extent = SharedSignal::new(2000.0);
    let mut app = crate::common::lay_out(
        Resized {
            extent: extent.clone(),
            scroll: scroll.clone(),
            log: Rc::clone(&log),
        },
        crate::common::tight(SIDE, SIDE),
    );
    app.tick();
    scroll.jump_to(1700.0).expect("no build is running");
    log.borrow_mut().clear();

    extent.update(|extent| *extent = 500.0);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()));
    assert!(panicked.is_err(), "the callback's panic propagates");
    assert_eq!(
        changes(&log),
        [
            ScrollChange::ExtentsChanged,
            ScrollChange::Moved { delta: -1500.0 }
        ]
    );
    // The listener still hears.
    scroll.jump_to(0.0).expect("no build is running");
    assert_eq!(
        changes(&log).last(),
        Some(&ScrollChange::Moved { delta: -200.0 })
    );
}
