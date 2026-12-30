//! `ScrollListener`: what an ancestor hears of the scroll views at depth zero below it (a
//! start, each move, an end, a change of extents), which scroll views those are in a nested
//! list and under stacked listeners, and when its callback runs.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Axis;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::AxisDirection;
use flui_testing::scenario::{HeldPointer, Tester};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext, IntoView, LifecycleContext, ViewExt, ViewState};
use flui_widgets::{
    Column, ScrollChange, ScrollController, ScrollListener, ScrollNotification, ScrollView,
    Scrollbar, SingleChildScrollView, SizedBox,
};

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
            ScrollChange::Moved { delta: -1500.0 },
            ScrollChange::ExtentsChanged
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

/// Listeners stacked over one scroll view all hear it, through a bar that sits among them,
/// and one that absorbs keeps it from those above. A controller handed over in the frame
/// that changes who absorbs is the one each listener follows from then on.
#[test]
fn stacked_listeners_all_hear_until_one_absorbs() {
    let (scroll, other) = (ScrollController::new(), ScrollController::new());
    let (upper, lower) = (heard(), heard());
    let stacked = |absorb: bool, controller: &ScrollController| {
        recording(
            &upper,
            Scrollbar::new(recording(&lower, column(controller, 1000.0)).absorb(absorb)),
        )
    };
    let mut t = mount(stacked(false, &scroll));
    upper.borrow_mut().clear();
    lower.borrow_mut().clear();
    scroll.jump_to(10.0).expect("no build is running");
    assert_eq!(changes(&upper), [ScrollChange::Moved { delta: 10.0 }]);
    assert_eq!(changes(&lower), [ScrollChange::Moved { delta: 10.0 }]);

    t.replace_root(root(stacked(true, &other)));
    upper.borrow_mut().clear();
    lower.borrow_mut().clear();
    other.jump_to(30.0).expect("no build is running");
    scroll.jump_to(0.0).expect("no build is running");
    assert!(upper.borrow().is_empty(), "absorbed below: {upper:?}");
    assert_eq!(
        changes(&lower),
        [ScrollChange::Moved { delta: 30.0 }],
        "the lower listener follows the controller handed over, and it alone"
    );

    t.replace_root(root(stacked(false, &other)));
    other.jump_to(60.0).expect("no build is running");
    assert_eq!(
        changes(&upper),
        [ScrollChange::Moved { delta: 30.0 }],
        "heard again from where the offset is now"
    );
    assert_eq!(lower.borrow().len(), 2);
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

/// A scroll view whose controller is replaced in the middle of a drag is heard to end, in a
/// call whose write lands. The listener then follows the new controller.
#[test]
fn a_scroll_view_whose_controller_is_replaced_mid_scroll_is_heard_to_end() {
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
    let finger = HeldPointer::touch();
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
    assert_eq!(swapped.value(), Ok(1), "the end wrote its signal");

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
    let finger = HeldPointer::touch();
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

/// A listener that a lower one starts to absorb in the middle of a drag hears the scroll end,
/// and hears it start when the lower one lets it through again. Each is heard in the frame
/// that changed the listeners, in a call whose write is accepted.
#[test]
fn a_listener_absorbed_mid_scroll_hears_the_end_and_a_start_when_let_back() {
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let writes: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let probe_of = |absorb: bool| {
        let (scroll, upper, lower) = (scroll.clone(), Rc::clone(&upper), Rc::clone(&lower));
        let writes = Rc::clone(&writes);
        SignalProbe::new(move |ProbeSignals { count, .. }| {
            let (upper, writes) = (Rc::clone(&upper), Rc::clone(&writes));
            ScrollListener::new(recording(&lower, column(&scroll, 1000.0)).absorb(absorb))
                .on_scroll(move |ctx, notification| {
                    upper.borrow_mut().push(notification);
                    let heard_so_far = upper.borrow().len() as u32;
                    let written = count.set(ctx, heard_so_far);
                    writes.borrow_mut().push(written.is_ok());
                    written
                })
        })
    };
    let mut t = mount(probe_of(false).view());
    upper.borrow_mut().clear();
    lower.borrow_mut().clear();
    writes.borrow_mut().clear();
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(150.0, 250.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 200.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 150.0));
    assert_eq!(
        changes(&upper).first(),
        Some(&ScrollChange::Started),
        "{upper:?}"
    );
    assert!(!changes(&upper).contains(&ScrollChange::Ended), "{upper:?}");

    let absorbing = probe_of(true);
    t.replace_root(root(absorbing.view()));
    assert_eq!(
        changes(&upper).last(),
        Some(&ScrollChange::Ended),
        "the scroll view left in the middle of its scroll: {upper:?}"
    );
    assert_scrolls_are_paired(&upper);
    assert!(
        !changes(&lower).contains(&ScrollChange::Ended),
        "the lower listener still follows the drag: {lower:?}"
    );
    let heard_before = upper.borrow().len();
    assert_eq!(
        absorbing.value(),
        Ok(heard_before as u32),
        "the end wrote its signal"
    );
    let at_absorb = scroll.pixels();
    finger.move_to(&mut t, LogicalPoint::new(150.0, 120.0));
    assert!(scroll.pixels() > at_absorb, "the drag goes on");
    assert_eq!(upper.borrow().len(), heard_before, "absorbed below");

    let let_back = probe_of(false);
    t.replace_root(root(let_back.view()));
    assert_eq!(
        changes(&upper).last(),
        Some(&ScrollChange::Started),
        "taken up in the middle of its scroll: {upper:?}"
    );
    assert_eq!(upper.borrow().len(), heard_before + 1);
    assert_eq!(let_back.value(), Ok(heard_before as u32 + 1));
    let at_return = scroll.pixels();
    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    let step = scroll.pixels() - at_return;
    assert!(step > 0.0, "the drag goes on");
    assert_eq!(
        changes(&upper).last(),
        Some(&ScrollChange::Moved { delta: step }),
        "a move is measured from where the offset was when the listener took the view up"
    );
    finger.release(&mut t);
    t.settle();
    assert_eq!(changes(&upper).last(), Some(&ScrollChange::Ended));
    assert_scrolls_are_paired(&upper);
    assert_scrolls_are_paired(&lower);
    assert!(
        writes.borrow().iter().all(|accepted| *accepted),
        "every write was accepted: {writes:?}"
    );
    assert_eq!(writes.borrow().len(), upper.borrow().len());
    t.finish();
}

/// A scroll view mounted again around the controller it had is followed once: one move is
/// heard once.
#[test]
fn a_scroll_view_remounted_with_its_controller_is_heard_once() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0).boxed()));
    // Another type at the listener's child: the list below it is mounted anew.
    t.replace_root(root(recording(
        &log,
        SizedBox::new(SIDE, SIDE)
            .child(column(&scroll, 1000.0))
            .boxed(),
    )));
    t.pump();
    log.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(changes(&log), [ScrollChange::Moved { delta: 30.0 }]);
    t.finish();
}

