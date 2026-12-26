//! Dismissible release: cancellation restores a dragged card, a fling keeps
//! the finger's speed.
//!
//! The drags and their releases are played through the scenario tester. These stay on the
//! frame loop of the old harness, each for what it reads that no step of the tester gives:
//!
//! - `dismissal_updates_follow_owner_lifetime` and
//!   `resize_delivery_keeps_accepted_ticks_before_completion` catch the panic of a callback
//!   between two frames and run the next frame, where a step of the tester raises it and ends
//!   the test, and the second ticks the window's `Vsync` with no frame of the owner between;
//! - `dismissible_slides_without_rebuilding_per_frame` reads the build report of the frame a
//!   pointer move runs, and a step that plays input leaves `Frame::report` as it was;
//! - `a_returning_dismissible_migrates_between_registries` and the two collapse migrations
//!   replace the window's `Vsync` and read whether each registry still holds a seat.
use crate::common::{LaidOut, lay_out_animated, tight};
use flui_animation::__runtime::VsyncDriver;
use flui_animation::Vsync;
use flui_foundation::geometry::{Rect, Size};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{FRAME, HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::IntoView;
use flui_view::environment::VsyncScope;
use flui_widgets::{
    ColoredBox, DismissDirection, DismissSide, DismissThreshold, Dismissible, GestureDetector,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// The colour of the card every test here slides.
const CARD: Color = Color::rgb(10, 20, 30);

/// `view` as the root of a window of `width` by `height`.
fn show(view: impl IntoView, width: u32, height: u32) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, height)))
}

/// Where the window's last frame painted the first rectangle of `color`, or `None` when it
/// painted none.
fn painted(t: &mut Tester, color: Color) -> Option<Rect> {
    t.frame().draw_list().rects_of(color).first().copied()
}

/// The card's painted leading edge along its axis, or `None` when the frame painted no card.
fn card_edge(t: &mut Tester, vertical: bool) -> Option<f64> {
    painted(t, CARD).map(|card| if vertical { card.top() } else { card.left() })
}

#[derive(Clone, Copy)]
enum UpdateDelivery {
    Ordered,
    Replaced,
    Unmounted,
    Panicking,
    CaptureReplacement,
    CaptureUnmounted,
    CaptureUnmountedCompeting,
}

struct UpdateCapture(Rc<Cell<usize>>);

impl Drop for UpdateCapture {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
        panic!("intentional dismissal capture retirement panic");
    }
}