/// A scroll view that leaves does not disturb what the listener hears of the one beside it:
/// a drag under way is heard to go on, with no end and no second start.
#[test]
fn a_scroll_view_that_leaves_does_not_interrupt_the_one_beside_it() {
    let (first, second) = (ScrollController::new(), ScrollController::new());
    let log = heard();
    let half = |child: BoxedView| SizedBox::new(SIDE, 150.0).child(child).boxed();
    let mut t = mount(recording(
        &log,
        Column::new(vec![
            half(column(&first, 1000.0).boxed()),
            half(column(&second, 2000.0).boxed()),
        ]),
    ));
    log.borrow_mut().clear();
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(150.0, 140.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 60.0));
    assert_eq!(
        changes(&log).first(),
        Some(&ScrollChange::Started),
        "{log:?}"
    );

    t.replace_root(root(recording(
        &log,
        Column::new(vec![
            half(column(&first, 1000.0).boxed()),
            half(SizedBox::new(SIDE, 10.0).boxed()),
        ]),
    )));
    t.pump();
    let at_leave = first.pixels();
    finger.move_to(&mut t, LogicalPoint::new(150.0, 40.0));
    assert!(first.pixels() > at_leave, "the drag goes on");
    let all = changes(&log);
    assert_eq!(
        all.iter()
            .filter(|change| matches!(change, ScrollChange::Started | ScrollChange::Ended))
            .count(),
        1,
        "one start and nothing else of the kind: {log:?}"
    );
    finger.release(&mut t);
    t.settle();
    assert_scrolls_are_paired(&log);
    assert!((travelled(&log) - first.pixels()).abs() < 1e-9, "{log:?}");
    t.finish();
}

/// A listener whose `absorb` follows a signal, over a child view built once.
#[derive(Clone, StatefulView)]
struct Absorbing {
    absorb: SharedSignal<bool>,
    log: Heard,
    child: BoxedView,
}

struct AbsorbingState {
    absorb: Signal<bool>,
}

impl StatefulView for Absorbing {
    type State = AbsorbingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        AbsorbingState {
            absorb: self.absorb.bind(ctx),
        }
    }
}

impl ViewState<Absorbing> for AbsorbingState {
    fn build(&self, view: &Absorbing, ctx: &dyn BuildContext) -> impl IntoView {
        recording(&view.log, view.child.clone()).absorb(self.absorb.get(ctx))
    }
}

impl std::fmt::Debug for Absorbing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Absorbing")
    }
}

impl std::fmt::Debug for AbsorbingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AbsorbingState")
    }
}