pub(crate) fn dismissal_updates_follow_owner_lifetime() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_view::{SignalWriteExt, ViewExt};
    use flui_widgets::SizedBox;
    use std::cell::RefCell;

    for delivery in [
        UpdateDelivery::Ordered,
        UpdateDelivery::Replaced,
        UpdateDelivery::Unmounted,
        UpdateDelivery::CaptureReplacement,
        UpdateDelivery::CaptureUnmounted,
        UpdateDelivery::CaptureUnmountedCompeting,
        UpdateDelivery::Panicking,
    ] {
        let generation = Rc::new(Cell::new(1_u32));
        let show = Rc::new(Cell::new(true));
        let delivered = Rc::new(RefCell::new(Vec::new()));
        let first = Rc::new(Cell::new(true));
        let retired = Rc::new(Cell::new(0));
        let capture = matches!(
            delivery,
            UpdateDelivery::CaptureReplacement
                | UpdateDelivery::CaptureUnmounted
                | UpdateDelivery::CaptureUnmountedCompeting
        )
        .then(|| Rc::new(UpdateCapture(Rc::clone(&retired))));
        let reach = capture
            .as_ref()
            .map_or_else(std::rc::Weak::new, Rc::downgrade);
        let probe = {
            let generation = Rc::clone(&generation);
            let show = Rc::clone(&show);
            let delivered = Rc::clone(&delivered);
            let first = Rc::clone(&first);
            SignalProbe::new(move |ProbeSignals { count, .. }| {
                if !show.get() {
                    return SizedBox::shrink().boxed();
                }
                let generation = generation.get();
                let capture = (generation == 1).then(|| reach.upgrade()).flatten();
                let delivered = Rc::clone(&delivered);
                let first = Rc::clone(&first);
                Dismissible::new(crate::common::dismiss_alternatives(), ColoredBox::new(CARD))
                    .direction(DismissDirection::Horizontal)
                    .on_update(move |ctx, details| {
                        let _keep_alive = &capture;
                        assert!(
                            !first.replace(false) || !matches!(delivery, UpdateDelivery::Panicking),
                            "intentional dismissal update panic"
                        );
                        delivered.borrow_mut().push((generation, details.progress));
                        count
                            .update(ctx, |value| *value += 1)
                            .expect("update callback has a live writable signal");
                    })
                    .boxed()
            })
        };
        let vsync = Vsync::new();
        // A new root view is how the scope hands its probe to build again.
        let root = || VsyncScope::new(vsync.clone(), probe.view());
        let mut app = lay_out_animated(root(), tight(200.0, 200.0), vsync.clone());
        drop(capture);
        app.dispatch_pointer_down_with_kind(
            20.0,
            20.0,
            flui_interaction::events::PointerKind::Mouse,
        );
        for x in [40.0, 60.0, 80.0, 100.0] {
            app.dispatch_pointer_move_after(x, 20.0, Duration::from_millis(10));
        }
        assert!(delivered.borrow().is_empty(), "updates wait for the frame");
        assert_eq!(probe.value(), Ok(0));
        let sibling_retired = Rc::new(Cell::new(0));
        let healthy_tail = Rc::new(Cell::new(false));
        if matches!(delivery, UpdateDelivery::CaptureUnmountedCompeting) {
            let sibling = Rc::clone(&sibling_retired);
            app.post_frame_handle()
                .schedule(move |_| {
                    sibling.set(sibling.get() + 1);
                    panic!("competing post-frame callback panic");
                })
                .expect("sibling callback is accepted");
            let healthy = Rc::clone(&healthy_tail);
            app.post_frame_handle()
                .schedule(move |_| healthy.set(true))
                .expect("healthy callback tail is accepted");
        }
        match delivery {
            UpdateDelivery::Ordered => app.tick(),
            UpdateDelivery::Replaced => {
                generation.set(2);
                app.pump_widget(root());
            }
            UpdateDelivery::Unmounted => {
                show.set(false);
                app.pump_widget(root());
            }
            UpdateDelivery::Panicking => {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()));
                assert!(result.is_err(), "the first callback's panic propagates");
                app.tick();
            }
            UpdateDelivery::CaptureReplacement
            | UpdateDelivery::CaptureUnmounted
            | UpdateDelivery::CaptureUnmountedCompeting => {
                if matches!(delivery, UpdateDelivery::CaptureReplacement) {
                    generation.set(2);
                } else {
                    show.set(false);
                }
                let (result, log) = flui_testing::log_capture::capture(|| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        app.pump_widget(root());
                    }))
                });
                let reports: Vec<_> = log
                    .records()
                    .iter()
                    .filter(|record| {
                        record.message
                            == "lifecycle panic contained; frame continued for this presentation"
                    })
                    .collect();
                if matches!(delivery, UpdateDelivery::CaptureReplacement) {
                    result.expect("lifecycle substitution completes the frame");
                    assert_eq!(
                        reports.len(),
                        1,
                        "capture retirement is reported once: {log}"
                    );
                    assert_eq!(
                        reports[0].field("panic_message"),
                        Some("intentional dismissal capture retirement panic"),
                        "capture retirement remains the authoritative failure: {log}"
                    );
                    assert_eq!(reports[0].field("hook"), Some("Update"));
                } else if matches!(delivery, UpdateDelivery::CaptureUnmounted) {
                    // The unmounted view is the capture's last holder, and is freed once the
                    // frame is out: its destructor fails no frame (ADR-0541 §4).
                    result.expect("a late destructor stops no frame");
                    assert!(reports.is_empty(), "no lifecycle hook failed: {log}");
                    let late: Vec<_> = log
                        .records()
                        .iter()
                        .filter_map(|record| {
                            Some((record.field("destroyed")?, record.field("panic_message")?))
                        })
                        .collect();
                    let [(destroyed, message)] = late.as_slice() else {
                        panic!("it is reported once: {log}");
                    };
                    assert!(destroyed.contains("Dismissible"), "by its view: {log}");
                    assert_eq!(*message, "intentional dismissal capture retirement panic");
                } else {
                    // Queued updates own the retired event source until their final post-frame
                    // callback drops it. The updates are accepted when the frame publishes the
                    // moves, after the competing sibling: the sibling fails first and the
                    // updates are its accepted tail.
                    let payload = result.expect_err("the sibling's panic propagates");
                    assert_eq!(
                        payload.downcast_ref::<&str>().copied(),
                        Some("competing post-frame callback panic")
                    );
                    assert!(
                        reports.is_empty(),
                        "unmount did not substitute an actor: {log}"
                    );
                }
                assert_eq!(
                    app.count_elements_by_view_type::<Dismissible>(),
                    0,
                    "the retired or substituted actor cannot deliver accepted updates: {log}"
                );
                if matches!(delivery, UpdateDelivery::CaptureUnmountedCompeting) {
                    assert_eq!(sibling_retired.get(), 1);
                    assert_eq!(retired.get(), 0, "first failure precedes its accepted tail");
                    assert!(!healthy_tail.get());
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()));
                    let payload = result.expect_err("the accepted updates run on the next frame");
                    assert_eq!(
                        payload.downcast_ref::<&str>().copied(),
                        Some("intentional dismissal capture retirement panic")
                    );
                    assert!(
                        healthy_tail.get(),
                        "the healthy tail accepted before the updates ran"
                    );
                }
                assert_eq!(retired.get(), 1, "the last capture retires exactly once");
                app.tick();
                if matches!(delivery, UpdateDelivery::CaptureUnmountedCompeting) {
                    assert!(
                        healthy_tail.get(),
                        "healthy accepted work survives both failures"
                    );
                }
            }
        }
        let expected: &[f64] = match delivery {
            UpdateDelivery::Unmounted
            | UpdateDelivery::CaptureReplacement
            | UpdateDelivery::CaptureUnmounted
            | UpdateDelivery::CaptureUnmountedCompeting => &[],
            UpdateDelivery::Panicking => &[0.2, 0.3, 0.4],
            _ => &[0.1, 0.2, 0.3, 0.4],
        };
        let actual = delivered.borrow();
        assert_eq!(
            actual.len(),
            expected.len(),
            "accepted updates remain ordered: {actual:?}"
        );
        for ((callback, progress), expected) in actual.iter().zip(expected) {
            assert_eq!(
                *callback,
                if matches!(
                    delivery,
                    UpdateDelivery::Replaced | UpdateDelivery::CaptureReplacement
                ) {
                    2
                } else {
                    1
                }
            );
            assert!(
                (progress - expected).abs() < 1e-9,
                "progress {progress}, expected {expected}"
            );
        }
        assert_eq!(
            probe.value(),
            Ok(expected.len() as u32),
            "each update has a writable EventContext"
        );
        drop(actual);
        if matches!(
            delivery,
            UpdateDelivery::CaptureReplacement
                | UpdateDelivery::CaptureUnmounted
                | UpdateDelivery::CaptureUnmountedCompeting
        ) {
            generation.set(2);
            show.set(true);
            app.pump_widget(root());
            app.dispatch_pointer_cancel();
            app.dispatch_pointer_down_with_kind(
                20.0,
                20.0,
                flui_interaction::events::PointerKind::Mouse,
            );
            for x in [40.0, 60.0, 80.0, 100.0] {
                app.dispatch_pointer_move_after(x, 20.0, Duration::from_millis(10));
            }
            app.tick();
            let actual = delivered.borrow();
            assert_eq!(
                actual.len(),
                4,
                "fresh input works after capture retirement"
            );
            for ((callback, progress), expected) in actual.iter().zip([0.1, 0.2, 0.3, 0.4]) {
                assert_eq!(*callback, 2, "only the remounted callback receives input");
                assert!((progress - expected).abs() < 1e-9);
            }
            assert_eq!(probe.value(), Ok(4));
            assert_eq!(retired.get(), 1, "recovery cannot retire the capture again");
        }
    }
}

pub(crate) fn dismissible_slides_without_rebuilding_per_frame() {
    use flui_widgets::SizedBox;
    const STEP: Duration = Duration::from_millis(10);
    for (vertical, sign) in [(false, 1.0), (false, -1.0), (true, 1.0), (true, -1.0)] {
        let progress = Rc::new(std::cell::RefCell::new(Vec::new()));
        let updates = Rc::clone(&progress);
        let sides = Rc::new(std::cell::RefCell::new(Vec::new()));
        let update_sides = Rc::clone(&sides);
        let mut card = Dismissible::new(
            crate::common::dismiss_alternatives(),
            SizedBox::new(200.0, 200.0).child(ColoredBox::new(CARD)),
        )
        .direction(if vertical {
            DismissDirection::Vertical
        } else {
            DismissDirection::Horizontal
        })
        .background(ColoredBox::new(Color::rgb(80, 90, 100)))
        .secondary_background(ColoredBox::new(Color::rgb(110, 120, 130)))
        .on_update(move |_, details| {
            updates.borrow_mut().push(details.progress);
            update_sides.borrow_mut().push(details.side);
        });
        for direction in [
            DismissDirection::StartToEnd,
            DismissDirection::EndToStart,
            DismissDirection::Up,
            DismissDirection::Down,
        ] {
            card = card.dismiss_threshold(direction, DismissThreshold::NEVER);
        }
        let vsync = Vsync::new();
        let mut laid = lay_out_animated(
            VsyncScope::new(vsync.clone(), card),
            tight(200.0, 200.0),
            vsync.clone(),
        );
        // Along the drag axis, `along` points from the card's centre.
        let at = |along: f64| {
            if vertical {
                (100.0, 100.0 + along)
            } else {
                (100.0 + along, 100.0)
            }
        };
        let built = |laid: &mut LaidOut| {
            laid.with_build_owner_mut(|owner| owner.last_frame_build_report().elements_built)
        };
        laid.dispatch_pointer_down(100.0, 100.0);
        laid.pump_for(Duration::ZERO);
        // Five moves of 16 px each, 10 ms apart.
        for step in 1..=5 {
            let (x, y) = at(sign * 16.0 * f64::from(step));
            laid.dispatch_pointer_move_after(x, y, STEP);
            laid.pump_for(Duration::ZERO);
            // The row's menu long press competes for the finger, so the drag
            // takes the contact at its slop and the background mounts on the
            // third move; every frame after that only slides.
            if (4..=5).contains(&step) {
                assert_eq!(
                    built(&mut laid),
                    0,
                    "drag motion does not rebuild after its background mounts"
                );
            }
        }
        let (x, y) = at(sign * (80.0 - 160.0));
        laid.dispatch_pointer_move_after(x, y, STEP);
        laid.pump_for(Duration::ZERO);
        let expected = if sign > 0.0 {
            Color::rgb(110, 120, 130)
        } else {
            Color::rgb(80, 90, 100)
        };
        let scene = laid.layer_tree().expect("dragged card scene");
        assert!(
            scene.iter().any(|(_, node)| {
                if let flui_layer::Layer::Picture(picture) = node.layer() {
                    picture.picture().iter().any(|command| {
                        matches!(&command.op,
                    flui_painting::DrawOp::Rect { paint, .. } if paint.color == expected)
                    })
                } else {
                    false
                }
            }),
            "crossing the origin selects the other background"
        );
        let (x, y) = at(sign * (80.0 - 176.0));
        laid.dispatch_pointer_move_after(x, y, STEP);
        laid.pump_for(Duration::ZERO);
        assert_eq!(
            built(&mut laid),
            0,
            "motion after the sign change does not rebuild"
        );
        // Held still before lifting: the release settles back from rest
        // instead of flinging the card out against its threshold.
        laid.pump_for(Duration::from_millis(200));
        laid.dispatch_pointer_up(x, y);
        laid.pump_for(Duration::ZERO);
        laid.pump_for(Duration::from_millis(16));
        assert!(vsync.has_running(), "release must start a return animation");
        // The card came back out on the side opposite to where the drag began.
        let returning = match (vertical, sign > 0.0) {
            (false, true) => DismissSide::EndToStart,
            (false, false) => DismissSide::StartToEnd,
            (true, true) => DismissSide::Up,
            (true, false) => DismissSide::Down,
        };
        assert_eq!(
            sides.borrow().last().copied().flatten(),
            Some(returning),
            "vertical {vertical}, sign {sign}: the update names the side the card is out toward"
        );
        let mut previous = *progress.borrow().last().expect("drag update delivered");
        for _ in 0..4 {
            let delivered = progress.borrow().len();
            laid.pump_for(Duration::from_millis(16));
            let report = laid.with_build_owner_mut(|owner| owner.last_frame_build_report());
            assert_eq!(
                report.elements_built, 0,
                "vertical {vertical}, sign {sign}: movement rebuilt {report:?}"
            );
            let values = progress.borrow();
            assert_eq!(
                values.len(),
                delivered + 1,
                "on_update still follows each moving frame"
            );
            let current = *values.last().expect("moving frame delivered");
            assert!(
                current < previous && current > 0.0,
                "card returns toward its origin"
            );
            previous = current;
        }
    }
}

pub(crate) fn dismissal_release_uses_its_captured_fling_profile() {
    dismissal_release_uses_profile(DismissDirection::Horizontal);
}

pub(crate) fn vertical_dismissal_release_uses_its_captured_fling_profile() {
    dismissal_release_uses_profile(DismissDirection::Vertical);
}

fn dismissal_release_uses_profile(direction: DismissDirection) {
    for (min, max) in [(50.0, 100.0), (5000.0, 5000.0)] {
        let profile = |min, max| {
            flui_interaction::gesture::GestureSettings::default()
                .try_with_fling_velocity(min, max)
                .expect("valid fling range")
        };
        let source = flui_interaction::gesture::GestureSettingsSource::new(profile(min, max));
        let dismissed = Rc::new(Cell::new(0));
        let recorder = Rc::clone(&dismissed);
        let card = Dismissible::new(crate::common::dismiss_alternatives(), ColoredBox::new(CARD))
            .direction(direction)
            .resize_duration(None)
            .on_dismissed(move |_, _| recorder.set(recorder.get() + 1));
        let mut t = show(
            crate::scroll::FlingProfile {
                provider: source.provider(),
                child: flui_view::ViewExt::boxed(card),
            },
            300,
            300,
        );
        let along = |value: f64| {
            if direction == DismissDirection::Horizontal {
                LogicalPoint::new(value, 20.0)
            } else {
                LogicalPoint::new(20.0, value)
            }
        };
        let mouse = HeldPointer::mouse();
        for attempt in 0..2 {
            // 24 px a frame, 1500 px/s, over 96 px: short of the threshold of 0.4 of the 300 px
            // extent, so only a fling takes the card out.
            mouse.press(&mut t, along(20.0));
            mouse.sweep(&mut t, &[along(44.0), along(68.0)]);
            if attempt == 0 {
                source.replace(profile(50.0, 2000.0));
            }
            mouse.flick(&mut t, &[along(92.0), along(116.0)]);
            t.settle();
            assert_eq!(
                dismissed.get(),
                attempt,
                "{direction:?}: admitted range {min}..{max} suppresses the old release; a fresh profile recovers"
            );
        }
        t.finish();
    }
}