/// A listener that starts to absorb reaches the scroll view under it though nothing else of
/// that scroll view changed: the view the listener wraps is the one it wrapped before.
#[test]
fn a_change_of_absorb_reaches_a_scroll_view_nothing_else_rebuilds() {
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let absorb = SharedSignal::new(false);
    let mut t = mount(recording(
        &upper,
        Absorbing {
            absorb: absorb.clone(),
            log: Rc::clone(&lower),
            child: column(&scroll, 1000.0).boxed(),
        },
    ));
    upper.borrow_mut().clear();
    lower.borrow_mut().clear();
    scroll.jump_to(10.0).expect("no build is running");
    assert_eq!(changes(&upper), [ScrollChange::Moved { delta: 10.0 }]);

    absorb.update(|absorb| *absorb = true);
    t.pump();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(upper.borrow().len(), 1, "absorbed below: {upper:?}");
    assert_eq!(lower.borrow().len(), 2);

    absorb.update(|absorb| *absorb = false);
    t.pump();
    scroll.jump_to(60.0).expect("no build is running");
    assert_eq!(
        changes(&upper),
        [
            ScrollChange::Moved { delta: 10.0 },
            ScrollChange::Moved { delta: 30.0 }
        ]
    );
    assert_eq!(lower.borrow().len(), 3);
    t.finish();
}

/// The view's debug form says whether it has a callback and whether it absorbs.
#[test]
fn a_listener_s_debug_form_names_its_callback_and_absorb() {
    let bare = format!("{:?}", ScrollListener::new(SizedBox::new(1.0, 1.0)));
    assert!(bare.starts_with("ScrollListener {"), "{bare}");
    assert!(bare.contains("has_on_scroll: false"), "{bare}");
    assert!(bare.contains("absorb: false"), "{bare}");
    let set = format!(
        "{:?}",
        recording(&heard(), SizedBox::new(1.0, 1.0)).absorb(true)
    );
    assert!(set.contains("has_on_scroll: true"), "{set}");
    assert!(set.contains("absorb: true"), "{set}");
}

/// A recording listener over a list whose content is as long as `extent` says.
#[derive(Clone, StatefulView)]
struct Resized {
    extent: SharedSignal<f64>,
    scroll: ScrollController,
    log: Heard,
}

struct ResizedState {
    extent: Signal<f64>,
}

impl StatefulView for Resized {
    type State = ResizedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ResizedState {
            extent: self.extent.bind(ctx),
        }
    }
}

impl ViewState<Resized> for ResizedState {
    fn build(&self, view: &Resized, ctx: &dyn BuildContext) -> impl IntoView {
        let log = Rc::clone(&view.log);
        ScrollListener::new(column(&view.scroll, self.extent.get(ctx))).on_scroll(
            move |_ctx, notification| {
                log.borrow_mut().push(notification);
                assert!(
                    notification.change != ScrollChange::Moved { delta: -1500.0 },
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

/// A callback that panics on the move an extents change clamped does not cost the change of
/// extents after it: both are delivered, and the panic leaves once they are. It stays on the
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
            ScrollChange::Moved { delta: -1500.0 },
            ScrollChange::ExtentsChanged
        ]
    );
    // The listener still hears.
    scroll.jump_to(0.0).expect("no build is running");
    assert_eq!(
        changes(&log).last(),
        Some(&ScrollChange::Moved { delta: -200.0 })
    );
}

/// Two scroll views that share one controller share its position, and a listener over both
/// hears a move of it once.
#[test]
fn a_position_two_scroll_views_share_is_heard_once() {
    let scroll = ScrollController::new();
    let log = heard();
    let half = || {
        SizedBox::new(SIDE, 150.0)
            .child(column(&scroll, 1000.0))
            .boxed()
    };
    let mut t = mount(recording(&log, Column::new(vec![half(), half()])));
    log.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(changes(&log), [ScrollChange::Moved { delta: 30.0 }]);
    t.pump();
    t.finish();
}

/// A listener rebuilt with another callback calls that one from then on.
#[test]
fn a_rebuilt_listener_calls_its_latest_callback() {
    let scroll = ScrollController::new();
    let (before, after) = (heard(), heard());
    let mut t = mount(recording(&before, column(&scroll, 1000.0)));
    t.replace_root(root(recording(&after, column(&scroll, 1000.0))));
    before.borrow_mut().clear();
    after.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert!(before.borrow().is_empty(), "{before:?}");
    assert_eq!(changes(&after), [ScrollChange::Moved { delta: 30.0 }]);
    t.finish();
}

/// A callback that panics on the end of a scroll view a lower listener took from it in the
/// middle of an animation is not swallowed. The end is heard while the scroll view meets its
/// new listeners, so the tree recovers from the panic there, with the error view in the
/// scroll view's place.
#[test]
fn a_panic_at_the_end_of_a_scroll_view_taken_mid_scroll_is_not_swallowed() {
    if crate::common::is_not_for_recomputation(
        "a build panics once, so a reassemble builds what the error view stands for",
    ) {
        return;
    }
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let absorb = SharedSignal::new(false);
    let panicking = {
        let upper = Rc::clone(&upper);
        ScrollListener::new(Absorbing {
            absorb: absorb.clone(),
            log: Rc::clone(&lower),
            child: column(&scroll, 1000.0).boxed(),
        })
        .on_scroll(move |_ctx, notification| {
            upper.borrow_mut().push(notification);
            assert!(
                notification.change != ScrollChange::Ended,
                "intentional scroll-listener panic"
            );
        })
    };
    let mut t = mount(panicking);
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    t.pump_for(Duration::from_millis(100));
    assert!(
        changes(&upper).contains(&ScrollChange::Started),
        "the animation is a scroll: {upper:?}"
    );
    assert!(!changes(&upper).contains(&ScrollChange::Ended), "{upper:?}");
    let error_views = |t: &mut Tester| t.frame().render_all::<flui_objects::RenderErrorBox>().len();
    assert_eq!(error_views(&mut t), 0);

    absorb.update(|absorb| *absorb = true);
    t.pump();
    assert_eq!(changes(&upper).last(), Some(&ScrollChange::Ended));
    assert_eq!(
        error_views(&mut t),
        1,
        "the panic reached the hook that changed the listeners"
    );
    t.finish();
}

/// A listener unmounted with its scroll view in the middle of a drag hears the scroll end:
/// the scroll view below it is disposed first.
#[test]
fn a_listener_unmounted_with_its_scroll_view_mid_scroll_hears_the_end() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)).boxed());
    log.borrow_mut().clear();
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(150.0, 250.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 200.0));
    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    assert_eq!(
        changes(&log).first(),
        Some(&ScrollChange::Started),
        "{log:?}"
    );

    t.replace_root(root(SizedBox::new(SIDE, SIDE).boxed()));
    assert_eq!(changes(&log).last(), Some(&ScrollChange::Ended), "{log:?}");
    assert_scrolls_are_paired(&log);
    let heard_at_unmount = log.borrow().len();
    finger.release(&mut t);
    scroll.jump_to(0.0).expect("no build is running");
    assert_eq!(log.borrow().len(), heard_at_unmount, "left for good");
    t.finish();
}

/// A callback that moves the position while it hears the clamp of an extents change is heard
/// at once, and the change of extents after it says where the position is now.
#[test]
fn a_callback_that_jumps_on_a_clamp_is_followed_by_where_the_position_is() {
    let scroll = ScrollController::new();
    let log = heard();
    let jumping = |extent: f64| {
        let (log, scroll) = (Rc::clone(&log), scroll.clone());
        ScrollListener::new(column(&scroll, extent)).on_scroll(move |_ctx, notification| {
            log.borrow_mut().push(notification);
            if matches!(notification.change, ScrollChange::Moved { .. })
                && notification.metrics.max_scroll_extent == 200.0
            {
                scroll.jump_to(0.0).expect("no build is running");
            }
        })
    };
    let mut t = mount(jumping(2000.0));
    scroll.jump_to(1700.0).expect("no build is running");
    log.borrow_mut().clear();
    t.replace_root(root(jumping(500.0)));
    t.pump();
    let heard: Vec<(ScrollChange, f64)> = log
        .borrow()
        .iter()
        .map(|heard| (heard.change, heard.metrics.pixels))
        .collect();
    assert_eq!(
        heard,
        [
            (ScrollChange::Moved { delta: -1500.0 }, 200.0),
            (ScrollChange::Moved { delta: -200.0 }, 0.0),
            (ScrollChange::ExtentsChanged, 0.0),
        ]
    );
    t.finish();
}

/// A scroll view rebuilt to scroll the other way is heard with its new direction.
#[test]
fn a_scroll_view_rebuilt_reversed_is_heard_with_its_new_direction() {
    let scroll = ScrollController::new();
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    t.replace_root(root(recording(&log, column(&scroll, 1000.0).reverse(true))));
    t.pump();
    log.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(changes(&log), [ScrollChange::Moved { delta: 30.0 }]);
    assert_eq!(log.borrow()[0].axis_direction, AxisDirection::BottomToTop);
    t.finish();
}

/// A controller seeded with an offset that is not finite is clamped by its first layout, and
/// no move with a delta that is not finite is heard.
#[test]
fn an_offset_that_is_not_finite_is_never_heard_as_a_move() {
    let scroll = ScrollController::with_initial_scroll_offset(f64::INFINITY);
    let log = heard();
    let mut t = mount(recording(&log, column(&scroll, 1000.0)));
    t.pump();
    assert!(
        log.borrow().iter().all(|heard| match heard.change {
            ScrollChange::Moved { delta } => delta.is_finite(),
            _ => true,
        }),
        "{log:?}"
    );
    assert!(
        changes(&log).contains(&ScrollChange::ExtentsChanged),
        "the first layout is heard: {log:?}"
    );
    t.finish();
}