fn cancelled_card(direction: DismissDirection, end: f64) {
    let dismissed = Rc::new(Cell::new(0));
    let taps = Rc::new(Cell::new(0));
    let on_dismiss = Rc::clone(&dismissed);
    let on_tap = Rc::clone(&taps);
    let child = GestureDetector::new()
        .on_tap(move |_| on_tap.set(on_tap.get() + 1))
        .child(ColoredBox::new(CARD));
    let card = Dismissible::new(
        crate::common::dismiss_alternatives().target("the card"),
        child,
    )
    .direction(direction)
    .resize_duration(None)
    .on_dismissed(move |_, _| on_dismiss.set(on_dismiss.get() + 1));
    let mut t = show(card, 200, 200);
    let vertical = direction == DismissDirection::Vertical;
    let along = |value: f64| {
        if vertical {
            LogicalPoint::new(20.0, value)
        } else {
            LogicalPoint::new(value, 20.0)
        }
    };
    assert_eq!(
        card_edge(&mut t, vertical),
        Some(0.0),
        "the card is at rest"
    );
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, along(20.0));
    // The child's tap competes with the drag. The first move wins the arena;
    // Start behavior reanchors there, so a second move must update the card.
    mouse.move_to(&mut t, along(40.0));
    mouse.move_to(&mut t, along(end));
    let slid = card_edge(&mut t, vertical);
    assert!(
        slid.is_none_or(|edge| edge > 20.0),
        "the admitted drag visibly moved the card before cancellation: {slid:?}"
    );
    if end > 200.0 {
        assert!(
            slid.is_none_or(|edge| edge >= 200.0),
            "the fully slid horizontal card is outside the viewport: {slid:?}"
        );
    }
    mouse.cancel(&mut t);
    t.settle();
    assert_eq!(
        dismissed.get(),
        0,
        "cancel beyond threshold never dismisses"
    );
    assert_eq!(
        card_edge(&mut t, vertical),
        Some(0.0),
        "the cancelled card is back at rest"
    );
    // A press where the card was is the card's again only once the slide is
    // back at zero; suppressing callbacks without restoring motion fails.
    mouse.press(&mut t, along(20.0));
    mouse.release(&mut t);
    assert_eq!(
        taps.get(),
        1,
        "cancelled card returned to its original hit location"
    );
    mouse.press(&mut t, along(20.0));
    mouse.move_to(&mut t, along(40.0));
    mouse.move_to(&mut t, along(end));
    mouse.release(&mut t);
    t.settle();
    assert_eq!(dismissed.get(), 1, "next completed gesture still dismisses");
    t.finish();
}

/// A vertical card's drag runs on its axis: a horizontal drag across it
/// reaches the enclosing pan instead of starting the dismissal.
pub(crate) fn a_vertical_dismissible_leaves_a_horizontal_drag_to_its_ancestor() {
    use flui_widgets::{DragSlot, SizedBox};
    let outer_starts = Rc::new(Cell::new(0));
    let started = Rc::clone(&outer_starts);
    let card = Dismissible::new(
        crate::common::dismiss_alternatives(),
        SizedBox::new(200.0, 200.0).child(ColoredBox::new(CARD)),
    )
    .direction(DismissDirection::Vertical)
    .resize_duration(None);
    let mut t = show(
        GestureDetector::new()
            .drag(DragSlot::pan().on_start(move |_, _| started.set(started.get() + 1)))
            .child(card),
        200,
        200,
    );
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, LogicalPoint::new(20.0, 100.0));
    mouse.move_to(&mut t, LogicalPoint::new(60.0, 100.0));
    mouse.move_to(&mut t, LogicalPoint::new(120.0, 100.0));
    mouse.release(&mut t);
    assert_eq!(
        outer_starts.get(),
        1,
        "the horizontal motion belongs to the enclosing pan"
    );
    assert_eq!(
        card_edge(&mut t, true),
        Some(0.0),
        "and the card stayed where it was"
    );
    t.finish();
}

pub(crate) fn a_cancelled_horizontal_dismiss_restores_the_card() {
    cancelled_card(DismissDirection::Horizontal, 150.0);
}

pub(crate) fn a_cancelled_vertical_dismiss_restores_the_card() {
    cancelled_card(DismissDirection::Vertical, 150.0);
}

pub(crate) fn cancelling_a_fully_slid_card_restores_it_without_dismissal() {
    cancelled_card(DismissDirection::Horizontal, 250.0);
}

/// Read the card's painted leading edge through its complete ancestor transform.
fn painted_card_axis(laid: &crate::common::LaidOut, vertical: bool) -> f64 {
    use flui_layer::Layer;
    let tree = laid.layer_tree().expect("committed card scene");
    for (_, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        for command in picture.picture() {
            if let flui_painting::DrawOp::Rect { rect, .. } = &command.op {
                let (x, y) = command.transform.transform_point(rect.left(), rect.top());
                let mut point = flui_foundation::geometry::Point::new(x, y);
                let mut parent = node.parent();
                while let Some(id) = parent {
                    let ancestor = tree.get(id).expect("scene parent exists");
                    match ancestor.layer() {
                        Layer::Transform(layer) => point = layer.transform_point(point),
                        Layer::Offset(layer) => point += layer.offset(),
                        Layer::Opacity(layer) => point += layer.offset(),
                        _ => {}
                    }
                    parent = ancestor.parent();
                }
                return if vertical { point.y } else { point.x };
            }
        }
    }
    panic!("the card paints a rectangle");
}