/// A scroll view that follows two that share a position is heard too.
#[test]
fn a_scroll_view_after_two_that_share_a_position_is_heard() {
    let (shared, own) = (ScrollController::new(), ScrollController::new());
    let log = heard();
    let third = |controller: &ScrollController| {
        SizedBox::new(SIDE, 100.0)
            .child(column(controller, 1000.0))
            .boxed()
    };
    let mut t = mount(recording(
        &log,
        Column::new(vec![third(&shared), third(&shared), third(&own)]),
    ));
    log.borrow_mut().clear();
    own.jump_to(40.0).expect("no build is running");
    shared.jump_to(30.0).expect("no build is running");
    assert_eq!(
        changes(&log),
        [
            ScrollChange::Moved { delta: 40.0 },
            ScrollChange::Moved { delta: 30.0 }
        ]
    );
    t.pump();
    t.finish();
}

/// A callback that moves a scroll view it has just heard end, because a lower listener took
/// it, hears nothing more of it: the listener let go of it before the end was delivered.
#[test]
fn a_scroll_view_heard_to_end_is_let_go_before_the_callback_runs() {
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let absorb = SharedSignal::new(false);
    let jumping = {
        let (upper, scroll) = (Rc::clone(&upper), scroll.clone());
        ScrollListener::new(Absorbing {
            absorb: absorb.clone(),
            log: Rc::clone(&lower),
            child: column(&scroll, 1000.0).boxed(),
        })
        .on_scroll(move |_ctx, notification| {
            upper.borrow_mut().push(notification);
            if notification.change == ScrollChange::Ended {
                // Refused or not, the listener has left this scroll view.
                let _ = scroll.jump_to(0.0);
            }
        })
    };
    let mut t = mount(jumping);
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    t.pump_for(Duration::from_millis(100));
    assert!(scroll.pixels() > 0.0, "the animation scrolls");
    absorb.update(|absorb| *absorb = true);
    t.pump();
    assert_eq!(
        changes(&upper).last(),
        Some(&ScrollChange::Ended),
        "{upper:?}"
    );
    assert_eq!(scroll.pixels(), 0.0, "the callback's jump landed");
    t.finish();
}

/// A callback that panics on the start of a scroll view it is handed in the middle of an
/// animation gives that scroll view back and hears it end: the tree puts the error view in its place, and a
/// later move of its controller is not heard.
#[test]
fn a_panic_at_the_start_of_a_scroll_view_taken_up_mid_scroll_lets_it_go() {
    if crate::common::is_not_for_recomputation(
        "a build panics once, so a reassemble builds what the error view stands for",
    ) {
        return;
    }
    let scroll = ScrollController::new();
    let (upper, lower) = (heard(), heard());
    let absorb = SharedSignal::new(true);
    let armed = Rc::new(std::cell::Cell::new(false));
    let panicking = {
        let (upper, armed) = (Rc::clone(&upper), Rc::clone(&armed));
        ScrollListener::new(Absorbing {
            absorb: absorb.clone(),
            log: Rc::clone(&lower),
            child: column(&scroll, 1000.0).boxed(),
        })
        .on_scroll(move |_ctx, notification| {
            upper.borrow_mut().push(notification);
            assert!(
                !(armed.get() && notification.change == ScrollChange::Started),
                "intentional scroll-listener panic"
            );
        })
    };
    let mut t = mount(panicking);
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    t.pump_for(Duration::from_millis(100));
    assert!(upper.borrow().is_empty(), "absorbed below: {upper:?}");
    assert!(scroll.pixels() > 0.0, "the animation scrolls");

    armed.set(true);
    absorb.update(|absorb| *absorb = false);
    t.pump();
    assert_eq!(
        changes(&upper),
        [ScrollChange::Started, ScrollChange::Ended],
        "the scroll view is given back, so the start is paired"
    );
    assert_eq!(
        t.frame().render_all::<flui_objects::RenderErrorBox>().len(),
        1,
        "the panic reached the hook that changed the listeners"
    );
    let _ = scroll.jump_to(0.0);
    assert_eq!(
        changes(&upper),
        [ScrollChange::Started, ScrollChange::Ended],
        "the listener does not follow a scroll view it holds no seat for"
    );
    t.finish();
}

/// A scroll view over which two listeners sit, shown while `shown` says so.
#[derive(Clone, StatefulView)]
struct Leaving {
    shown: SharedSignal<bool>,
    scroll: ScrollController,
    logs: [Heard; 2],
}

struct LeavingState {
    shown: Signal<bool>,
}

impl StatefulView for Leaving {
    type State = LeavingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        LeavingState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Leaving> for LeavingState {
    fn build(&self, view: &Leaving, ctx: &dyn BuildContext) -> impl IntoView {
        let panicking = |log: &Heard, child: BoxedView| {
            let log = Rc::clone(log);
            ScrollListener::new(child).on_scroll(move |_ctx, notification| {
                log.borrow_mut().push(notification);
                assert!(
                    notification.change != ScrollChange::Ended,
                    "intentional scroll-listener panic"
                );
            })
        };
        let child = if self.shown.get(ctx) {
            column(&view.scroll, 1000.0).boxed()
        } else {
            SizedBox::new(SIDE, SIDE).boxed()
        };
        panicking(&view.logs[0], panicking(&view.logs[1], child).boxed())
    }
}

impl std::fmt::Debug for Leaving {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Leaving")
    }
}