pub(crate) fn a_returning_dismissible_migrates_between_registries() {
    for vertical in [false, true] {
        let old = Vsync::new();
        let next = Vsync::new();
        let card = Dismissible::new(
            crate::common::dismiss_alternatives(),
            flui_widgets::SizedBox::new(200.0, 200.0).child(ColoredBox::new(CARD)),
        )
        .direction(if vertical {
            DismissDirection::Vertical
        } else {
            DismissDirection::Horizontal
        })
        .resize_duration(None);
        let mut laid = lay_out_animated(
            VsyncScope::new(old.clone(), card.clone()),
            tight(200.0, 200.0),
            old.clone(),
        );
        let point = |primary| {
            if vertical {
                (50.0, primary)
            } else {
                (primary, 50.0)
            }
        };
        let (x, y) = point(30.0);
        laid.dispatch_pointer_down(x, y);
        let (x, y) = point(50.0);
        laid.dispatch_pointer_move(x, y);
        let (x, y) = point(80.0);
        laid.dispatch_pointer_move(x, y);
        laid.dispatch_pointer_cancel();
        laid.pump_for(Duration::from_millis(16));
        laid.pump_for(Duration::from_millis(16));
        let before = painted_card_axis(&laid, vertical);
        assert!(before > 0.0 && before < 70.0, "{before}");
        assert!(old.has_running());

        laid.pump_widget(VsyncScope::new(next.clone(), card));
        assert!(old.is_empty(), "the movement owner withdraws its old seat");
        laid.adopt_vsync(next.clone())
            .expect("replacement clock admission");
        laid.pump_for(Duration::ZERO);
        assert!((painted_card_axis(&laid, vertical) - before).abs() < 1e-8);
        laid.pump_for(Duration::from_millis(16));
        assert!(
            painted_card_axis(&laid, vertical) < before,
            "new clock continues the painted return"
        );
        assert!(next.has_running());
        laid.pump_widget(flui_widgets::SizedBox::shrink());
        assert!(next.is_empty());
    }
}

/// The card's speed, in px/s, just after a release on a card `width` px
/// wide: 1500 px/s outward, or 1000 px/s back toward rest.
fn release_speed(width: f64, reverse: bool, maximum: Option<f64>, vertical: bool) -> f64 {
    let size = if vertical {
        Size::new(100.0, width)
    } else {
        Size::new(width, 100.0)
    };
    let card = Dismissible::new(
        crate::common::dismiss_alternatives(),
        flui_widgets::SizedBox::new(size.width, size.height).child(ColoredBox::new(CARD)),
    )
    .direction(if vertical {
        DismissDirection::Vertical
    } else {
        DismissDirection::Horizontal
    })
    .resize_duration(None);
    // The card's box is the one the row names, whatever the window's: a card wider than the
    // window, and one free to take any width up to `maximum`.
    let space = match maximum {
        Some(maximum) if vertical => Constrain::loose(Size::new(100.0, maximum)),
        Some(maximum) => Constrain::loose(Size::new(maximum, 100.0)),
        None => Constrain::tight(size),
    };
    let mut t = Tester::mount(space.child(card));
    let point = |primary: f64| {
        if vertical {
            LogicalPoint::new(50.0, primary)
        } else {
            LogicalPoint::new(primary, 50.0)
        }
    };
    let edge = |t: &mut Tester| card_edge(t, vertical).expect("the card paints a rectangle");
    // A report a frame: 24 px is 1500 px/s outward. A reverse release goes 240 px out and
    // comes back 128 px at 1000 px/s, 16 px a frame. The drag stops at the card's extent, so
    // the narrowest card comes back from its 150 px edge and stays on that side.
    let (out, step) = if reverse { (12, 20.0) } else { (5, 24.0) };
    let mut stroke: Vec<LogicalPoint> = (1..=out)
        .map(|sample| point(30.0 + step * f64::from(sample)))
        .collect::<Vec<LogicalPoint>>();
    if reverse {
        stroke.extend((1..=8).map(|sample| point(270.0 - 16.0 * f64::from(sample))));
    }
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, point(30.0));
    mouse.sweep(&mut t, &stroke);
    let before_release = edge(&mut t);
    assert!(before_release > 0.0);
    mouse.release(&mut t);
    let after_release = edge(&mut t);
    assert!(
        (after_release - before_release).abs() < 1e-9,
        "release on width {width}, reverse {reverse} moved the painted card from {before_release} to {after_release}"
    );
    // The release's frame anchors the fling, then a 0.1 ms step samples its start: the
    // settle spring's acceleration changes the speed by under 5 % that soon.
    let step = Duration::from_micros(100);
    let mut samples = Vec::new();
    for _ in 0..3 {
        t.pump_for(step);
        samples.push(edge(&mut t));
    }
    let moving: Vec<_> = samples
        .windows(2)
        .filter(|pair| pair[1] != pair[0])
        .collect();
    let pair = moving.first().expect("the released card moves");
    let speed = (pair[1] - pair[0]) / step.as_secs_f64();
    t.finish();
    speed
}

/// A fling hands the finger's speed to the settle animation whatever the
/// card's width: the gesture's px/s become controller units per second by
/// dividing by the width, not by a fixed scale.
pub(crate) fn a_dismissible_release_keeps_finger_speed_on_any_width() {
    for vertical in [false, true] {
        for (width, reverse, maximum) in [
            (150.0, false, None),
            (1200.0, false, None),
            (150.0, true, None),
            (1200.0, true, None),
            (150.0, false, Some(2400.0)),
            (1200.0, false, Some(2400.0)),
            (150.0, true, Some(2400.0)),
            (150.0, false, Some(f64::INFINITY)),
        ] {
            let speed = release_speed(width, reverse, maximum, vertical);
            let expected = if reverse { -1000.0 } else { 1500.0 };
            assert!(
                (speed - expected).abs() <= 0.1 * expected.abs(),
                "a {width} px card (maximum {maximum:?}, vertical {vertical}) left at {speed} px/s after a {expected} px/s release"
            );
        }
    }
}

/// A fast drag as one stroke of the mouse: down at (30, 50), twelve moves of 20 px to the right
/// a frame apart, and a release while it moves.
fn fling_out() -> flui_protocol::input::ActionSequence {
    let stroke = (1..=12).fold(
        Pointer::mouse(LogicalPoint::new(30.0, 50.0)).down(),
        |stroke, step| {
            stroke.move_to(
                LogicalPoint::new(30.0 + f64::from(step) * 20.0, 50.0),
                FRAME,
            )
        },
    );
    Gesture::new().pointer(stroke.up()).build()
}

/// A card free to take up to 2400 px keeps its own 150 px: the background its collapse
/// uncovers is painted at the card's laid-out size, and the collapse ends in the dismissal.
pub(crate) fn a_dismissible_collapses_its_laid_out_size() {
    let color = Color::rgb(131, 43, 71);
    let dismissed = Rc::new(Cell::new(0));
    let output = dismissed.clone();
    let card = Dismissible::new(
        crate::common::dismiss_alternatives(),
        flui_widgets::SizedBox::new(150.0, 100.0).child(ColoredBox::new(CARD)),
    )
    .background(ColoredBox::new(color))
    .on_dismissed(move |_, _| output.set(output.get() + 1));
    let mut t = Tester::mount(Constrain::loose(Size::new(2400.0, 100.0)).child(card));
    t.perform(&fling_out());
    let background = painted(&mut t, color).expect("the collapsing background paints");
    assert_eq!((background.width(), background.height()), (150.0, 100.0));
    assert_eq!(dismissed.get(), 0);
    t.settle();
    assert_eq!(dismissed.get(), 1);
    assert_eq!(
        painted(&mut t, color),
        None,
        "the collapsed row paints nothing"
    );
    t.finish();
}

pub(crate) fn a_collapsing_dismissible_migrates_between_registries() {
    exercise_collapse_registry(false);
}

pub(crate) fn a_collapsing_dismissible_survives_a_migration_wake_failure() {
    exercise_collapse_registry(true);
}

/// A collapse in flight moves to the `Vsync` a new scope names; with `fail_wake` the new
/// registry's wake panics first, and the collapse is then run again with a wake that works.
fn exercise_collapse_registry(fail_wake: bool) {
    let color = Color::rgb(131, 43, 71);
    let dismissed = Rc::new(Cell::new(0));
    let output = dismissed.clone();
    let vsync = Vsync::new();
    let card = Dismissible::new(
        crate::common::dismiss_alternatives(),
        flui_widgets::SizedBox::new(150.0, 100.0).child(ColoredBox::new(CARD)),
    )
    .background(ColoredBox::new(color))
    .on_dismissed(move |_, _| output.set(output.get() + 1));
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), card.clone()),
        flui_rendering::constraints::BoxConstraints::loose(Size::new(2400.0, 100.0)),
        vsync.clone(),
    );
    laid.dispatch_pointer_down(30.0, 50.0);
    for step in 1..=12 {
        laid.dispatch_pointer_move_after(
            30.0 + f64::from(step) * 20.0,
            50.0,
            Duration::from_millis(10),
        );
    }
    laid.dispatch_pointer_up(250.0, 50.0);
    laid.pump();
    assert_eq!(dismissed.get(), 0);
    let height = |laid: &LaidOut| {
        laid.draw_ops()
            .into_iter()
            .find_map(|command| {
                if let DrawOp::Rect { rect, paint } = command.op
                    && paint.color == color
                {
                    Some(rect.height())
                } else {
                    None
                }
            })
            .expect("the collapsing background remains painted")
    };
    for _ in 0..32 {
        laid.pump_for(Duration::from_millis(16));
        if height(&laid) < 100.0 {
            break;
        }
    }
    let before = height(&laid);
    assert!(
        before > 0.0 && before < 100.0,
        "the collapse is genuinely in flight: {before}"
    );
    assert!(vsync.has_running());
    let driver = VsyncDriver::new();
    let next = driver.vsync().clone();
    let woke = Rc::new(Cell::new(false));
    if fail_wake {
        driver.set_frame_requester(Some(Rc::new({
            let woke = woke.clone();
            move || {
                woke.set(true);
                panic!("collapse migration wake failed");
            }
        })));
    }
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        laid.pump_widget(VsyncScope::new(next.clone(), card));
    }));
    if let Err(payload) = outcome {
        assert!(fail_wake);
        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some("collapse migration wake failed")
        );
    }
    driver.set_frame_requester(None);
    if fail_wake {
        assert!(woke.get(), "migration reaches the failing hook");
        assert!(
            next.is_empty(),
            "the failed lifecycle actor retires both owners"
        );
        laid.pump_widget(flui_widgets::SizedBox::shrink());
        exercise_collapse_registry(false);
        return;
    }
    assert!(
        vsync.is_empty(),
        "both movement and collapse owners migrate"
    );
    laid.adopt_vsync(next.clone())
        .expect("replacement clock admission");
    assert!(
        next.has_running(),
        "failure retains the accepted collapse owner"
    );
    laid.pump_for(Duration::ZERO);
    assert!((height(&laid) - before).abs() < 1e-8);
    laid.pump_for(Duration::from_millis(16));
    assert!(
        height(&laid) < before,
        "new clock continues the painted collapse"
    );
    assert_eq!(dismissed.get(), 0);
    laid.pump_for(Duration::from_secs(1));
    laid.pump_for(Duration::from_secs(1));
    assert_eq!(
        dismissed.get(),
        1,
        "migrated collapse delivers completion once"
    );
    laid.pump_widget(flui_widgets::SizedBox::shrink());
    assert!(next.is_empty());
}