impl std::fmt::Debug for LeavingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LeavingState")
    }
}

/// Two listeners whose callbacks both panic on the end of a scroll view that is unmounted
/// in the middle of an animation: both hear the end, the second panic does not meet the first
/// in a destructor (which would abort), and the scroll view's disposal still ends the scroll on
/// its position. On the widget harness: the scenario tester raises the panic a disposal
/// contained and ends there.
#[test]
fn two_callbacks_that_panic_as_a_scroll_view_leaves_do_not_stop_its_disposal() {
    let scroll = ScrollController::new();
    let logs = [heard(), heard()];
    let shown = SharedSignal::new(true);
    let mut app = crate::common::lay_out(
        Leaving {
            shown: shown.clone(),
            scroll: scroll.clone(),
            logs: logs.clone(),
        },
        crate::common::tight(SIDE, SIDE),
    );
    app.tick();
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    app.pump_for(Duration::from_millis(100));
    app.pump_for(Duration::from_millis(100));
    for log in &logs {
        assert!(changes(log).contains(&ScrollChange::Started), "{log:?}");
    }
    assert!(scroll.position().is_scrolling());

    shown.update(|shown| *shown = false);
    // The tree contains the panic the disposal raises; what the frame leaves is what counts.
    app.tick();
    for log in &logs {
        assert_eq!(changes(log).last(), Some(&ScrollChange::Ended), "{log:?}");
    }
    assert!(
        !scroll.position().is_scrolling(),
        "the disposal went on past the observers"
    );
}

/// A scroll view that a global key carries from one place in the tree to another.
#[derive(Clone, StatefulView)]
struct Carried {
    #[view(key)]
    key: flui_view::GlobalKey<CarriedState>,
    scroll: ScrollController,
    mounts: Rc<std::cell::Cell<u32>>,
}

struct CarriedState;

impl StatefulView for Carried {
    type State = CarriedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.mounts.set(self.mounts.get() + 1);
        CarriedState
    }
}

impl ViewState<Carried> for CarriedState {
    fn build(&self, view: &Carried, _ctx: &dyn BuildContext) -> impl IntoView {
        column(&view.scroll, 1000.0)
    }
}

impl std::fmt::Debug for Carried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Carried")
    }
}

impl std::fmt::Debug for CarriedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CarriedState")
    }
}

/// A mounted scroll view carried from under one listener to under another, and then out from
/// under both, leaves each listener it is no longer below and joins the one it is below.
#[test]
fn a_scroll_view_carried_elsewhere_changes_who_hears_it() {
    let scroll = ScrollController::new();
    let (first, second) = (heard(), heard());
    let mounts = Rc::new(std::cell::Cell::new(0));
    let key = flui_view::GlobalKey::new();
    let tree = |place: usize| {
        let slot = |index: usize| {
            if index == place {
                Carried {
                    key: key.clone(),
                    scroll: scroll.clone(),
                    mounts: Rc::clone(&mounts),
                }
                .boxed()
            } else {
                SizedBox::new(SIDE, 100.0).boxed()
            }
        };
        let third = |child: BoxedView| SizedBox::new(SIDE, 100.0).child(child).boxed();
        Column::new(vec![
            third(recording(&first, slot(0)).boxed()),
            third(recording(&second, slot(1)).boxed()),
            third(slot(2)),
        ])
    };
    let lengths = |first: &Heard, second: &Heard| (first.borrow().len(), second.borrow().len());
    let mut t = mount(tree(0));
    first.borrow_mut().clear();
    scroll.jump_to(10.0).expect("no build is running");
    assert_eq!(lengths(&first, &second), (1, 0));

    t.replace_root(root(tree(1)));
    t.pump();
    first.borrow_mut().clear();
    second.borrow_mut().clear();
    scroll.jump_to(20.0).expect("no build is running");
    assert_eq!(
        lengths(&first, &second),
        (0, 1),
        "under the second listener"
    );

    t.replace_root(root(tree(2)));
    t.pump();
    first.borrow_mut().clear();
    second.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(lengths(&first, &second), (0, 0), "under no listener");

    t.replace_root(root(tree(0)));
    t.pump();
    first.borrow_mut().clear();
    second.borrow_mut().clear();
    scroll.jump_to(40.0).expect("no build is running");
    assert_eq!(
        lengths(&first, &second),
        (1, 0),
        "under the first listener again"
    );
    assert_eq!(
        mounts.get(),
        1,
        "the key carried one scroll view throughout"
    );
    t.finish();
}