pub(crate) fn resize_delivery_keeps_accepted_ticks_before_completion() {
    use crate::common::SignalProbe;
    use flui_animation::MotionClock;
    use flui_view::ViewExt;
    use std::cell::RefCell;

    for delivery in [
        UpdateDelivery::Ordered,
        UpdateDelivery::Panicking,
        UpdateDelivery::Replaced,
        UpdateDelivery::Unmounted,
    ] {
        let panicking = matches!(delivery, UpdateDelivery::Panicking);
        let delivered = Rc::new(RefCell::new(Vec::new()));
        let panic_pending = Rc::new(Cell::new(false));
        let generation = Rc::new(Cell::new(1));
        let show = Rc::new(Cell::new(true));
        let probe = {
            let delivered = Rc::clone(&delivered);
            let panic_pending = Rc::clone(&panic_pending);
            let generation = Rc::clone(&generation);
            let show = Rc::clone(&show);
            SignalProbe::new(move |_| {
                if !show.get() {
                    return flui_widgets::SizedBox::shrink().boxed();
                }
                let generation = generation.get();
                let resize_output = Rc::clone(&delivered);
                let dismiss_output = Rc::clone(&delivered);
                let panic_on_resize = Rc::clone(&panic_pending);
                Dismissible::new(
                    crate::common::dismiss_alternatives(),
                    flui_widgets::SizedBox::new(150.0, 100.0).child(ColoredBox::new(CARD)),
                )
                .on_resize(move |_| {
                    resize_output.borrow_mut().push((generation, "resize"));
                    assert!(
                        !panic_on_resize.replace(false),
                        "intentional resize callback panic"
                    );
                })
                .on_dismissed(move |_, _| {
                    dismiss_output.borrow_mut().push((generation, "dismissed"));
                })
                .boxed()
            })
        };
        let driver = VsyncDriver::new();
        let vsync = driver.vsync().clone();
        // A new root view is how the scope hands its probe to build again.
        let root = || VsyncScope::new(vsync.clone(), probe.view());
        let mut laid = lay_out_animated(root(), tight(150.0, 100.0), vsync.clone());
        laid.dispatch_pointer_down(30.0, 50.0);
        for step in 1..=12 {
            laid.dispatch_pointer_move_after(
                30.0 + f64::from(step) * 20.0,
                50.0,
                Duration::from_millis(10),
            );
        }
        laid.dispatch_pointer_up(250.0, 50.0);
        laid.pump();
        delivered.borrow_mut().clear();
        panic_pending.set(panicking);

        // The row came to rest out in the release frame and starts its 300ms
        // collapse after it, so the collapse is anchored at the next tick.
        // Accept the anchor sample, one sample that moves the extent and then
        // completion without letting a build consume the intervening
        // notifications. The anchor leaves the extent where it was, so only
        // the moving sample is a resize.
        let mut clock = MotionClock::new();
        for millis in [170, 220, 470] {
            driver.tick_all(&clock.frame(Duration::from_millis(millis)));
        }
        assert!(
            delivered.borrow().is_empty(),
            "effects wait for the owner frame"
        );
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match delivery {
            UpdateDelivery::Replaced => {
                generation.set(2);
                laid.pump_widget(root());
            }
            UpdateDelivery::Unmounted => {
                show.set(false);
                laid.pump_widget(root());
            }
            _ => laid.tick(),
        }));
        assert_eq!(result.is_err(), panicking);
        if panicking {
            let payload = result.expect_err("the resize failure propagates");
            assert_eq!(
                payload.downcast_ref::<&str>().copied(),
                Some("intentional resize callback panic")
            );
            assert_eq!(*delivered.borrow(), [(1, "resize")]);
            // The owner lane preserves the accepted tail for the next frame
            // when a callback fails; it does not run more effects in that frame.
            laid.tick();
        }
        let expected: Vec<_> = if matches!(delivery, UpdateDelivery::Unmounted) {
            Vec::new()
        } else {
            let generation = generation.get();
            ["resize", "dismissed"]
                .map(|event| (generation, event))
                .to_vec()
        };
        assert_eq!(
            *delivered.borrow(),
            expected,
            "completion must follow accepted non-final samples, including after a callback panic"
        );
        laid.pump_for(Duration::from_secs(1));
        assert_eq!(
            delivered.borrow().len(),
            expected.len(),
            "recovery cannot repeat delivery"
        );
    }
}

/// A card goes out only where its direction and threshold let it: a hard
/// fling that carries it to its extent against a threshold of `1.0` settles
/// back, a right-to-left card goes out toward its reading end to the left,
/// and a touch going down in the window's system-gesture strip leaves the
/// card to the operating system's edge swipe.
pub(crate) fn a_dismissible_goes_out_only_where_its_direction_and_threshold_allow() {
    use flui_foundation::TextDirection;
    use flui_widgets::Directionality;
    let card = |dismissed: &Rc<std::cell::RefCell<Vec<DismissSide>>>| {
        let dismissed = Rc::clone(dismissed);
        Dismissible::new(crate::common::dismiss_alternatives(), ColoredBox::new(CARD))
            .resize_duration(None)
            .on_dismissed(move |_, direction| dismissed.borrow_mut().push(direction))
    };
    // A whole stroke along the row's middle: down at the first of `xs`, a report a `sample`
    // through the rest, held still for `rest` and lifted.
    let stroke = |start: Pointer, xs: &[f64], sample: Duration, rest: Duration| {
        let path = xs.iter().fold(start.down(), |path, &x| {
            path.move_to(LogicalPoint::new(x, 100.0), sample)
        });
        let path = if rest.is_zero() {
            path
        } else {
            path.hold(rest)
        };
        Gesture::new().pointer(path.up()).build()
    };
    let middle = |x: f64| LogicalPoint::new(x, 100.0);

    let dismissed = Rc::default();
    let held = card(&dismissed)
        .dismiss_threshold(DismissDirection::StartToEnd, DismissThreshold::NEVER)
        .dismiss_threshold(DismissDirection::EndToStart, DismissThreshold::NEVER);
    let mut t = show(held, 200, 200);
    // Right, then swung hard back across rest: the release flings the card
    // on toward the reading start, where its threshold keeps it in.
    t.perform(&stroke(
        Pointer::touch(middle(100.0)),
        &[116.0, 132.0, 148.0, 164.0, 180.0, 20.0, 4.0],
        FRAME,
        Duration::ZERO,
    ));
    t.settle();
    assert!(
        dismissed.borrow().is_empty(),
        "a threshold of 1.0 keeps the flung card in"
    );
    assert_eq!(card_edge(&mut t, false), Some(0.0), "and it settled back");
    t.finish();

    // A threshold is a fraction of the extent: anything else is refused
    // where it is made, never stored and then ignored.
    for refused in [f64::NAN, -0.1, 1.5, f64::INFINITY] {
        let error = DismissThreshold::try_new(refused).expect_err("outside 0.0..=1.0");
        assert_eq!(error.fraction().is_nan(), refused.is_nan());
    }
    // A threshold for the axis holds both of its sides: released slowly at
    // 45 % of the extent, past the default but short of 0.9, the card
    // returns on either side.
    for sign in [1.0, -1.0] {
        let dismissed = Rc::default();
        let held = card(&dismissed).dismiss_threshold(
            DismissDirection::Horizontal,
            DismissThreshold::try_new(0.9).expect("0.9 is a fraction of the extent"),
        );
        let mut t = show(held, 200, 200);
        let slow: Vec<f64> = (1..=18)
            .map(|step| 100.0 + sign * f64::from(step) * 5.0)
            .collect::<Vec<f64>>();
        t.perform(&stroke(
            Pointer::mouse(middle(100.0)),
            &slow,
            Duration::from_millis(32),
            Duration::from_millis(200),
        ));
        t.settle();
        assert!(
            dismissed.borrow().is_empty(),
            "side {sign}: a 45 % release under an axis threshold of 0.9 keeps the card in"
        );
        assert_eq!(card_edge(&mut t, false), Some(0.0), "side {sign}");
        t.finish();
    }

    let dismissed = Rc::default();
    let mut t = show(
        Directionality::new(
            TextDirection::Rtl,
            card(&dismissed).direction(DismissDirection::StartToEnd),
        ),
        200,
        200,
    );
    let toward_start: Vec<f64> = (1..=8)
        .map(|step| 150.0 + f64::from(step) * 5.0)
        .collect::<Vec<f64>>();
    t.perform(&stroke(
        Pointer::mouse(middle(150.0)),
        &toward_start,
        FRAME,
        Duration::ZERO,
    ));
    t.settle();
    assert!(
        card_edge(&mut t, false) == Some(0.0) && dismissed.borrow().is_empty(),
        "toward the reading start the card does not move"
    );
    let toward_end: Vec<f64> = (1..=12)
        .map(|step| 150.0 - f64::from(step) * 12.0)
        .collect::<Vec<f64>>();
    t.perform(&stroke(
        Pointer::mouse(middle(150.0)),
        &toward_end,
        FRAME,
        Duration::ZERO,
    ));
    t.settle();
    assert_eq!(
        *dismissed.borrow(),
        [DismissSide::StartToEnd],
        "toward the reading end, to the left, it goes out"
    );
    t.finish();

    for (touch, moved) in [(true, false), (false, true)] {
        let farthest = Rc::new(Cell::new(0.0_f64));
        let tracked = Rc::clone(&farthest);
        let view = card(&Rc::default()).on_update(move |_, details| {
            tracked.set(tracked.get().max(details.progress));
        });
        let mut t = show(view, 200, 200);
        let from_edge = if touch {
            Pointer::touch(middle(6.0))
        } else {
            Pointer::mouse(middle(6.0))
        };
        let path: Vec<f64> = (1..=6)
            .map(|step| 6.0 + f64::from(step) * 10.0)
            .collect::<Vec<f64>>();
        t.perform(&stroke(from_edge, &path, FRAME, FRAME));
        t.settle();
        assert_eq!(
            farthest.get() > 0.1,
            moved,
            "touch {touch}: a contact from the window's edge strip moved the card {}",
            farthest.get()
        );
        t.finish();
    }
}