/// Three listeners over one scroll view; the middle one panics on the start it hears when the
/// lowest stops absorbing in the middle of an animation. The listeners after it in the chain
/// are not reached, and the scroll view gives back the seats it took, so the lowest hears the
/// scroll end.
#[test]
fn a_panic_in_the_middle_of_a_chain_reaches_no_listener_above_it() {
    if crate::common::is_not_for_recomputation(
        "a build panics once, so a reassemble builds what the error view stands for",
    ) {
        return;
    }
    let scroll = ScrollController::new();
    let (top, middle, bottom) = (heard(), heard(), heard());
    let absorb = SharedSignal::new(true);
    let armed = Rc::new(std::cell::Cell::new(false));
    let panicking = {
        let (middle, armed) = (Rc::clone(&middle), Rc::clone(&armed));
        ScrollListener::new(Absorbing {
            absorb: absorb.clone(),
            log: Rc::clone(&bottom),
            child: column(&scroll, 1000.0).boxed(),
        })
        .on_scroll(move |_ctx, notification| {
            middle.borrow_mut().push(notification);
            assert!(
                !(armed.get() && notification.change == ScrollChange::Started),
                "intentional scroll-listener panic"
            );
        })
    };
    let mut t = mount(recording(&top, panicking));
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    t.pump_for(Duration::from_millis(100));
    assert!(
        changes(&bottom).contains(&ScrollChange::Started),
        "{bottom:?}"
    );
    assert!(top.borrow().is_empty() && middle.borrow().is_empty());

    armed.set(true);
    absorb.update(|absorb| *absorb = false);
    t.pump();
    assert_eq!(
        changes(&middle),
        [ScrollChange::Started, ScrollChange::Ended]
    );
    assert!(
        top.borrow().is_empty(),
        "the listener after the panic is not reached: {top:?}"
    );
    assert_eq!(
        changes(&bottom).last(),
        Some(&ScrollChange::Ended),
        "{bottom:?}"
    );
    assert_scrolls_are_paired(&bottom);
    t.finish();
}

/// Two scroll views share a controller under a listener whose callback panics on the end of
/// a scroll. One of them is unmounted in the middle of an animation: the end reaches the
/// listener through the position's activity, the frame goes on, and the listener still hears
/// the scroll view that is left. On the widget harness for the reason the case above gives.
#[test]
fn a_panic_on_an_end_heard_through_the_activity_does_not_stop_a_disposal() {
    let scroll = ScrollController::new();
    let log = heard();
    let both = SharedSignal::new(true);
    #[derive(Clone, StatefulView)]
    struct Pair {
        both: SharedSignal<bool>,
        scroll: ScrollController,
        log: Heard,
    }
    struct PairState {
        both: Signal<bool>,
    }
    impl StatefulView for Pair {
        type State = PairState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            PairState {
                both: self.both.bind(ctx),
            }
        }
    }
    impl ViewState<Pair> for PairState {
        fn build(&self, view: &Pair, ctx: &dyn BuildContext) -> impl IntoView {
            let half = |child: BoxedView| SizedBox::new(SIDE, 150.0).child(child).boxed();
            let first = if self.both.get(ctx) {
                column(&view.scroll, 1000.0).boxed()
            } else {
                SizedBox::new(SIDE, 150.0).boxed()
            };
            let log = Rc::clone(&view.log);
            ScrollListener::new(Column::new(vec![
                half(column(&view.scroll, 1000.0).boxed()),
                half(first),
            ]))
            .on_scroll(move |_ctx, notification| {
                log.borrow_mut().push(notification);
                assert!(
                    notification.change != ScrollChange::Ended,
                    "intentional scroll-listener panic"
                );
            })
        }
    }
    impl std::fmt::Debug for Pair {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Pair")
        }
    }
    impl std::fmt::Debug for PairState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("PairState")
        }
    }
    let mut app = crate::common::lay_out(
        Pair {
            both: both.clone(),
            scroll: scroll.clone(),
            log: Rc::clone(&log),
        },
        crate::common::tight(SIDE, SIDE),
    );
    app.tick();
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    app.pump_for(Duration::from_millis(100));
    app.pump_for(Duration::from_millis(100));
    assert!(changes(&log).contains(&ScrollChange::Started), "{log:?}");

    both.update(|both| *both = false);
    // The tree contains the panic the disposal raises; what the frame leaves is what counts.
    app.tick();
    assert_eq!(changes(&log).last(), Some(&ScrollChange::Ended), "{log:?}");
    assert!(!scroll.position().is_scrolling());
    log.borrow_mut().clear();
    scroll.jump_to(20.0).expect("no build is running");
    app.tick();
    assert_eq!(scroll.pixels(), 20.0, "the scroll view that is left moves");
    assert!(
        matches!(changes(&log).as_slice(), [ScrollChange::Moved { .. }]),
        "and the listener still hears it: {log:?}"
    );
}