/// A row slid off its closed stop holds its place in a lazy list: scrolled
/// out of the list's cache band and back mid-slide, it keeps the contact
/// sliding it, and the release dismisses it.
pub(crate) fn a_row_scrolled_out_of_a_lazy_list_mid_slide_keeps_its_slide() {
    use flui_view::ViewExt;
    use flui_widgets::{ListView, ScrollController, ScrollView, SizedBox};

    let dismissed = Rc::new(Cell::new(0));
    let on_dismissed = Rc::clone(&dismissed);
    let row = Rc::new(move |index: usize| {
        (index < 200).then(|| {
            let cell = SizedBox::new(400.0, 50.0).child(ColoredBox::new(CARD));
            if index == 0 {
                let on_dismissed = Rc::clone(&on_dismissed);
                Dismissible::new(crate::common::dismiss_alternatives(), cell)
                    .resize_duration(None)
                    .on_dismissed(move |_, _| on_dismissed.set(on_dismissed.get() + 1))
                    .into_view()
                    .boxed()
            } else {
                cell.into_view().boxed()
            }
        })
    });
    let scroll = ScrollController::new();
    let list = ListView::builder(200, 50.0, move |index| row(index)).controller(scroll.clone());
    let mut t = show(list, 400, 200);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, LogicalPoint::new(20.0, 25.0));
    mouse.move_to(&mut t, LogicalPoint::new(60.0, 25.0));
    mouse.move_to(&mut t, LogicalPoint::new(300.0, 25.0));

    scroll.jump_to(4000.0).expect("no build is running");
    t.pump_for(4 * FRAME);
    scroll.jump_to(0.0).expect("no build is running");
    t.pump_for(4 * FRAME);
    mouse.release(&mut t);
    t.settle();
    assert_eq!(
        dismissed.get(),
        1,
        "the release past the threshold dismisses the row it slid"
    );
    t.finish();
}

pub(crate) fn a_direction_contains_the_sides_it_allows() {
    use DismissDirection as D;
    use DismissSide as S;
    for (direction, allowed) in [
        (D::Horizontal, [true, true, false, false]),
        (D::Vertical, [false, false, true, true]),
        (D::StartToEnd, [true, false, false, false]),
        (D::EndToStart, [false, true, false, false]),
        (D::Up, [false, false, true, false]),
        (D::Down, [false, false, false, true]),
        (D::None, [false; 4]),
    ] {
        let sides = [S::StartToEnd, S::EndToStart, S::Up, S::Down];
        for (side, expected) in sides.into_iter().zip(allowed) {
            assert_eq!(direction.contains(side), expected, "{direction:?} {side:?}");
        }
    }
}

/// `on_resize` is reported for each frame that advances the collapse, and not for the
/// notifications that leave its progress where it was: the collapse's run starting notifies its
/// value listeners at progress 0 (ADR-0425 §2), and so does its anchor sample.
pub(crate) fn a_resize_is_reported_for_each_advance_of_the_collapse() {
    let color = Color::rgb(131, 43, 71);
    let resized = Rc::new(Cell::new(0_usize));
    let card = Dismissible::new(
        crate::common::dismiss_alternatives(),
        flui_widgets::SizedBox::new(150.0, 100.0).child(ColoredBox::new(CARD)),
    )
    .background(ColoredBox::new(color))
    .on_resize({
        let resized = Rc::clone(&resized);
        move |_| resized.set(resized.get() + 1)
    });
    let mut t = Tester::mount(Constrain::loose(Size::new(2400.0, 100.0)).child(card));
    // The fling leaves the row at rest out, so the next frame starts the collapse and samples
    // it at progress 0; every later frame that still paints the row advanced it.
    t.perform(&fling_out());
    let mut per_frame = Vec::new();
    loop {
        let before = resized.get();
        t.pump();
        if painted(&mut t, color).is_none() {
            break;
        }
        per_frame.push(resized.get() - before);
        assert!(per_frame.len() < 120, "the collapse ended");
    }
    let (starting, advancing) = per_frame
        .split_first()
        .expect("the collapse painted a frame");
    assert!(!advancing.is_empty(), "the collapse advanced over frames");
    assert_eq!(
        *starting, 0,
        "the frame that starts the collapse reported a resize"
    );
    assert!(
        advancing.iter().all(|&calls| calls == 1),
        "each frame that advances the collapse reports one resize: {advancing:?}"
    );
    t.finish();
}