/// A notification carries the device pixel ratio of the presentation it is heard in: 3 on a
/// phone's display, as `ScrollNotification::metrics` says (ADR-0415 §5).
#[test]
fn a_notification_carries_the_presentation_s_device_pixel_ratio() {
    let scroll = ScrollController::new();
    let log = heard();
    let t = Tester::mount_in(
        flui_testing::fixture::Constrain::tight(flui_foundation::geometry::Size::new(SIDE, SIDE))
            .child(recording(&log, column(&scroll, 1000.0))),
        flui_testing::scenario::TestWindow::new(flui_testing::scenario::WindowSpec::phone()),
    );
    log.borrow_mut().clear();
    scroll.jump_to(30.0).expect("no build is running");
    assert_eq!(changes(&log), [ScrollChange::Moved { delta: 30.0 }]);
    assert_eq!(log.borrow()[0].metrics.device_pixel_ratio.get(), 3.0);
    t.finish();
}

/// A scroll view carried, in the middle of an animation, from under listeners [inner one,
/// outer] to under [inner two, outer] keeps the length of its chain and changes one observer of
/// it: the first inner listener hears the scroll end and nothing after, the second hears it start
/// and every move after, and the outer one hears it throughout with one start and one end.
#[test]
fn a_scroll_view_carried_between_chains_of_one_length_changes_who_hears_it() {
    let scroll = ScrollController::new();
    let (outer, one, two) = (heard(), heard(), heard());
    let mounts = Rc::new(std::cell::Cell::new(0));
    let key = flui_view::GlobalKey::new();
    let tree = |place: usize| {
        let slot = |index: usize| {
            if index == place {
                Carried {
                    key: key.clone(),
                    scroll: scroll.clone(),
                    mounts: Rc::clone(&mounts),
                }
                .boxed()
            } else {
                SizedBox::new(SIDE, 150.0).boxed()
            }
        };
        let half = |child: BoxedView| SizedBox::new(SIDE, 150.0).child(child).boxed();
        recording(
            &outer,
            Column::new(vec![
                half(recording(&one, slot(0)).boxed()),
                half(recording(&two, slot(1)).boxed()),
            ]),
        )
    };
    let mut t = mount(tree(0));
    for log in [&outer, &one, &two] {
        log.borrow_mut().clear();
    }
    scroll
        .animate_to(
            500.0,
            Duration::from_secs(1),
            flui_animation::SharedCurve::new(flui_animation::curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    assert!(scroll.position().is_scrolling());
    assert_eq!(changes(&outer).first(), Some(&ScrollChange::Started));
    assert_eq!(changes(&one).first(), Some(&ScrollChange::Started));
    assert!(two.borrow().is_empty(), "{two:?}");

    t.replace_root(root(tree(1)));
    t.pump();
    assert_eq!(mounts.get(), 1, "the key carried one scroll view");
    assert!(
        scroll.position().is_scrolling(),
        "the carry did not end the scroll"
    );
    assert_eq!(
        changes(&one).last(),
        Some(&ScrollChange::Ended),
        "the listener left behind hears the end: {one:?}"
    );
    assert_eq!(
        changes(&two).first(),
        Some(&ScrollChange::Started),
        "the listener joined hears the start: {two:?}"
    );
    let heard_by_one = one.borrow().len();
    let heard_by_two = two.borrow().len();
    let (pixels_at_carry, two_at_carry) = (scroll.pixels(), travelled(&two));

    t.pump_for(Duration::from_millis(100));
    assert_eq!(
        one.borrow().len(),
        heard_by_one,
        "nothing after the end: {one:?}"
    );
    assert!(
        two.borrow()[heard_by_two..]
            .iter()
            .any(|heard| matches!(heard.change, ScrollChange::Moved { .. })),
        "the scroll's moves: {two:?}"
    );

    t.pump_for(Duration::from_secs(1));
    assert!(!scroll.position().is_scrolling());
    assert_eq!(
        one.borrow().len(),
        heard_by_one,
        "nothing after the end, to the end of the scroll: {one:?}"
    );
    assert!(
        (travelled(&two) - two_at_carry - (500.0 - pixels_at_carry)).abs() < 1e-9,
        "the listener joined heard every move after the carry: {two:?}"
    );
    let edges = |log: &Heard| {
        changes(log)
            .into_iter()
            .filter(|change| matches!(change, ScrollChange::Started | ScrollChange::Ended))
            .collect::<Vec<ScrollChange>>()
    };
    assert_eq!(
        edges(&outer),
        [ScrollChange::Started, ScrollChange::Ended],
        "the outer listener kept its seat across the carry: {outer:?}"
    );
    assert_eq!(edges(&two), [ScrollChange::Started, ScrollChange::Ended]);
    assert!(
        (travelled(&outer) - 500.0).abs() < 1e-9,
        "the outer listener heard every move: {outer:?}"
    );
    t.finish();
}
