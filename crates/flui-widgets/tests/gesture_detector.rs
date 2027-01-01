//! End-to-end gesture recognition: a `GestureDetector`'s `on_tap` fires when the
//! user taps (pointer down then up) its child. Drives the real recognizer +
//! presentation-owned arena through the hit-test + binding dispatch path. The
//! binding alone closes and sweeps the shared arena.

use flui_view::{LifecycleContext, Signal};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::{in_window, mounted_views};
use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerButton;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, Tester};
use flui_testing::widgets::SharedSignal;
use flui_view::IntoView;
use flui_widgets::{ColoredBox, DragSlot, GestureDetector, TransformSlot};

/// Why a mounted subject of this file breaks a rule of the screen: it stands alone, and what
/// answers for it (its name, its keys, the action beside the gesture) is the application's.
const BARE: &str = "the subject stands alone, without what an application puts around it";

/// `view` in a window of exactly `size`.
fn mount(view: impl IntoView, size: Size) -> Tester {
    Tester::mount(Constrain::tight(size).child(view))
}

/// The touch contact a row holds between its steps.
fn finger() -> HeldPointer {
    HeldPointer::touch()
}

/// A finger that touches at `from`, goes through `points` a frame each, and lifts.
fn stroke(from: LogicalPoint, points: &[LogicalPoint]) -> Pointer {
    Pointer::touch(from).down().through(points).up()
}

/// The mouse a row presses its secondary button with.
fn mouse() -> HeldPointer {
    HeldPointer::mouse()
}

#[test]
pub(crate) fn drag_motion_retains_root_units_under_scale_and_rotation() {
    use flui_foundation::geometry::{Matrix4, Offset};
    use flui_painting::Alignment;
    use flui_widgets::{SizedBox, Transform};
    use std::{cell::RefCell, rc::Rc};

    for (matrix, expected_local) in [
        (Matrix4::scaling(2.0, 2.0, 1.0), Offset::new(10.0, 0.0)),
        (
            Matrix4::rotation_z(std::f64::consts::FRAC_PI_2),
            Offset::new(0.0, -20.0),
        ),
    ] {
        let updates = Rc::new(RefCell::new(Vec::new()));
        let ends = Rc::new(RefCell::new(Vec::new()));
        let update_log = updates.clone();
        let end_log = ends.clone();
        let mut t = mount(
            Transform::new(matrix).alignment(Alignment::CENTER).child(
                GestureDetector::new()
                    .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                    .drag(
                        DragSlot::pan()
                            .on_update(move |_, details| update_log.borrow_mut().push(details))
                            .on_end(move |_, details| end_log.borrow_mut().push(details)),
                    )
                    .child(SizedBox::new(100.0, 100.0)),
            ),
            Size::new(100.0, 100.0),
        );
        finger().press(&mut t, LogicalPoint::new(20.0, 20.0));
        // The release reads the stroke's speed, so its moves are a frame apart in one step.
        let stroke = [50.0, 70.0, 90.0].map(|x| LogicalPoint::new(x, 20.0));
        finger().flick(&mut t, &stroke);
        let updates = updates.borrow();
        assert_eq!(
            updates.len(),
            3,
            "the binding resolves its sole default owner before movement"
        );
        for (update, root_delta) in updates.iter().zip([30.0, 20.0, 20.0]) {
            let expected_local = expected_local * (root_delta / 20.0);
            assert!(
                (update.delta.dx - expected_local.dx).abs() < 1e-9,
                "{matrix:?}: {update:?}"
            );
            assert!(
                (update.delta.dy - expected_local.dy).abs() < 1e-9,
                "{matrix:?}: {update:?}"
            );
            assert_eq!(update.global_delta, Offset::new(root_delta, 0.0));
        }
        let ends = ends.borrow();
        assert_eq!(ends.len(), 1);
        let end = &ends[0];
        let global = end.global_velocity.pixels_per_second;
        assert!(global.dx > 500.0 && global.dy.abs() < 1e-9);
        let root_fling = end.global_fling_velocity().pixels_per_second;
        let local_fling = end.fling_velocity().pixels_per_second;
        assert!(root_fling.dx > 0.0 && root_fling.dy.abs() < 1e-9);
        let (x, y) = matrix.transform_point(local_fling.dx, local_fling.dy);
        assert!(
            (root_fling.dx - x).abs() < 1e-6 && (root_fling.dy - y).abs() < 1e-6,
            "the admitted local fling policy survives conversion to root units"
        );
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

#[test]
pub(crate) fn binding_admits_distinct_drag_sequences_when_pointer_ids_are_reused() {
    use std::{cell::RefCell, rc::Rc};
    let admitted = Rc::new(RefCell::new(Vec::new()));
    let observed = admitted.clone();
    let mut t = in_window(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(
                DragSlot::pan()
                    .on_start(move |_, details| {
                        observed
                            .borrow_mut()
                            .push(details.sequence.expect("binding-owned identity"));
                    })
                    .on_update(|_, _| {}),
            )
            .child(flui_widgets::SizedBox::new(100.0, 100.0)),
        100,
        100,
    );
    for cancelled in [false, true, false] {
        finger().press(&mut t, LogicalPoint::new(20.0, 20.0));
        finger().move_to(&mut t, LogicalPoint::new(20.0, 70.0));
        if cancelled {
            finger().cancel(&mut t);
        } else {
            finger().release(&mut t);
        }
    }
    let admitted = admitted.borrow();
    assert_eq!(admitted.len(), 3);
    assert!(
        admitted.windows(2).all(|pair| pair[0] < pair[1]),
        "reused pointer IDs must not alias an older sequence"
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn nested_native_scale_loser_recovers_touch_after_winner_terminal() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_interaction::events::{
        make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::pointer::HitTestBehavior;
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use flui_widgets::{Center, SizedBox};
    use std::{cell::RefCell, rc::Rc};

    for terminal in [PanZoomPhase::End, PanZoomPhase::Cancelled] {
        let outer = Rc::new(RefCell::new(Vec::new()));
        let inner = Rc::new(RefCell::new(Vec::new()));
        let (outer_start, outer_update, outer_end, outer_cancel) =
            (outer.clone(), outer.clone(), outer.clone(), outer.clone());
        let (inner_start, inner_update, inner_end, inner_cancel) =
            (inner.clone(), inner.clone(), inner.clone(), inner.clone());
        let mut t = in_window(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .transform(
                    TransformSlot::new()
                        .on_start(move |_, _| outer_start.borrow_mut().push("start"))
                        .on_update(move |_, _| outer_update.borrow_mut().push("update"))
                        .on_end(move |_, _| outer_end.borrow_mut().push("end"))
                        .on_cancel(move |_| outer_cancel.borrow_mut().push("cancel")),
                )
                .child(
                    Center::new().child(
                        SizedBox::new(100.0, 100.0).child(
                            GestureDetector::new()
                                .transform(
                                    TransformSlot::new()
                                        .on_start(move |_, _| {
                                            inner_start.borrow_mut().push("start");
                                        })
                                        .on_update(move |_, _| {
                                            inner_update.borrow_mut().push("update");
                                        })
                                        .on_end(move |_, _| inner_end.borrow_mut().push("end"))
                                        .on_cancel(move |_| {
                                            inner_cancel.borrow_mut().push("cancel");
                                        }),
                                )
                                .child(ColoredBox::new(Color::RED)),
                        ),
                    ),
                ),
            200,
            200,
        );
        let source = PointerSource::new(
            PointerId::try_from(500_u64).expect("nonzero native source"),
            PointerKind::Mouse,
        );
        let send = |t: &mut Tester, time, phase| {
            t.platform()
                .pointer(PointerEvent::PanZoom(PanZoomEvent::new(
                    source,
                    EventTime::from_nanos(time),
                    PointerPosition::try_new(Point::new(100.0, 100.0)).expect("finite focal point"),
                    phase,
                )));
        };
        let zoom = |scale| {
            PanZoomPhase::Update(
                PanZoomTransform::try_new(scale, 0.0).expect("finite native scale"),
            )
        };
        for round in 0_u64..2 {
            inner.borrow_mut().clear();
            outer.borrow_mut().clear();
            send(&mut t, round * 100, PanZoomPhase::Start);
            send(&mut t, round * 100 + 10, zoom(1.2));
            send(&mut t, round * 100 + 20, zoom(1.5));
            send(&mut t, round * 100 + 30, terminal);
            assert_eq!(
                inner.borrow().as_slice(),
                [
                    "start",
                    "update",
                    "update",
                    if terminal == PanZoomPhase::End {
                        "end"
                    } else {
                        "cancel"
                    }
                ],
                "the exact leaf winner owns all updates and its terminal"
            );
            assert!(
                outer.borrow().is_empty(),
                "a dormant losing ancestor publishes no native callbacks"
            );
            let first = PointerId::try_from(501_u64).expect("nonzero first touch");
            let second = PointerId::try_from(502_u64).expect("nonzero second touch");
            // Both contacts hit only the ancestor, above the centered leaf.
            for (pointer, x) in [(first, 20.0), (second, 80.0)] {
                t.platform().pointer(
                    make_down_event_for_id(pointer, Offset::new(x, 20.0), PointerKind::Touch)
                        .expect("finite touch Down"),
                );
            }
            t.platform().pointer(
                make_move_event_for_id(second, Offset::new(180.0, 20.0), PointerKind::Touch)
                    .expect("finite touch Move"),
            );
            assert_eq!(
                outer.borrow().first().copied(),
                Some("start"),
                "losing native admission must not block a later two-contact gesture"
            );
            for (pointer, x) in [(first, 20.0), (second, 180.0)] {
                t.platform().pointer(
                    make_up_event_for_id(pointer, Offset::new(x, 20.0), PointerKind::Touch)
                        .expect("finite touch Up"),
                );
            }
            assert_eq!(
                outer
                    .borrow()
                    .iter()
                    .filter(|event| **event == "end")
                    .count(),
                1
            );
            assert_eq!(
                inner.borrow().len(),
                4,
                "touch recovery cannot alter the native winner"
            );
        }
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

/// A pan inside `PanClaimRegion(PanClaim::None)` keeps a horizontal contact an
/// enclosing horizontal drag would otherwise own (ADR-0208 rule 1).
#[test]
pub(crate) fn pan_claim_region_keeps_the_pan_from_an_enclosing_drag() {
    use flui_interaction::gesture::PanClaim;
    use flui_view::BoxedView;
    use flui_view::prelude::IntoView;
    use flui_widgets::PanClaimRegion;
    use std::{cell::RefCell, rc::Rc};
    for claim in [None, Some(PanClaim::None)] {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let (pan, pager) = (Rc::clone(&calls), Rc::clone(&calls));
        let map = GestureDetector::new()
            .drag(DragSlot::pan().on_start(move |_, _| pan.borrow_mut().push("pan")))
            .child(ColoredBox::new(Color::rgb(10, 20, 30)));
        let inner = match claim {
            Some(claim) => BoxedView::new(PanClaimRegion::new(claim, map).into_view()),
            None => BoxedView::new(map.into_view()),
        };
        let mut t = mount(
            GestureDetector::new()
                .drag(DragSlot::horizontal().on_start(move |_, _| pager.borrow_mut().push("pager")))
                .child(inner),
            Size::new(100.0, 100.0),
        );
        finger().press(&mut t, LogicalPoint::new(10.0, 50.0));
        finger().move_to(&mut t, LogicalPoint::new(50.0, 50.0));
        finger().move_to(&mut t, LogicalPoint::new(60.0, 50.0));
        finger().release(&mut t);
        let expected = if claim.is_some() { "pan" } else { "pager" };
        assert_eq!(calls.borrow().as_slice(), [expected], "{claim:?}");
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

/// A detector whose tap and double tap would wait past the preset's
/// `max_resolution_delay` reports the refused composition as a build
/// diagnostic (ADR-0208 §3), and its tap still works uncomposed.
#[test]
pub(crate) fn a_composition_past_the_delay_ceiling_is_reported() {
    use std::time::Duration;
    let taps = Arc::new(AtomicUsize::new(0));
    let tapped = Arc::clone(&taps);
    let settings = flui_interaction::gesture::GestureSettings::default()
        .with_double_tap_timeout(Duration::from_secs(2));
    let (mut t, log) = flui_testing::log_capture::capture(|| {
        in_window(
            crate::gesture_settings::SettingsScope::new(
                settings,
                GestureDetector::new()
                    .on_tap(move |_| {
                        tapped.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_double_tap(|_| {})
                    .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            ),
            100,
            100,
        )
    });
    assert!(
        log.records().iter().any(|record| {
            record.level == tracing::Level::WARN
                && record.target == "flui.input.gesture_detector"
                && record.message.contains("composition refused")
        }),
        "the refusal is reported:\n{log}"
    );
    finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
    finger().release(&mut t);
    t.pump_for(Duration::from_secs(3));
    assert_eq!(taps.load(Ordering::SeqCst), 1, "the tap still works");
}

/// A detector's drag and transform slots carry the recognizers' locks: a
/// railed pan that starts near the horizontal axis moves on it alone, and a
/// transform locked against rotation that begins as a pan does not turn.
#[test]
pub(crate) fn drag_and_transform_slots_carry_their_locks() {
    use flui_interaction::gesture::{AxisLock, TransformLock};
    use std::{cell::RefCell, rc::Rc};

    // One finger, ten pixels right for each pixel and a half down.
    let near_axis: Vec<LogicalPoint> = (1..=8)
        .map(|step| {
            let step = f64::from(step);
            LogicalPoint::new(50.0 + 10.0 * step, 150.0 + 1.5 * step)
        })
        .collect();
    for (lock, railed) in [(AxisLock::Rails, true), (AxisLock::Free, false)] {
        let vertical = Rc::new(RefCell::new(0.0_f64));
        let moved = Rc::clone(&vertical);
        let mut t = in_window(
            GestureDetector::new()
                .drag(DragSlot::pan().axis_lock(lock).on_update(move |_, update| {
                    *moved.borrow_mut() += update.delta.dy;
                }))
                .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            300,
            300,
        );
        t.perform(
            &Gesture::new()
                .pointer(stroke(LogicalPoint::new(50.0, 150.0), &near_axis))
                .build(),
        );
        let dy = *vertical.borrow();
        assert_eq!(
            dy.abs() < f64::EPSILON,
            railed,
            "{lock:?}: vertical travel {dy}"
        );
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }

    // Two fingers 200 pixels apart move right together, then turn about their middle.
    let pan_then_turn = |x: f64, turn: f64| {
        let points: Vec<LogicalPoint> = (1..=20)
            .map(|round| {
                let (panned, turned) = (round.min(10), (round - 10).max(0));
                LogicalPoint::new(
                    x + 4.0 * f64::from(panned),
                    150.0 + turn * f64::from(turned),
                )
            })
            .collect();
        stroke(LogicalPoint::new(x, 150.0), &points)
    };
    for (lock, turns) in [
        (TransformLock::Rotation, false),
        (TransformLock::None, true),
    ] {
        let rotation = Rc::new(RefCell::new(0.0_f64));
        let turned = Rc::clone(&rotation);
        let mut t = in_window(
            GestureDetector::new()
                .transform(
                    TransformSlot::new()
                        .transform_lock(lock)
                        .on_update(move |_, update| *turned.borrow_mut() = update.rotation),
                )
                .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            300,
            300,
        );
        t.perform(
            &Gesture::new()
                .pointer(pan_then_turn(50.0, -5.0))
                .pointer(pan_then_turn(250.0, 5.0))
                .build(),
        );
        let rotation = *rotation.borrow();
        assert_eq!(rotation.abs() > 0.3, turns, "{lock:?}: rotation {rotation}");
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }

    // Two fingers 100 pixels apart drift right, and down by three for each twenty.
    let drift = |x: f64| {
        let points: Vec<LogicalPoint> = (1..=40)
            .map(|round| {
                let round = f64::from(round);
                LogicalPoint::new(x + 2.0 * round, 150.0 + 0.3 * round)
            })
            .collect();
        stroke(LogicalPoint::new(x, 150.0), &points)
    };
    for (lock, railed) in [(AxisLock::Rails, true), (AxisLock::Free, false)] {
        let vertical = Rc::new(RefCell::new(0.0_f64));
        let moved = Rc::clone(&vertical);
        let mut t = in_window(
            GestureDetector::new()
                .transform(
                    TransformSlot::new()
                        .axis_lock(lock)
                        .on_update(move |_, update| {
                            *moved.borrow_mut() += update.focal_point_delta.dy;
                        }),
                )
                .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            300,
            300,
        );
        t.perform(
            &Gesture::new()
                .pointer(drift(50.0))
                .pointer(drift(150.0))
                .build(),
        );
        let dy = *vertical.borrow();
        assert_eq!(
            dy.abs() < f64::EPSILON,
            railed,
            "{lock:?}: focal vertical travel {dy}"
        );
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

/// A scope that hands its subtree another arena handle: here, a
/// `PanClaim::None` region once `claimed` is set.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct SwitchingScope {
    claimed: SharedSignal<bool>,
    child: flui_view::BoxedView,
}

struct SwitchingScopeState {
    claimed: Signal<bool>,
    handles: Option<(
        flui_interaction::gesture::GestureArena,
        flui_interaction::gesture::GestureArena,
    )>,
}

impl flui_view::StatefulView for SwitchingScope {
    type State = SwitchingScopeState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwitchingScopeState {
            claimed: self.claimed.bind(ctx),
            handles: None,
        }
    }
}

impl flui_view::ViewState<SwitchingScope> for SwitchingScopeState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let plain = flui_view::environment::GestureArenaScope::of(ctx);
        let claimed = plain.with_pan_claim(flui_interaction::gesture::PanClaim::None);
        self.handles = Some((plain, claimed));
    }
    fn build(
        &self,
        view: &SwitchingScope,
        ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        let (plain, claimed) = self.handles.as_ref().expect("mounted handles");
        let arena = if self.claimed.get(ctx) {
            claimed
        } else {
            plain
        };
        flui_view::environment::GestureArenaScope::new(arena.clone(), view.child.clone())
    }
}

impl std::fmt::Debug for SwitchingScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SwitchingScope")
    }
}

impl std::fmt::Debug for SwitchingScopeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SwitchingScopeState")
    }
}

/// Live recognizers follow the arena their scope hands them: once the scope
/// above a pan turns into a `PanClaim::None` region, the pan keeps the
/// horizontal contact the enclosing drag took before; and a rebuilt
/// `PanClaimRegion` is the same region, so the recognizers inside it stay.
#[test]
pub(crate) fn recognizers_follow_a_changed_arena_scope() {
    use flui_interaction::gesture::PanClaim;
    use flui_view::prelude::IntoView;
    use flui_widgets::PanClaimRegion;
    use std::{cell::RefCell, rc::Rc};

    let calls = Rc::new(RefCell::new(Vec::new()));
    let (pan, pager) = (Rc::clone(&calls), Rc::clone(&calls));
    let claimed = SharedSignal::new(false);
    let map = GestureDetector::new()
        .drag(DragSlot::pan().on_start(move |_, _| pan.borrow_mut().push("pan")))
        .child(ColoredBox::new(Color::rgb(10, 20, 30)));
    let mut t = mount(
        GestureDetector::new()
            .drag(DragSlot::horizontal().on_start(move |_, _| pager.borrow_mut().push("pager")))
            .child(SwitchingScope {
                claimed: claimed.clone(),
                child: flui_view::BoxedView::new(map.into_view()),
            }),
        Size::new(100.0, 100.0),
    );
    let swipe = |t: &mut Tester| {
        finger().press(t, LogicalPoint::new(10.0, 50.0));
        finger().move_to(t, LogicalPoint::new(50.0, 50.0));
        finger().move_to(t, LogicalPoint::new(60.0, 50.0));
        finger().release(t);
    };
    swipe(&mut t);
    claimed.update(|claimed| *claimed = true);
    t.pump();
    swipe(&mut t);
    assert_eq!(
        calls.borrow().as_slice(),
        ["pager", "pan"],
        "the pan joins the region its scope now declares"
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();

    let (created, rebuilt) = (
        Rc::new(std::cell::Cell::new(0_u32)),
        SharedSignal::new(0_u32),
    );
    let factory = CountingPan(Rc::clone(&created));
    let mut t = mount(
        Rebuilding {
            revision: rebuilt.clone(),
            child: Rc::new(move || {
                let detector = flui_widgets::RawGestureDetector::new()
                    .recognizer(factory.clone())
                    .child(ColoredBox::new(Color::rgb(10, 20, 30)));
                flui_view::BoxedView::new(PanClaimRegion::new(PanClaim::None, detector).into_view())
            }),
        },
        Size::new(100.0, 100.0),
    );
    rebuilt.update(|revision| *revision += 1);
    t.pump();
    assert_eq!(
        created.get(),
        1,
        "a rebuilt region is the same region: its recognizers stay"
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// Builds a pan and counts how many it built.
#[derive(Clone)]
struct CountingPan(std::rc::Rc<std::cell::Cell<u32>>);

impl flui_widgets::GestureRecognizerFactory for CountingPan {
    type Recognizer = flui_interaction::gesture::DragGestureRecognizer;

    fn create(&self, ctx: &flui_widgets::RecognizerContext) -> std::rc::Rc<Self::Recognizer> {
        self.0.set(self.0.get() + 1);
        flui_interaction::gesture::DragGestureRecognizer::builder(
            ctx.arena().clone(),
            flui_interaction::gesture::DragAxis::Free,
        )
        .build()
    }

    fn update(&self, _recognizer: &Self::Recognizer) {}
}

/// A rebuild that retires a recognizer whose cancellation panics still
/// reconfigures the recognizers it keeps: the kept tap reads the new
/// factory's configuration.
#[test]
pub(crate) fn a_retired_recognizer_panicking_on_cancel_leaves_the_kept_ones_updated() {
    use flui_view::prelude::IntoView;
    use std::cell::Cell;
    use std::rc::Rc;

    let configured = Rc::new(Cell::new(0_u32));
    let retiring = Rc::new(Cell::new(false));
    let revision = SharedSignal::new(0_u32);
    let mut t = mount(
        Rebuilding {
            revision: revision.clone(),
            child: {
                let (configured, retiring) = (Rc::clone(&configured), Rc::clone(&retiring));
                Rc::new(move || {
                    let mut detector = flui_widgets::RawGestureDetector::new();
                    if !retiring.get() {
                        detector = detector.recognizer(CancelPanics);
                    }
                    let tag = if retiring.get() { 2 } else { 1 };
                    detector = detector.recognizer(TaggedTap(Rc::clone(&configured), tag));
                    flui_view::BoxedView::new(
                        detector
                            .child(ColoredBox::new(Color::rgb(10, 20, 30)))
                            .into_view(),
                    )
                })
            },
        },
        Size::new(100.0, 100.0),
    );
    assert_eq!(configured.get(), 1);
    // The pan takes the contact, so retiring it cancels a live drag.
    finger().press(&mut t, LogicalPoint::new(10.0, 50.0));
    finger().move_to(&mut t, LogicalPoint::new(60.0, 50.0));
    retiring.set(true);
    revision.update(|revision| *revision += 1);
    // The pan's end panics while the rebuild retires it.
    t.pump();
    finger().release(&mut t);
    assert_eq!(
        configured.get(),
        2,
        "the kept tap took the rebuilt factory's configuration"
    );
    t.finish();
}

/// Builds a pan whose cancellation panics.
#[derive(Clone)]
struct CancelPanics;

impl flui_widgets::GestureRecognizerFactory for CancelPanics {
    type Recognizer = flui_interaction::gesture::DragGestureRecognizer;

    fn create(&self, ctx: &flui_widgets::RecognizerContext) -> std::rc::Rc<Self::Recognizer> {
        flui_interaction::gesture::DragGestureRecognizer::builder(
            ctx.arena().clone(),
            flui_interaction::gesture::DragAxis::Free,
        )
        .on_start(|_| {})
        .on_end(|_| panic!("intentional pan end panic"))
        .on_cancel(|| panic!("intentional pan cancel panic"))
        .build()
    }

    fn update(&self, _recognizer: &Self::Recognizer) {}
}

/// Builds a tap and records the tag of the factory that last configured it.
#[derive(Clone)]
struct TaggedTap(std::rc::Rc<std::cell::Cell<u32>>, u32);

impl flui_widgets::GestureRecognizerFactory for TaggedTap {
    type Recognizer = flui_interaction::gesture::TapGestureRecognizer;

    fn create(&self, ctx: &flui_widgets::RecognizerContext) -> std::rc::Rc<Self::Recognizer> {
        self.0.set(self.1);
        flui_interaction::gesture::TapGestureRecognizer::builder(ctx.arena().clone()).build()
    }

    fn update(&self, _recognizer: &Self::Recognizer) {
        self.0.set(self.1);
    }
}

/// Builds a fresh `child` whenever `revision` changes.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct Rebuilding {
    revision: SharedSignal<u32>,
    child: std::rc::Rc<dyn Fn() -> flui_view::BoxedView>,
}

struct RebuildingState {
    revision: Signal<u32>,
}

impl flui_view::StatefulView for Rebuilding {
    type State = RebuildingState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RebuildingState {
            revision: self.revision.bind(ctx),
        }
    }
}

impl flui_view::ViewState<Rebuilding> for RebuildingState {
    fn build(
        &self,
        view: &Rebuilding,
        ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        let _ = self.revision.get(ctx);
        (view.child)()
    }
}

impl std::fmt::Debug for Rebuilding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rebuilding")
    }
}

impl std::fmt::Debug for RebuildingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RebuildingState")
    }
}

/// A detector with a drag slot and a transform slot splits the contacts: one
/// finger (or the mouse) pans and never scales, and a two-finger pinch
/// scales and never pans. The transform's scale needs two contacts, so on a
/// lone contact it does not take the motion from the pan; it used to, and the
/// pan was cancelled on every one-contact drag while the scale never started.
#[test]
pub(crate) fn drag_and_transform_slots_split_one_contact_from_two() {
    use flui_protocol::input::ActionSequence;
    use std::{cell::RefCell, rc::Rc};

    let across = |x: f64, step_by: f64| -> Vec<LogicalPoint> {
        (1..=10)
            .map(|step| LogicalPoint::new(x + step_by * f64::from(step), 50.0))
            .collect()
    };
    let start = LogicalPoint::new(20.0, 50.0);
    let alone = |pointer: Pointer| {
        Gesture::new()
            .pointer(pointer.down().through(&across(20.0, 6.0)).up())
            .build()
    };
    let pinch = Gesture::new()
        .pointer(stroke(LogicalPoint::new(40.0, 50.0), &across(40.0, -3.0)))
        .pointer(stroke(LogicalPoint::new(60.0, 50.0), &across(60.0, 3.0)))
        .build();
    let cases: [(&str, ActionSequence, &[&str]); 3] = [
        (
            "one finger",
            alone(Pointer::touch(start)),
            &["pan start", "pan end"],
        ),
        (
            "mouse",
            alone(Pointer::mouse(start)),
            &["pan start", "pan end"],
        ),
        ("two-finger pinch", pinch, &["scale start", "scale end"]),
    ];
    for (name, gesture, expected) in cases {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let record = |call: &'static str| {
            let calls = Rc::clone(&calls);
            move || calls.borrow_mut().push(call)
        };
        let (pan_start, pan_end, scale_start, scale_end) = (
            record("pan start"),
            record("pan end"),
            record("scale start"),
            record("scale end"),
        );
        let mut t = in_window(
            GestureDetector::new()
                .drag(
                    DragSlot::pan()
                        .on_start(move |_, _| pan_start())
                        .on_end(move |_, _| pan_end()),
                )
                .transform(
                    TransformSlot::new()
                        .on_start(move |_, _| scale_start())
                        .on_end(move |_, _| scale_end()),
                )
                .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            100,
            100,
        );
        t.perform(&gesture);
        t.pump();
        assert_eq!(calls.borrow().as_slice(), expected, "{name}");
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

#[derive(Clone, flui_view::prelude::StatefulView)]
struct ComposedDetector {
    detector: GestureDetector,
}

struct ComposedDetectorState {
    branch: Option<flui_interaction::gesture::GestureArena>,
}

impl flui_view::StatefulView for ComposedDetector {
    type State = ComposedDetectorState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ComposedDetectorState { branch: None }
    }
}

impl flui_view::ViewState<ComposedDetector> for ComposedDetectorState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        let arena = flui_view::environment::GestureArenaScope::of(ctx);
        let (first, _) = arena
            .compose(flui_interaction::gesture::GestureComposition::Exclusive)
            .expect("presentation root")
            .into_branches();
        self.branch = Some(first);
    }
    fn build(
        &self,
        view: &ComposedDetector,
        _: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_view::environment::GestureArenaScope::new(
            self.branch.as_ref().expect("mounted branch").clone(),
            view.detector.clone(),
        )
    }
}

#[test]
pub(crate) fn a_detector_in_a_composed_scope_preserves_double_tap_timing() {
    use std::time::Duration;
    for double in [false, true] {
        let taps = Arc::new(AtomicUsize::new(0));
        let doubles = Arc::new(AtomicUsize::new(0));
        let (tap, double_tap) = (Arc::clone(&taps), Arc::clone(&doubles));
        let mut t = mount(
            ComposedDetector {
                detector: GestureDetector::new()
                    .on_tap(move |_| {
                        tap.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_double_tap(move |_| {
                        double_tap.fetch_add(1, Ordering::SeqCst);
                    })
                    .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            },
            Size::new(100.0, 100.0),
        );
        finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
        finger().release(&mut t);
        t.pump_for(Duration::from_millis(50));
        assert_eq!(taps.load(Ordering::SeqCst), 0);
        if double {
            finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
            finger().release(&mut t);
        }
        t.pump_for(Duration::from_millis(400));
        assert_eq!(taps.load(Ordering::SeqCst), usize::from(!double));
        assert_eq!(doubles.load(Ordering::SeqCst), usize::from(double));
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

#[derive(Clone, flui_view::prelude::StatefulView)]
struct ConfiguredGesture {
    settings: flui_interaction::gesture::GestureSettings,
    detector: GestureDetector,
}

struct ConfiguredGestureState {
    arena: Option<flui_interaction::gesture::GestureArena>,
}

impl flui_view::StatefulView for ConfiguredGesture {
    type State = ConfiguredGestureState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ConfiguredGestureState { arena: None }
    }
}

impl flui_view::ViewState<ConfiguredGesture> for ConfiguredGestureState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        self.arena = Some(flui_view::environment::GestureArenaScope::of(ctx));
    }

    fn build(
        &self,
        view: &ConfiguredGesture,
        _: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_view::environment::GestureArenaScope::new(
            self.arena
                .as_ref()
                .expect("mounted presentation arena")
                .clone(),
            view.detector.clone(),
        )
        .settings(view.settings.clone())
    }
}

#[test]
pub(crate) fn scoped_estimator_controls_delivered_drag_velocity() {
    use std::{cell::Cell, rc::Rc};

    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{GestureSettings, VelocityEstimator};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
            PointerPosition, PointerPress, PointerRelease, PointerSample, PointerSource,
        },
    };

    // Four samples 10 ms apart at x = 10, 40, 60, 70 distinguish all four
    // algorithms: an exactly quadratic deceleration has terminal LSQ slope
    // 500 px/s; the weighted recent intervals give 2550/1950 px/s, and the
    // impulse integration gives 1589.9257985831982 px/s. A constant-speed
    // trace would pass even if the configured strategy were ignored.
    for (estimator, expected) in [
        (VelocityEstimator::LeastSquares, 500.0),
        (VelocityEstimator::Impulse, 1_589.925_798_583_198_2),
        (VelocityEstimator::Ios, 2550.0),
        (VelocityEstimator::Macos, 1950.0),
    ] {
        for kind in [PointerKind::Touch, PointerKind::Mouse] {
            for horizontal in [false, true] {
                let delivered = Rc::new(Cell::new(None));
                let observed = Rc::clone(&delivered);
                let detector = if horizontal {
                    GestureDetector::new().drag(DragSlot::horizontal().on_end(move |_, details| {
                        assert!(
                            observed
                                .replace(Some(details.velocity.pixels_per_second.dx))
                                .is_none()
                        );
                    }))
                } else {
                    GestureDetector::new().drag(DragSlot::pan().on_end(move |_, details| {
                        assert!(
                            observed
                                .replace(Some(details.velocity.pixels_per_second.dx))
                                .is_none()
                        );
                    }))
                }
                .child(ColoredBox::new(Color::rgb(10, 20, 30)));
                let mut t = in_window(
                    ConfiguredGesture {
                        settings: GestureSettings::default().with_velocity_estimator(estimator),
                        detector,
                    },
                    150,
                    100,
                );
                let info =
                    PointerSource::new(PointerId::try_from(1_u64).expect("authored contact"), kind);
                let sample = |millis: u64, x| {
                    PointerSample::new(
                        EventTime::from_nanos(millis * 1_000_000),
                        PointerPosition::try_new(Point::new(x, 40.0)).expect("finite position"),
                    )
                };
                let held = PointerButtons::NONE.with(PointerButton::PRIMARY);
                t.platform().pointer(PointerEvent::Down(PointerPress::new(
                    info,
                    PointerButton::PRIMARY,
                    PointerButtons::NONE,
                    sample(0, 10.0),
                )));
                t.platform().pointer(PointerEvent::Move(
                    PointerMove::new(info, held, sample(30, 70.0))
                        .with_coalesced(vec![sample(10, 40.0), sample(20, 60.0)]),
                ));
                t.platform().pointer(PointerEvent::Up(PointerRelease::new(
                    info,
                    PointerButton::PRIMARY,
                    held,
                    sample(30, 70.0),
                )));
                let actual = delivered
                    .get()
                    .expect("completed drag delivers an end callback");
                assert!(
                    (actual - expected).abs() < 1e-6,
                    "{estimator:?}, {kind:?}, horizontal={horizontal}: got {actual}, expected {expected}"
                );
                t.expect_finding(AuditRule::NoAlternative, BARE);
                t.finish();
            }
        }
    }
}

#[test]
pub(crate) fn scoped_settings_control_touch_recognition_thresholds() {
    use std::{cell::Cell, rc::Rc};

    use flui_interaction::gesture::GestureSettings;

    for family in ["tap", "pan", "horizontal drag"] {
        for configured in [false, true] {
            let callbacks = Rc::new(Cell::new(0));
            let observed = Rc::clone(&callbacks);
            let competing_taps = Rc::new(Cell::new(0));
            let detector = match family {
                "tap" => GestureDetector::new().on_tap(move |_| observed.set(observed.get() + 1)),
                "pan" => GestureDetector::new()
                    .drag(DragSlot::pan().on_start(move |_, _| observed.set(observed.get() + 1))),
                _ => GestureDetector::new().drag(
                    DragSlot::horizontal().on_start(move |_, _| observed.set(observed.get() + 1)),
                ),
            };
            // A sole arena member is accepted by default before its slop
            // decision. A competing tap keeps drag admission undecided until
            // movement distinguishes the configured threshold.
            let detector = if family == "tap" {
                detector
            } else {
                let taps = Rc::clone(&competing_taps);
                detector.on_tap(move |_| taps.set(taps.get() + 1))
            }
            .child(ColoredBox::new(Color::rgb(10, 20, 30)));
            let settings = if configured {
                GestureSettings::default()
                    .try_with_touch_slop(60.0)
                    .expect("valid touch slop")
                    .try_with_pan_slop(10.0)
                    .expect("valid pan slop")
                    .try_with_pan_slop_horizontal(10.0)
                    .expect("valid horizontal slop")
            } else {
                GestureSettings::default()
            };
            let mut t = mount(
                ConfiguredGesture { settings, detector },
                Size::new(150.0, 100.0),
            );
            let end_x = if family == "tap" { 70.0 } else { 52.0 };
            finger().press(&mut t, LogicalPoint::new(40.0, 40.0));
            finger().move_to(&mut t, LogicalPoint::new(end_x, 40.0));
            finger().release(&mut t);
            assert_eq!(
                callbacks.get(),
                usize::from(configured),
                "{family}, configured={configured}"
            );
            if family != "tap" {
                assert_eq!(
                    competing_taps.get(),
                    usize::from(!configured),
                    "the competing tap wins only below the drag threshold"
                );
            }
            if family != "tap" {
                t.expect_finding(AuditRule::NoAlternative, BARE);
            }
            t.finish();
        }
    }
}

#[test]
pub(crate) fn scoped_settings_control_gesture_deadlines() {
    use std::{cell::Cell, rc::Rc, time::Duration};

    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
    use flui_interaction::gesture::GestureSettings;

    for family in ["long press", "double tap"] {
        for configured in [false, true] {
            let callbacks = Rc::new(Cell::new(0));
            let observed = Rc::clone(&callbacks);
            let detector = if family == "long press" {
                GestureDetector::new().on_long_press(move |_| observed.set(observed.get() + 1))
            } else {
                GestureDetector::new().on_double_tap(move |_| observed.set(observed.get() + 1))
            }
            .child(ColoredBox::new(Color::rgb(10, 20, 30)));
            let settings = if configured {
                GestureSettings::default()
                    .with_long_press_timeout(Duration::from_millis(100))
                    .with_double_tap_timeout(Duration::from_millis(100))
            } else {
                GestureSettings::default()
            };
            let mut t = in_window(ConfiguredGesture { settings, detector }, 100, 100);
            let contacts = flui_testing::widgets::PointerContacts::new();
            let position = Offset::new(40.0, 40.0);
            let first = contacts.begin();
            t.platform().pointer(
                make_down_event_for_id(first, position, PointerKind::Touch).expect("finite Down"),
            );
            if family == "double tap" {
                t.platform().pointer(
                    make_up_event_for_id(first, position, PointerKind::Touch).expect("finite Up"),
                );
            }
            t.pump_for(Duration::from_millis(200));
            if family == "double tap" {
                let second = contacts.begin();
                t.platform().pointer(
                    make_down_event_for_id(second, position, PointerKind::Touch)
                        .expect("finite Down"),
                );
                t.platform().pointer(
                    make_up_event_for_id(second, position, PointerKind::Touch).expect("finite Up"),
                );
            }
            let expected = if family == "long press" {
                configured
            } else {
                !configured
            };
            assert_eq!(
                callbacks.get(),
                usize::from(expected),
                "{family}, configured={configured}"
            );
            if family == "double tap" {
                t.expect_finding(AuditRule::NoAlternative, BARE);
            }
            t.finish();
        }
    }
}

#[test]
pub(crate) fn clearing_pan_callbacks_mid_drag_still_finishes_the_drag() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_view::SignalWriteExt;
    use std::{cell::Cell, rc::Rc};

    let enabled = Rc::new(Cell::new(true));
    let starts = Rc::new(Cell::new(0));
    let updates = Rc::new(Cell::new(0));
    let ends = Rc::new(Cell::new(0));
    let (gate, started, updated, ended) = (
        Rc::clone(&enabled),
        Rc::clone(&starts),
        Rc::clone(&updates),
        Rc::clone(&ends),
    );
    let signal = Rc::new(Cell::new(None));
    let remembered = Rc::clone(&signal);
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        remembered.set(Some(count));
        let detector = GestureDetector::new();
        let detector = if gate.get() {
            let (started, updated, ended) =
                (Rc::clone(&started), Rc::clone(&updated), Rc::clone(&ended));
            detector.drag(
                DragSlot::pan()
                    .on_start(move |_, _| started.set(started.get() + 1))
                    .on_update(move |_, _| updated.set(updated.get() + 1))
                    .on_end(move |_, _| ended.set(ended.get() + 1)),
            )
        } else {
            detector
        };
        detector.child(ColoredBox::new(Color::rgb(10, 20, 30)))
    });
    let mut t = in_window(probe.view(), 100, 100);
    let contacts = flui_testing::widgets::PointerContacts::new();
    let pointer = contacts.begin();
    t.platform().pointer(
        make_down_event_for_id(pointer, Offset::new(50.0, 10.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    t.platform().pointer(
        make_move_event_for_id(pointer, Offset::new(50.0, 50.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    assert_eq!(starts.get(), 1);
    enabled.set(false);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
        .expect("write");
    t.pump();
    t.platform().pointer(
        make_up_event_for_id(pointer, Offset::new(50.0, 50.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    assert_eq!(ends.get(), 0, "removed callbacks are not invoked");
    enabled.set(true);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 2))
        .expect("write");
    t.pump();
    let before = updates.get();
    // Deliberately replay a stale sample for the released identity through the
    // public host boundary; the convenience Move helper requires a live Down.
    t.platform().pointer(
        make_move_event_for_id(pointer, Offset::new(50.0, 60.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    assert_eq!(
        updates.get(),
        before,
        "the released contact cannot resume when callbacks return"
    );
    let fresh = contacts.begin();
    t.platform().pointer(
        make_down_event_for_id(fresh, Offset::new(50.0, 10.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    t.platform().pointer(
        make_move_event_for_id(fresh, Offset::new(50.0, 50.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    t.platform().pointer(
        make_up_event_for_id(fresh, Offset::new(50.0, 50.0), PointerKind::Mouse)
            .expect("finite pointer fixture"),
    );
    assert_eq!(starts.get(), 2);
    assert_eq!(ends.get(), 1);
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn mounted_drag_policy_replaces_targets_before_cancellation_and_recovers() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::gesture::{DragPointerStrategy, GestureEndReason};
    use flui_view::SignalWriteExt;
    use std::{cell::Cell, rc::Rc};

    for cancel_panics in [false, true] {
        let policy = Rc::new(Cell::new(DragPointerStrategy::PrimaryOnly));
        let starts = Rc::new(Cell::new(0));
        let cancelled = Rc::new(Cell::new(0));
        let completed = Rc::new(Cell::new(0));
        let updates = Rc::new(std::cell::RefCell::new(Vec::new()));
        let signal = Rc::new(Cell::new(None));
        let (configured_policy, start_count, cancel_count, end_count, update_log, remembered) = (
            policy.clone(),
            starts.clone(),
            cancelled.clone(),
            completed.clone(),
            updates.clone(),
            signal.clone(),
        );
        let fail_once = Rc::new(Cell::new(cancel_panics));
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            remembered.set(Some(count));
            let (started, cancelled, ended, updated, fail) = (
                start_count.clone(),
                cancel_count.clone(),
                end_count.clone(),
                update_log.clone(),
                fail_once.clone(),
            );
            GestureDetector::new()
                .drag(
                    DragSlot::pan()
                        .pointer_strategy(configured_policy.get())
                        .on_start(move |_, _| started.set(started.get() + 1))
                        .on_update(move |_, details| updated.borrow_mut().push(details.delta.dy))
                        .on_end(move |_, details| match details.reason {
                            GestureEndReason::Completed => ended.set(ended.get() + 1),
                            GestureEndReason::Cancelled => {
                                cancelled.set(cancelled.get() + 1);
                                assert!(!fail.replace(false), "drag policy cancellation");
                            }
                        }),
                )
                .child(ColoredBox::new(Color::rgb(10, 20, 30)))
        });
        let mut t = in_window(probe.view(), 100, 100);
        let send = |t: &mut Tester, id: u64, y, phase| {
            let pointer = flui_interaction::ids::PointerId::try_from(id).expect("nonzero touch");
            let position = Offset::new(50.0, y);
            let event = match phase {
                0 => make_down_event_for_id(pointer, position, PointerKind::Touch),
                1 => make_move_event_for_id(pointer, position, PointerKind::Touch),
                2 => make_up_event_for_id(pointer, position, PointerKind::Touch),
                _ => unreachable!("scripted phase"),
            }
            .expect("finite touch fixture");
            t.platform().pointer(event);
        };
        send(&mut t, 2, 10.0, 0);
        send(&mut t, 2, 50.0, 1);
        assert_eq!(starts.get(), 1);
        policy.set(DragPointerStrategy::ContinueWithRemaining);
        probe
            .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
            .expect("write policy rebuild");
        // Lifecycle update failures are recovered by substituting the failed
        // child, so this frame completes. Observe the host's contained report
        // rather than expecting a dropped-frame panic from the pump.
        let ((), log) = flui_testing::log_capture::capture(|| t.pump());
        let reports: Vec<_> = log
            .records()
            .iter()
            .filter(|record| {
                record.message == "lifecycle panic contained; frame continued for this presentation"
            })
            .collect();
        if cancel_panics {
            assert_eq!(
                reports.len(),
                1,
                "outgoing cancellation is reported exactly once: {log}"
            );
            assert_eq!(
                reports[0].field("panic_message"),
                Some("drag policy cancellation"),
                "the original cancellation failure remains authoritative: {log}"
            );
            assert_eq!(reports[0].field("hook"), Some("Update"));
            assert_eq!(reports[0].field("internal_invariant"), Some("false"));
            assert_eq!(
                mounted_views::<flui_widgets::RawGestureDetector>(&mut t),
                0,
                "the failed lifecycle actor, the raw detector owning the recognizers, is substituted"
            );
        } else {
            assert!(
                reports.is_empty(),
                "healthy policy replacement is not a lifecycle failure: {log}"
            );
            assert_eq!(mounted_views::<flui_widgets::RawGestureDetector>(&mut t), 1);
        }
        assert_eq!(cancelled.get(), 1, "old accepted drag is cancelled once");
        send(&mut t, 2, 50.0, 2);
        assert_eq!(
            completed.get(),
            0,
            "stale release cannot complete a replacement"
        );

        if cancel_panics {
            // The tree's recovery replaces the failed actor. Rebuild the live
            // parent to mount the configured healthy actor before fresh input.
            probe
                .write(|ctx| signal.get().expect("mounted probe").set(ctx, 2))
                .expect("rebuild after contained cancellation");
            t.pump();
            assert_eq!(mounted_views::<flui_widgets::RawGestureDetector>(&mut t), 1);
        }

        send(&mut t, 2, 10.0, 0);
        send(&mut t, 2, 50.0, 1);
        send(&mut t, 3, 20.0, 0);
        send(&mut t, 3, 30.0, 1);
        send(&mut t, 2, 50.0, 2);
        assert_eq!(
            completed.get(),
            0,
            "mounted listener must route to the new continuation mode"
        );
        send(&mut t, 3, 40.0, 1);
        assert_eq!(
            updates.borrow().last(),
            Some(&10.0),
            "replacement survives old cancellation failure and rebases handoff"
        );
        send(&mut t, 3, 40.0, 2);
        assert_eq!((starts.get(), cancelled.get(), completed.get()), (2, 1, 1));
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

#[test]
pub(crate) fn authored_settings_replace_active_owners_and_preserve_equal_profiles() {
    crate::common::cases::run_cases(
        "authored drag owner replacement",
        &[
            ("pan", || authored_drag_owner_replacement(false)),
            ("horizontal drag", || authored_drag_owner_replacement(true)),
        ],
    );
}

fn authored_drag_owner_replacement(horizontal: bool) {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::gesture::{GestureEndReason, GestureSettings};
    use flui_view::SignalWriteExt;
    use std::{cell::Cell, rc::Rc};

    for (changes, cancellation_panics) in [(false, false), (true, false), (true, true)] {
        let threshold = Rc::new(Cell::new(20.0));
        let starts = Rc::new(Cell::new(0));
        let cancelled = Rc::new(Cell::new(0));
        let completed = Rc::new(Cell::new(0));
        let fail_once = Rc::new(Cell::new(cancellation_panics));
        let signal = Rc::new(Cell::new(None));
        let (profile, started, cancels, ends, fail, remembered) = (
            threshold.clone(),
            starts.clone(),
            cancelled.clone(),
            completed.clone(),
            fail_once,
            signal.clone(),
        );
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            remembered.set(Some(count));
            let (started, cancels, ends, fail) =
                (started.clone(), cancels.clone(), ends.clone(), fail.clone());
            let on_start =
                move |_: &mut flui_view::EventContext<'_>,
                      _: flui_interaction::gesture::DragStartDetails| {
                    started.set(started.get() + 1);
                };
            let on_end =
                move |_: &mut flui_view::EventContext<'_>,
                      details: flui_interaction::gesture::DragEndDetails| {
                    match details.reason {
                        GestureEndReason::Completed => ends.set(ends.get() + 1),
                        GestureEndReason::Cancelled => {
                            cancels.set(cancels.get() + 1);
                            assert!(!fail.replace(false), "authored settings cancellation");
                        }
                    }
                };
            let slot = if horizontal {
                DragSlot::horizontal()
            } else {
                DragSlot::pan()
            };
            let detector = GestureDetector::new().drag(slot.on_start(on_start).on_end(on_end));
            ConfiguredGesture {
                settings: GestureSettings::default()
                    .try_with_touch_slop(90.0)
                    .expect("tap remains a contender below the drag threshold")
                    .try_with_pan_slop(profile.get())
                    .expect("finite authored threshold")
                    .try_with_pan_slop_horizontal(profile.get())
                    .expect("finite authored axis threshold"),
                detector: detector
                    .on_tap(|_| {})
                    .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            }
        });
        let mut t = in_window(probe.view(), 100, 100);
        let send = |t: &mut Tester, id: u64, y, phase| {
            let pointer = flui_interaction::ids::PointerId::try_from(id).expect("nonzero touch");
            let position = if horizontal {
                Offset::new(y, 50.0)
            } else {
                Offset::new(50.0, y)
            };
            let event = match phase {
                0 => make_down_event_for_id(pointer, position, PointerKind::Touch),
                1 => make_move_event_for_id(pointer, position, PointerKind::Touch),
                2 => make_up_event_for_id(pointer, position, PointerKind::Touch),
                _ => unreachable!("scripted phase"),
            }
            .expect("finite touch fixture");
            t.platform().pointer(event);
        };
        send(&mut t, 2, 10.0, 0);
        send(&mut t, 2, 50.0, 1);
        assert_eq!(starts.get(), 1, "initial owner accepts the pan");
        if changes {
            threshold.set(60.0);
        }
        probe
            .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
            .expect("rebuild authored scope");
        let ((), log) = flui_testing::log_capture::capture(|| t.pump());
        assert_eq!(
            cancelled.get(),
            usize::from(changes),
            "only a changed authored profile cancels the accepted owner"
        );
        let reports: Vec<_> = log
            .records()
            .iter()
            .filter(|record| {
                record.message == "lifecycle panic contained; frame continued for this presentation"
            })
            .collect();
        assert_eq!(reports.len(), usize::from(cancellation_panics), "{log}");
        if cancellation_panics {
            assert_eq!(
                reports[0].field("panic_message"),
                Some("authored settings cancellation")
            );
            assert_eq!(
                mounted_views::<flui_widgets::RawGestureDetector>(&mut t),
                0,
                "the failed lifecycle actor, the raw detector owning the recognizers, is substituted"
            );
        }
        send(&mut t, 2, 50.0, 2);
        assert_eq!(
            completed.get(),
            usize::from(!changes),
            "a stale terminal cannot complete a replacement"
        );
        if cancellation_panics {
            probe
                .write(|ctx| signal.get().expect("mounted probe").set(ctx, 2))
                .expect("remount after containment");
            t.pump();
        }
        send(&mut t, 3, 10.0, 0);
        send(&mut t, 3, 50.0, 1);
        assert_eq!(
            starts.get(),
            if changes { 1 } else { 2 },
            "fresh input obeys the replacement threshold"
        );
        send(&mut t, 3, 90.0, 1);
        assert_eq!(starts.get(), 2);
        send(&mut t, 3, 90.0, 2);
        assert_eq!(completed.get(), if changes { 1 } else { 2 });
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

#[test]
pub(crate) fn authored_settings_retire_tap_candidates_and_deadlines() {
    crate::common::cases::run_cases(
        "authored contact owner replacement",
        &[
            ("tap", || authored_contact_owner_replacement("tap")),
            ("long press", || {
                authored_contact_owner_replacement("long press");
            }),
            ("double tap", || {
                authored_contact_owner_replacement("double tap");
            }),
        ],
    );
}

fn authored_contact_owner_replacement(family: &'static str) {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
    use flui_interaction::gesture::GestureSettings;
    use flui_view::SignalWriteExt;
    use std::{cell::Cell, rc::Rc, time::Duration};

    let changed = Rc::new(Cell::new(false));
    let calls = Rc::new(Cell::new(0));
    let signal = Rc::new(Cell::new(None));
    let (profile, invoked, remembered) = (changed.clone(), calls.clone(), signal.clone());
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        remembered.set(Some(count));
        let invoked = invoked.clone();
        let detector = match family {
            "tap" => GestureDetector::new().on_tap(move |_| invoked.set(invoked.get() + 1)),
            "long press" => {
                GestureDetector::new().on_long_press(move |_| invoked.set(invoked.get() + 1))
            }
            _ => GestureDetector::new().on_double_tap(move |_| invoked.set(invoked.get() + 1)),
        }
        .child(ColoredBox::new(Color::RED));
        let timeout = Duration::from_millis(if profile.get() { 400 } else { 100 });
        ConfiguredGesture {
            settings: GestureSettings::default()
                .with_long_press_timeout(timeout)
                .with_double_tap_timeout(timeout),
            detector,
        }
    });
    let mut t = in_window(probe.view(), 100, 100);
    let send = |t: &mut Tester, id: u64, down| {
        let pointer = flui_interaction::ids::PointerId::try_from(id).expect("nonzero touch");
        let position = Offset::new(50.0, 50.0);
        let event = if down {
            make_down_event_for_id(pointer, position, PointerKind::Touch)
        } else {
            make_up_event_for_id(pointer, position, PointerKind::Touch)
        }
        .expect("finite touch fixture");
        t.platform().pointer(event);
    };
    send(&mut t, 1, true);
    if family == "double tap" {
        send(&mut t, 1, false);
    }
    changed.set(true);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
        .expect("replace authored contact profile");
    t.pump();
    if family == "long press" {
        t.pump_for(Duration::from_millis(200));
    } else if family == "double tap" {
        t.pump_for(Duration::from_millis(50));
    }
    if family != "double tap" {
        send(&mut t, 1, false);
    }
    assert_eq!(
        calls.get(),
        0,
        "outgoing contact or candidate is retired: {family}"
    );
    send(&mut t, 2, true);
    if family == "long press" {
        t.pump_for(Duration::from_millis(200));
        assert_eq!(calls.get(), 0, "fresh hold uses the replacement timeout");
        t.pump_for(Duration::from_millis(250));
    }
    send(&mut t, 2, false);
    if family == "double tap" {
        assert_eq!(
            calls.get(),
            0,
            "the retired first tap cannot complete a double tap"
        );
        t.pump_for(Duration::from_millis(50));
        send(&mut t, 3, true);
        send(&mut t, 3, false);
    }
    assert_eq!(
        calls.get(),
        1,
        "fresh owner delivers its callback: {family}"
    );
    // A long press is a menu too, which a reader opens.
    if family == "double tap" {
        t.expect_finding(AuditRule::NoAlternative, BARE);
    }
    t.finish();
}

#[test]
pub(crate) fn authored_settings_retire_native_scale_session_before_fresh_admission() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::GestureSettings;
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };
    use flui_view::SignalWriteExt;
    use std::{cell::Cell, rc::Rc, time::Duration};

    let changed = Rc::new(Cell::new(false));
    let starts = Rc::new(Cell::new(0));
    let cancelled = Rc::new(Cell::new(0));
    let completed = Rc::new(Cell::new(0));
    let signal = Rc::new(Cell::new(None));
    let (profile, started, cancels, ends, remembered) = (
        changed.clone(),
        starts.clone(),
        cancelled.clone(),
        completed.clone(),
        signal.clone(),
    );
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        remembered.set(Some(count));
        let (started, cancels, ends) = (started.clone(), cancels.clone(), ends.clone());
        ConfiguredGesture {
            settings: GestureSettings::default().with_long_press_timeout(Duration::from_millis(
                if profile.get() { 400 } else { 100 },
            )),
            detector: GestureDetector::new()
                .transform(
                    TransformSlot::new()
                        .on_start(move |_, _| started.set(started.get() + 1))
                        .on_cancel(move |_| cancels.set(cancels.get() + 1))
                        .on_end(move |_, _| ends.set(ends.get() + 1)),
                )
                .child(ColoredBox::new(Color::RED)),
        }
    });
    let mut t = in_window(probe.view(), 100, 100);
    let send = |t: &mut Tester, phase| {
        t.platform()
            .pointer(PointerEvent::PanZoom(PanZoomEvent::new(
                PointerSource::new(
                    PointerId::try_from(1_u64).expect("nonzero pointer"),
                    PointerKind::Mouse,
                ),
                EventTime::from_nanos(1),
                PointerPosition::try_new(Point::new(50.0, 50.0)).expect("finite position"),
                phase,
            )));
    };
    let update =
        || PanZoomPhase::Update(PanZoomTransform::try_new(1.5, 0.0).expect("finite scale"));
    send(&mut t, PanZoomPhase::Start);
    send(&mut t, update());
    assert_eq!(starts.get(), 1);
    changed.set(true);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
        .expect("replace authored scale owner");
    t.pump();
    assert_eq!(
        cancelled.get(),
        1,
        "active native scale is retired exactly once"
    );
    send(&mut t, PanZoomPhase::End);
    assert_eq!(
        completed.get(),
        0,
        "stale native terminal cannot complete a replacement"
    );
    send(&mut t, PanZoomPhase::Start);
    send(&mut t, update());
    send(&mut t, PanZoomPhase::End);
    assert_eq!((starts.get(), cancelled.get(), completed.get()), (2, 1, 1));
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn mounted_native_begin_retains_estimator_before_first_claim() {
    use std::{cell::Cell, rc::Rc};

    use crate::gesture_settings::SettingsScope;
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{GestureSettings, GestureSettingsSource, VelocityEstimator};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };

    let profile = |estimator| GestureSettings::default().with_velocity_estimator(estimator);
    let source = GestureSettingsSource::new(profile(VelocityEstimator::LeastSquares));
    let starts = Rc::new(Cell::new(0));
    let velocity = Rc::new(Cell::new(None));
    let (started, terminal) = (starts.clone(), velocity.clone());
    let mut t = in_window(
        SettingsScope::new(
            source.provider(),
            GestureDetector::new()
                .transform(
                    TransformSlot::new()
                        .on_start(move |_, _| started.set(started.get() + 1))
                        .on_end(move |_, details| terminal.set(Some(details.velocity))),
                )
                .child(ColoredBox::new(Color::RED)),
        ),
        100,
        100,
    );
    for (session, expected) in [(1_u64, 5.0), (2, 15.899_257_985_831_98)] {
        let send = |t: &mut Tester, millis, phase| {
            t.platform()
                .pointer(PointerEvent::PanZoom(PanZoomEvent::new(
                    PointerSource::new(
                        PointerId::try_from(session).expect("nonzero pointer"),
                        PointerKind::Mouse,
                    ),
                    EventTime::from_nanos((session * 100 + millis) * 1_000_000),
                    PointerPosition::try_new(Point::new(50.0, 50.0)).expect("finite position"),
                    phase,
                )));
        };
        send(&mut t, 0, PanZoomPhase::Start);
        assert_eq!(
            starts.get(),
            session as usize - 1,
            "Begin stages policy without claiming or callbacks"
        );
        if session == 1 {
            source.replace(profile(VelocityEstimator::Impulse));
        }
        for (millis, scale) in [(10, 1.3), (20, 1.5), (30, 1.6)] {
            send(
                &mut t,
                millis,
                PanZoomPhase::Update(PanZoomTransform::try_new(scale, 0.0).expect("finite scale")),
            );
        }
        assert_eq!(
            starts.get(),
            session as usize,
            "first real update claims exactly once"
        );
        send(&mut t, 30, PanZoomPhase::End);
        let actual = velocity.get().expect("claimed native session completes");
        assert!(
            (actual - expected).abs() < 1e-6,
            "session{session} estimator admitted at Begin: actual{actual}, expected{expected}"
        );
    }
    for (session, terminal_phase) in [(3_u64, PanZoomPhase::End), (4, PanZoomPhase::Cancelled)] {
        source.replace(profile(VelocityEstimator::LeastSquares));
        velocity.set(None);
        let send = |t: &mut Tester, millis, phase| {
            t.platform()
                .pointer(PointerEvent::PanZoom(PanZoomEvent::new(
                    PointerSource::new(
                        PointerId::try_from(session).expect("nonzero pointer"),
                        PointerKind::Mouse,
                    ),
                    EventTime::from_nanos((session * 100 + millis) * 1_000_000),
                    PointerPosition::try_new(Point::new(50.0, 50.0)).expect("finite position"),
                    phase,
                )));
        };
        send(&mut t, 0, PanZoomPhase::Start);
        source.replace(profile(VelocityEstimator::Impulse));
        send(&mut t, 10, PanZoomPhase::Update(PanZoomTransform::IDENTITY));
        assert_eq!(
            starts.get(),
            session as usize - 1,
            "identity update leaves Begin unclaimed"
        );
        send(&mut t, 20, terminal_phase);
        assert!(
            velocity.get().is_none(),
            "unclaimed terminal has no completion callback"
        );
        send(
            &mut t,
            30,
            PanZoomPhase::Update(PanZoomTransform::try_new(1.3, 0.0).expect("finite scale")),
        );
        assert_eq!(
            starts.get(),
            session as usize,
            "independent update starts after dormant retirement"
        );
        assert!(
            velocity.get().is_some(),
            "independent update completes after unclaimed terminal clears the staged Begin"
        );
    }
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn mounted_native_begin_refused_by_touch_cannot_claim_after_touch_terminal() {
    use std::{cell::Cell, rc::Rc};

    use flui_foundation::geometry::{Offset, Point};
    use flui_interaction::events::{make_down_event_for_id, make_up_event_for_id};
    use flui_platform::{
        EventTime,
        input::pointer::{
            PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
            PointerPosition, PointerSource,
        },
    };

    let starts = Rc::new(Cell::new(0));
    let ends = Rc::new(Cell::new(0));
    let (started, completed) = (starts.clone(), ends.clone());
    let mut t = in_window(
        GestureDetector::new()
            .on_tap(|_| {})
            .transform(
                TransformSlot::new()
                    .on_start(move |_, _| started.set(started.get() + 1))
                    .on_end(move |_, _| completed.set(completed.get() + 1)),
            )
            .child(ColoredBox::new(Color::RED)),
        100,
        100,
    );
    let touch = PointerId::try_from(100_u64).expect("nonzero touch");
    let native = PointerSource::new(
        PointerId::try_from(200_u64).expect("nonzero native source"),
        PointerKind::Mouse,
    );
    let send = |t: &mut Tester, millis: u64, phase| {
        t.platform()
            .pointer(PointerEvent::PanZoom(PanZoomEvent::new(
                native,
                EventTime::from_nanos(millis * 1_000_000),
                PointerPosition::try_new(Point::new(50.0, 50.0)).expect("finite position"),
                phase,
            )));
    };
    let update =
        || PanZoomPhase::Update(PanZoomTransform::try_new(1.3, 0.0).expect("finite scale"));
    t.platform().pointer(
        make_down_event_for_id(touch, Offset::new(50.0, 50.0), PointerKind::Touch)
            .expect("finite touch"),
    );
    send(&mut t, 0, PanZoomPhase::Start);
    assert_eq!(
        (starts.get(), ends.get()),
        (0, 0),
        "busy Begin cannot start native callbacks"
    );
    t.platform().pointer(
        make_up_event_for_id(touch, Offset::new(50.0, 50.0), PointerKind::Touch)
            .expect("finite touch"),
    );
    send(&mut t, 10, update());
    assert_eq!(
        (starts.get(), ends.get()),
        (0, 0),
        "refused Begin cannot become a delayed native session after touch terminal"
    );
    send(&mut t, 20, PanZoomPhase::End);
    send(&mut t, 30, update());
    assert_eq!(
        (starts.get(), ends.get()),
        (1, 1),
        "Update without Begin remains an independent completed step"
    );
    send(&mut t, 40, PanZoomPhase::Start);
    send(&mut t, 50, update());
    assert_eq!(
        (starts.get(), ends.get()),
        (2, 1),
        "a healthy new Begin admits a retained native session"
    );
    send(&mut t, 60, PanZoomPhase::End);
    assert_eq!((starts.get(), ends.get()), (2, 2));
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn unmount_mid_drag_cancels_once_and_hands_the_arena_to_the_rival() {
    use crate::common::{ProbeSignals, SignalProbe};
    use flui_view::{IntoView, SignalWriteExt, ViewExt};
    use std::{cell::Cell, rc::Rc};

    let mounted = Rc::new(Cell::new(true));
    let cancelled = Rc::new(Cell::new(0));
    let rival_starts = Rc::new(Cell::new(0));
    let rival_ends = Rc::new(Cell::new(0));
    let signal = Rc::new(Cell::new(None));
    let (gate, cancels, remembered) = (
        Rc::clone(&mounted),
        Rc::clone(&cancelled),
        Rc::clone(&signal),
    );
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        remembered.set(Some(count));
        let child = ColoredBox::new(Color::rgb(10, 20, 30));
        if gate.get() {
            let cancels = Rc::clone(&cancels);
            GestureDetector::new()
                .drag(
                    DragSlot::horizontal()
                        .on_start(|_, _| -> () { panic!("the retired contender must not start") })
                        .on_cancel(move |_| cancels.set(cancels.get() + 1)),
                )
                .child(child)
                .into_view()
                .boxed()
        } else {
            child.into_view().boxed()
        }
    });
    let (started, ended) = (Rc::clone(&rival_starts), Rc::clone(&rival_ends));
    let mut t = mount(
        GestureDetector::new()
            .drag(
                DragSlot::pan()
                    .on_start(move |_, _| started.set(started.get() + 1))
                    .on_end(move |_, _| ended.set(ended.get() + 1)),
            )
            .child(probe.view()),
        Size::new(100.0, 100.0),
    );
    finger().press(&mut t, LogicalPoint::new(10.0, 50.0));
    mounted.set(false);
    probe
        .write(|ctx| signal.get().expect("mounted probe").set(ctx, 1))
        .expect("write");
    t.pump();
    assert_eq!(
        cancelled.get(),
        1,
        "unmount explicitly cancels the admitted contender"
    );
    finger().move_to(&mut t, LogicalPoint::new(60.0, 50.0));
    finger().release(&mut t);
    assert_eq!(
        rival_starts.get(),
        1,
        "the remaining live recognizer wins the contact"
    );
    assert_eq!(rival_ends.get(), 1);
    assert_eq!(
        cancelled.get(),
        1,
        "the cached terminal route cannot cancel the retired owner twice"
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

#[test]
pub(crate) fn gesture_detector_fires_on_tap_for_a_down_up_on_the_child() {
    let taps = Arc::new(AtomicUsize::new(0));
    let in_cb = Arc::clone(&taps);

    let mut t = mount(
        GestureDetector::new()
            .on_tap(move |_ctx| {
                in_cb.fetch_add(1, Ordering::SeqCst);
            })
            // A hit-testable child so the DeferToChild Listener registers.
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Size::new(100.0, 100.0),
    );

    assert_eq!(taps.load(Ordering::SeqCst), 0, "no tap before any pointer");

    // A tap = down then up at the same place.
    finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
    finger().release(&mut t);

    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "a down+up on the child fires on_tap exactly once",
    );
    t.finish();
}

/// A child that counts how often its state is created.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct CountsMounts(Arc<AtomicUsize>);

struct CountsMountsState;

impl flui_view::StatefulView for CountsMounts {
    type State = CountsMountsState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.0.fetch_add(1, Ordering::SeqCst);
        CountsMountsState
    }
}

impl flui_view::ViewState<CountsMounts> for CountsMountsState {
    fn build(&self, _: &CountsMounts, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        ColoredBox::new(Color::rgb(10, 20, 30))
    }
}

/// Setting and clearing `on_tap` (a button being enabled and disabled)
/// updates the detector in place: the child keeps its state, and a tap
/// reaches the handler once one is set again.
#[test]
pub(crate) fn toggling_on_tap_keeps_the_child_state() {
    let mounts = Arc::new(AtomicUsize::new(0));
    let taps = Arc::new(AtomicUsize::new(0));
    let detector = |tappable: bool| {
        let mut detector = GestureDetector::new().child(CountsMounts(Arc::clone(&mounts)));
        if tappable {
            let taps = Arc::clone(&taps);
            detector = detector.on_tap(move |_ctx| {
                taps.fetch_add(1, Ordering::SeqCst);
            });
        }
        detector
    };
    let mut t = mount(detector(true), Size::new(100.0, 100.0));
    for tappable in [false, true, false, true] {
        t.replace_root(Constrain::tight(Size::new(100.0, 100.0)).child(detector(tappable)));
    }
    assert_eq!(
        mounts.load(Ordering::SeqCst),
        1,
        "the child keeps its state through every toggle"
    );
    finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
    finger().release(&mut t);
    assert_eq!(taps.load(Ordering::SeqCst), 1);
    t.finish();
}

/// The gesture arena's rule is that the first member to accept, or the last
/// member not to reject, wins. A drag past the slop makes the tap recognizer
/// reject itself, leaving the pan recognizer as the last remaining (and thus
/// winning) member.
#[test]
pub(crate) fn gesture_detector_recognizes_a_pan_and_suppresses_the_tap() {
    let taps = Arc::new(AtomicUsize::new(0));
    let starts = Arc::new(AtomicUsize::new(0));
    let updates = Arc::new(AtomicUsize::new(0));
    let ends = Arc::new(AtomicUsize::new(0));
    let (tap_cb, start_cb, update_cb, end_cb) = (
        Arc::clone(&taps),
        Arc::clone(&starts),
        Arc::clone(&updates),
        Arc::clone(&ends),
    );

    // The detector wants BOTH a tap and a pan; the arena must hand a real drag
    // to the pan recognizer and cancel the tap.
    let mut t = mount(
        GestureDetector::new()
            .on_tap(move |_ctx| {
                tap_cb.fetch_add(1, Ordering::SeqCst);
            })
            .drag(
                DragSlot::pan()
                    .on_start(move |_ctx, _details| {
                        start_cb.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_update(move |_ctx, _details| {
                        update_cb.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_end(move |_ctx, _details| {
                        end_cb.fetch_add(1, Ordering::SeqCst);
                    }),
            )
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Size::new(100.0, 100.0),
    );

    // Down, then a move well past the pan slop (60px > 18px) that crosses into a
    // drag, a second move, then up. Every position stays inside the 100×100
    // child so the headless harness (which re-hit-tests each event — no pointer
    // capture) keeps routing to the detector.
    finger().press(&mut t, LogicalPoint::new(50.0, 20.0));
    finger().move_to(&mut t, LogicalPoint::new(50.0, 80.0));
    finger().move_to(&mut t, LogicalPoint::new(50.0, 90.0));
    finger().release(&mut t);

    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "the drag started exactly once"
    );
    assert!(
        updates.load(Ordering::SeqCst) >= 1,
        "the drag reported at least one update as the pointer moved",
    );
    assert_eq!(
        ends.load(Ordering::SeqCst),
        1,
        "the drag ended exactly once on up"
    );
    assert_eq!(
        taps.load(Ordering::SeqCst),
        0,
        "a drag past the slop cancels the competing tap — they are mutually exclusive",
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// Once a drag has won its arena, `PointerCancel` takes the accepted branch
/// and fires `onEnd`, not `onCancel`. The terminal event must still leave the recognizer reusable.
#[test]
pub(crate) fn horizontal_drag_pointer_cancel_after_acceptance_ends_and_does_not_wedge_the_detector()
{
    let reasons = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = std::rc::Rc::clone(&reasons);
    let cancels = Arc::new(AtomicUsize::new(0));
    let ends = Arc::new(AtomicUsize::new(0));
    let starts = Arc::new(AtomicUsize::new(0));
    let (cancel_cb, end_cb, start_cb) =
        (Arc::clone(&cancels), Arc::clone(&ends), Arc::clone(&starts));

    let mut t = mount(
        GestureDetector::new()
            .drag(
                DragSlot::horizontal()
                    .on_start(move |_ctx, _details| {
                        start_cb.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_cancel(move |_ctx| {
                        cancel_cb.fetch_add(1, Ordering::SeqCst);
                    })
                    .on_end(move |_ctx, details| {
                        recorded.borrow_mut().push(details.reason);
                        end_cb.fetch_add(1, Ordering::SeqCst);
                    }),
            )
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Size::new(200.0, 200.0),
    );

    finger().press(&mut t, LogicalPoint::new(20.0, 100.0));
    finger().move_to(&mut t, LogicalPoint::new(80.0, 100.0));
    assert_eq!(starts.load(Ordering::SeqCst), 1, "the drag started");

    finger().cancel(&mut t);
    assert_eq!(
        ends.load(Ordering::SeqCst),
        1,
        "a PointerCancel after arena acceptance ends the active drag"
    );
    assert_eq!(
        cancels.load(Ordering::SeqCst),
        0,
        "the drag slot's on_cancel is reserved for a sequence rejected before acceptance"
    );

    // A fresh contact afterward still completes normally.
    finger().press(&mut t, LogicalPoint::new(20.0, 100.0));
    finger().move_to(&mut t, LogicalPoint::new(80.0, 100.0));
    finger().release(&mut t);
    assert_eq!(
        starts.load(Ordering::SeqCst),
        2,
        "a drag after a cancel still starts (the cancel did not wedge the recognizer)",
    );
    assert_eq!(ends.load(Ordering::SeqCst), 2);
    assert_eq!(
        *reasons.borrow(),
        [
            flui_interaction::gesture::GestureEndReason::Cancelled,
            flui_interaction::gesture::GestureEndReason::Completed
        ]
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

// ============================================================================
// Event context (ADR-0086): every callback receives `&mut EventContext<'_>` and
// writes a signal through it; the write rebuilds the signal's reader.
// ============================================================================

pub(crate) mod event_context {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::common::{ProbeSignals, SignalProbe, in_window};

    use super::BARE;
    use flui_painting::styling::Color;
    use flui_protocol::audit::AuditRule;
    use flui_protocol::geometry::LogicalPoint;
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    use flui_testing::scenario::Tester;
    use flui_testing::scenario::gesture::tap_at;
    use flui_view::prelude::*;
    use flui_widgets::{ColoredBox, GestureDetector, Semantics, Text};

    fn target() -> ColoredBox {
        ColoredBox::new(Color::rgb(10, 20, 30))
    }

    /// A tap at the centre of a 100x100 detector.
    fn tap(t: &mut Tester) {
        t.perform(&tap_at(LogicalPoint::new(50.0, 50.0)));
    }

    #[test]
    pub(crate) fn a_tap_writes_a_signal_and_rebuilds_its_reader() {
        let probe = SignalProbe::new(|ProbeSignals { count, .. }| {
            GestureDetector::new()
                .on_tap(move |ctx| count.update(ctx, |n| *n += 1))
                .child(target())
        });
        let mut t = in_window(probe.view(), 100, 100);

        tap(&mut t);
        assert_eq!(probe.value(), Ok(1));
        t.pump();

        assert_eq!(
            probe.reads(),
            [0, 1],
            "the reader rebuilt once, with the new value"
        );
        t.finish();
    }

    /// The detector wrapped so that its semantics actions merge into one
    /// node labelled `Tap`.
    fn labelled(detector: GestureDetector) -> Semantics {
        Semantics::new()
            .container(true)
            .child(detector.child(Text::new("Tap")))
    }

    fn invoke_labelled_action(t: &mut Tester, action: Action) {
        let tree = t.platform().accessibility_tree();
        let id = tree
            .find_by_label("Tap")
            .unwrap_or_else(|error| {
                panic!("one node labelled \"Tap\": {error}\n{}", tree.describe())
            })
            .id();
        t.platform()
            .accessibility_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            })
            .expect("a click on a node advertising one resolves");
    }

    #[test]
    pub(crate) fn repeated_assistive_taps_run_once_each_in_their_dispatch() {
        assert_repeated_actions_run_once_each(Action::Click);
    }

    #[test]
    pub(crate) fn repeated_assistive_long_presses_run_once_each_in_their_dispatch() {
        assert_repeated_actions_run_once_each(Action::ShowContextMenu);
    }

    /// Each `action` runs its handler once, inside the request's own
    /// dispatch, with its signal write accepted there; no frame replays it.
    /// The detector advertises both kinds, so only the handler `action`
    /// reaches counts.
    fn assert_repeated_actions_run_once_each(action: Action) {
        let long_press = matches!(action, Action::ShowContextMenu);
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            let detector = GestureDetector::new();
            let detector = if long_press {
                detector
                    .on_tap(|_ctx| {})
                    .on_long_press(move |ctx| count.update(ctx, |n| *n += 1))
            } else {
                detector
                    .on_tap(move |ctx| count.update(ctx, |n| *n += 1))
                    .on_long_press(|_ctx| {})
            };
            labelled(detector)
        });
        let mut t = in_window(probe.view(), 100, 100);

        invoke_labelled_action(&mut t, action);
        assert_eq!(probe.value(), Ok(1), "the action ran in its own dispatch");
        invoke_labelled_action(&mut t, action);
        assert_eq!(probe.value(), Ok(2), "a second request runs again");

        t.pump();
        assert_eq!(probe.reads().last(), Some(&2), "the signal reader rebuilt");
        t.pump();
        assert_eq!(probe.value(), Ok(2), "no frame replays either action");

        invoke_labelled_action(&mut t, action);
        assert_eq!(probe.value(), Ok(3), "a later request still runs");
        t.pump();
        assert_eq!(
            probe.reads().last(),
            Some(&3),
            "the later write also rebuilds"
        );
        t.expect_finding(AuditRule::NoKeyboard, BARE);
        t.finish();
    }

    /// A panicking assistive tap reaches its dispatcher and costs the next
    /// request nothing: a long press asked for afterwards still runs.
    #[test]
    pub(crate) fn a_panicking_assistive_action_leaves_the_next_one_deliverable() {
        let long_press_calls = Rc::new(Cell::new(0));
        let observed_long_press = Rc::clone(&long_press_calls);
        let mut t = in_window(
            labelled(
                GestureDetector::new()
                    .on_tap(|_ctx| -> () { panic!("intentional assistive tap panic") })
                    .on_long_press(move |_ctx| {
                        observed_long_press.set(observed_long_press.get() + 1);
                    }),
            ),
            100,
            100,
        );
        let panicked = flui_foundation::panic::catch(|| {
            invoke_labelled_action(&mut t, Action::Click);
        });
        assert!(
            panicked.is_err(),
            "the user callback panic still propagates"
        );

        t.pump();
        invoke_labelled_action(&mut t, Action::ShowContextMenu);
        assert_eq!(
            long_press_calls.get(),
            1,
            "the next request runs after the panic"
        );
        t.finish_unchecked("the contained panic poisoned the tester");
    }
}

#[test]
pub(crate) fn viewer_reports_cancelled_then_completed_interactions() {
    use flui_interaction::gesture::GestureEndReason;
    use flui_widgets::InteractiveViewer;
    use std::cell::RefCell;
    use std::rc::Rc;
    let reasons = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&reasons);
    let mut t = mount(
        InteractiveViewer::new(crate::common::viewer_alternatives(), target_for_viewer())
            .on_interaction_end(move |_ctx, details| recorded.borrow_mut().push(details.reason)),
        Size::new(200.0, 200.0),
    );
    finger().press(&mut t, LogicalPoint::new(30.0, 80.0));
    finger().move_to(&mut t, LogicalPoint::new(100.0, 80.0));
    finger().cancel(&mut t);
    finger().press(&mut t, LogicalPoint::new(30.0, 80.0));
    finger().move_to(&mut t, LogicalPoint::new(100.0, 80.0));
    finger().release(&mut t);
    assert_eq!(
        *reasons.borrow(),
        [GestureEndReason::Cancelled, GestureEndReason::Completed]
    );
    t.expect_finding(AuditRule::Unnamed, BARE);
    t.finish();
}

fn target_for_viewer() -> ColoredBox {
    ColoredBox::new(Color::rgb(10, 20, 30))
}

/// A timed primary contact for the slot rows: Down, Moves and Up of one
/// pointer, each sample carrying a pressure when given.
struct TimedContact {
    info: flui_platform::input::pointer::PointerSource,
}

impl TimedContact {
    fn new(id: u64, kind: flui_platform::input::pointer::PointerKind) -> Self {
        use flui_platform::input::pointer::{PointerId, PointerSource};
        Self {
            info: PointerSource::new(PointerId::try_from(id).expect("nonzero contact"), kind),
        }
    }

    fn sample(
        millis: u64,
        x: f64,
        y: f64,
        pressure: Option<f32>,
    ) -> flui_platform::input::pointer::PointerSample {
        use flui_foundation::geometry::Point;
        use flui_platform::{
            EventTime,
            input::pointer::{PointerPosition, PointerSample, Pressure},
        };
        let sample = PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(x, y)).expect("finite position"),
        );
        match pressure {
            Some(value) => sample.with_pressure(Pressure::try_new(value).expect("unit pressure")),
            None => sample,
        }
    }

    fn down(&self, t: &mut Tester, at: (u64, f64, f64), pressure: Option<f32>) {
        use flui_platform::input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerPress,
        };
        let (millis, x, y) = at;
        t.platform().pointer(PointerEvent::Down(PointerPress::new(
            self.info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            Self::sample(millis, x, y, pressure),
        )));
    }

    fn moved(&self, t: &mut Tester, at: (u64, f64, f64), pressure: Option<f32>) {
        use flui_platform::input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerMove,
        };
        let (millis, x, y) = at;
        t.platform().pointer(PointerEvent::Move(PointerMove::new(
            self.info,
            PointerButtons::NONE.with(PointerButton::PRIMARY),
            Self::sample(millis, x, y, pressure),
        )));
    }

    fn up(&self, t: &mut Tester, at: (u64, f64, f64)) {
        use flui_platform::input::pointer::{
            PointerButton, PointerButtons, PointerEvent, PointerRelease,
        };
        let (millis, x, y) = at;
        t.platform().pointer(PointerEvent::Up(PointerRelease::new(
            self.info,
            PointerButton::PRIMARY,
            PointerButtons::NONE.with(PointerButton::PRIMARY),
            Self::sample(millis, x, y, None),
        )));
    }
}

/// A vertical drag slot claims only vertical motion: a horizontal drag of
/// the same length never starts it, a vertical one does.
#[test]
pub(crate) fn a_vertical_drag_slot_claims_only_vertical_motion() {
    use flui_platform::input::pointer::PointerKind;
    use std::{cell::Cell, rc::Rc};

    let starts = Rc::new(Cell::new(0));
    let started = Rc::clone(&starts);
    let mut t = in_window(
        GestureDetector::new()
            .drag(DragSlot::vertical().on_start(move |_, _| started.set(started.get() + 1)))
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        200,
        200,
    );
    let across = TimedContact::new(1, PointerKind::Touch);
    across.down(&mut t, (0, 20.0, 100.0), None);
    across.moved(&mut t, (10, 120.0, 100.0), None);
    across.up(&mut t, (20, 120.0, 100.0));
    assert_eq!(
        starts.get(),
        0,
        "horizontal motion does not start a vertical drag"
    );
    let along = TimedContact::new(2, PointerKind::Touch);
    along.down(&mut t, (100, 100.0, 20.0), None);
    along.moved(&mut t, (110, 100.0, 120.0), None);
    along.up(&mut t, (120, 100.0, 120.0));
    assert_eq!(starts.get(), 1, "vertical motion starts it");
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// Two contacts down and released together fire the multi-contact tap with
/// both contacts. A count below two is refused as a value, before any
/// detector is built, rather than panicking in the parent's `build`.
#[test]
pub(crate) fn two_contacts_released_together_fire_on_multi_tap() {
    use flui_interaction::gesture::MultiTapCount;
    use flui_platform::input::pointer::PointerKind;
    use std::{cell::RefCell, rc::Rc};

    for refused in [0, 1] {
        let error = MultiTapCount::try_from(refused).expect_err("one contact is a tap");
        assert_eq!(error.contacts(), refused);
    }
    let count = MultiTapCount::try_from(2).expect("two contacts are a multi-contact tap");
    assert_eq!(count, MultiTapCount::TWO);

    let taps = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&taps);
    let mut t = in_window(
        GestureDetector::new()
            .on_multi_tap(count, move |_, details| {
                recorded.borrow_mut().push(details.pointer_count);
            })
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        200,
        200,
    );
    let (first, second) = (
        TimedContact::new(1, PointerKind::Touch),
        TimedContact::new(2, PointerKind::Touch),
    );
    first.down(&mut t, (0, 60.0, 100.0), None);
    second.down(&mut t, (5, 140.0, 100.0), None);
    first.up(&mut t, (40, 60.0, 100.0));
    second.up(&mut t, (45, 140.0, 100.0));
    assert_eq!(taps.borrow().as_slice(), [2]);
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// A pen pressing past the start and then the peak pressure starts, peaks
/// and ends one force press.
#[test]
pub(crate) fn a_pressure_contact_starts_peaks_and_ends_a_force_press() {
    use flui_platform::input::pointer::{PenTool, PointerKind};
    use std::{cell::RefCell, rc::Rc};

    let phases = Rc::new(RefCell::new(Vec::new()));
    let (start, peak, end) = (Rc::clone(&phases), Rc::clone(&phases), Rc::clone(&phases));
    let mut t = in_window(
        GestureDetector::new()
            .force_press(
                flui_widgets::ForcePressSlot::new()
                    .on_start(move |_, _| start.borrow_mut().push("start"))
                    .on_peak(move |_, _| peak.borrow_mut().push("peak"))
                    .on_end(move |_, _| end.borrow_mut().push("end")),
            )
            .child(ColoredBox::new(Color::rgb(10, 20, 30))),
        200,
        200,
    );
    let pen = TimedContact::new(1, PointerKind::Pen { tool: PenTool::Tip });
    pen.down(&mut t, (0, 100.0, 100.0), Some(0.2));
    pen.moved(&mut t, (10, 100.0, 100.0), Some(0.5));
    pen.moved(&mut t, (20, 100.0, 100.0), Some(0.95));
    pen.up(&mut t, (30, 100.0, 100.0));
    assert_eq!(phases.borrow().as_slice(), ["start", "peak", "end"]);
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// A scope whose settings select One Euro smoothing smooths the positions a
/// drag slot publishes after recognition: an 8 px sensor jitter reaches the
/// callback whole without it and much reduced with it.
#[test]
pub(crate) fn scoped_position_smoothing_reaches_drag_slot_updates() {
    use flui_interaction::gesture::{GestureSettings, OneEuroTuning};
    use flui_platform::input::pointer::PointerKind;
    use std::{cell::RefCell, rc::Rc};

    let jitter = |smoothing: Option<OneEuroTuning>| {
        let positions = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&positions);
        let mut t = in_window(
            ConfiguredGesture {
                settings: GestureSettings::default().with_position_smoothing(smoothing),
                detector: GestureDetector::new()
                    .drag(DragSlot::pan().on_update(move |_, details| {
                        recorded.borrow_mut().push(details.local_position.dy);
                    }))
                    .child(ColoredBox::new(Color::rgb(10, 20, 30))),
            },
            200,
            200,
        );
        let contact = TimedContact::new(1, PointerKind::Touch);
        contact.down(&mut t, (0, 100.0, 20.0), None);
        contact.moved(&mut t, (10, 100.0, 100.0), None);
        for step in 0..40_u64 {
            let y = if step % 2 == 0 { 104.0 } else { 96.0 };
            contact.moved(&mut t, (20 + step * 10, 100.0, y), None);
        }
        contact.up(&mut t, (500, 100.0, 100.0));
        let positions = positions.borrow();
        let tail = &positions[positions.len() - 20..];
        let (low, high) = tail
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &y| {
                (low.min(y), high.max(y))
            });
        let outcome = high - low;
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
        outcome
    };
    let raw = jitter(None);
    let smoothed = jitter(Some(
        OneEuroTuning::try_new(0.5, 0.0, 1.0).expect("valid tuning"),
    ));
    assert!(
        (raw - 8.0).abs() < 1e-9,
        "unsmoothed updates carry the full jitter: {raw}"
    );
    assert!(smoothed < 2.0, "smoothed jitter {smoothed} of 8 px");
}

/// A tap reports a cancel only for a press it showed: a contact lost before
/// the press timeout reports nothing, one lost after reports down then
/// cancel, and a tap reports down, up, tap. A detector whose only slot is
/// the cancel still mounts its tap, as Flutter's `GestureDetector` does for
/// `onTapCancel` alone, and reports the cancel.
#[test]
pub(crate) fn a_tap_cancel_only_follows_a_tap_down() {
    use flui_widgets::{ExcludeSemantics, SizedBox};
    use std::{cell::RefCell, rc::Rc, time::Duration};

    #[derive(Clone, Copy)]
    enum Row {
        Tap,
        LostEarly,
        LostLate,
        LostLateCancelOnly,
    }
    for (row, expected) in [
        (Row::Tap, vec!["down", "up", "tap"]),
        (Row::LostEarly, vec![]),
        (Row::LostLate, vec!["down", "cancel"]),
        (Row::LostLateCancelOnly, vec!["cancel"]),
    ] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let entry = |name: &'static str| {
            let log = Rc::clone(&log);
            move || log.borrow_mut().push(name)
        };
        let (down, up, tap, cancel) = (entry("down"), entry("up"), entry("tap"), entry("cancel"));
        let mut inner = GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .on_tap_cancel(move |_, _| cancel());
        if !matches!(row, Row::LostLateCancelOnly) {
            inner = inner
                .on_tap_down(move |_, _| down())
                .on_tap_up(move |_, _| up())
                .on_tap(move |_| tap());
        }
        let mut t = mount(
            // A reader meets a box with a menu, and asks a name of it.
            ExcludeSemantics::new().child(
                GestureDetector::new()
                    .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                    .on_long_press(|_| {})
                    .child(inner.child(SizedBox::new(100.0, 100.0))),
            ),
            Size::new(100.0, 100.0),
        );
        finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
        match row {
            Row::Tap => {
                t.pump_for(Duration::from_millis(30));
                finger().release(&mut t);
            }
            Row::LostEarly => {
                t.pump_for(Duration::from_millis(30));
                t.pump_for(Duration::from_millis(10));
                finger().move_to(&mut t, LogicalPoint::new(50.0, 95.0));
                finger().release(&mut t);
            }
            Row::LostLate | Row::LostLateCancelOnly => {
                // The long press takes the contact after its deadline.
                t.pump_for(Duration::from_millis(700));
                finger().release(&mut t);
            }
        }
        t.pump_for(Duration::from_millis(16));
        assert_eq!(*log.borrow(), expected);
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

/// A detector joins the arena only for a button one of its slots acts on,
/// each of its members for its own slots, so a press passes an inner detector
/// that would do nothing with it and the detector around it wins. Driven
/// through dispatch, not asked of the press probe.
///
/// The first two rows fail with the press group taking every button its
/// members are wired for (the inner tap joins and, as the leaf, wins the
/// press). The last fails with the members attached without their own
/// admissions: the inner long press makes the group take a primary press, and
/// its tap, wired for every button, then joins and wins it.
#[test]
pub(crate) fn a_detector_joins_the_arena_only_for_buttons_its_slots_act_on() {
    use flui_widgets::{ExcludeSemantics, SizedBox};
    use std::{cell::Cell, rc::Rc, time::Duration};

    #[derive(Debug, Clone, Copy)]
    enum Row {
        SecondaryClickPastTapOnly,
        PrimaryPressPastSecondaryTapOnly,
        QuickTapPastSecondaryTapAndLongPress,
    }
    for row in [
        Row::SecondaryClickPastTapOnly,
        Row::PrimaryPressPastSecondaryTapOnly,
        Row::QuickTapPastSecondaryTapAndLongPress,
    ] {
        let outer_fired = Rc::new(Cell::new(0));
        let counted = Rc::clone(&outer_fired);
        let count = move || counted.set(counted.get() + 1);
        let opaque =
            || GestureDetector::new().behavior(flui_interaction::pointer::HitTestBehavior::Opaque);
        let (outer, inner, secondary) = match row {
            Row::SecondaryClickPastTapOnly => (
                opaque().on_secondary_tap(move |_| count()),
                opaque().on_tap(|_| {}),
                true,
            ),
            Row::PrimaryPressPastSecondaryTapOnly => (
                opaque().on_tap(move |_| count()),
                opaque().on_secondary_tap(|_| {}),
                false,
            ),
            Row::QuickTapPastSecondaryTapAndLongPress => (
                opaque().on_tap(move |_| count()),
                opaque().on_secondary_tap(|_| {}).on_long_press(|_| {}),
                false,
            ),
        };
        let mut t = mount(
            // A reader meets a box with a menu, and asks a name of it.
            ExcludeSemantics::new().child(outer.child(inner.child(SizedBox::new(100.0, 100.0)))),
            Size::new(100.0, 100.0),
        );
        if secondary {
            mouse().press_button(
                &mut t,
                LogicalPoint::new(50.0, 50.0),
                PointerButton::Secondary,
            );
            t.pump_for(Duration::from_millis(30));
            mouse().release_button(&mut t, PointerButton::Secondary);
        } else {
            finger().press(&mut t, LogicalPoint::new(50.0, 50.0));
            t.pump_for(Duration::from_millis(30));
            finger().release(&mut t);
        }
        t.pump_for(Duration::from_millis(500));
        assert_eq!(
            outer_fired.get(),
            1,
            "{row:?}: the press is the surrounding detector's"
        );
        t.expect_finding(AuditRule::NoAlternative, BARE);
        t.finish();
    }
}

/// An axial drag measures a rotated route along its own axis: a horizontal
/// drag inside a quarter turn takes a vertical motion of the root, and wins
/// the tie against an enclosing vertical drag, which is the outer one's axis
/// only in root space.
#[test]
pub(crate) fn a_rotated_axial_drag_claims_motion_along_its_own_axis() {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::Alignment;
    use flui_widgets::{SizedBox, Transform};
    use std::{cell::Cell, rc::Rc, time::Duration};

    let inner_updates = Rc::new(Cell::new(0_u32));
    let outer_updates = Rc::new(Cell::new(0_u32));
    let (inner, outer) = (inner_updates.clone(), outer_updates.clone());
    let mut t = mount(
        GestureDetector::new()
            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
            .drag(DragSlot::vertical().on_update(move |_, _| outer.set(outer.get() + 1)))
            .child(
                Transform::new(Matrix4::rotation_z(std::f64::consts::FRAC_PI_2))
                    .alignment(Alignment::CENTER)
                    .child(
                        GestureDetector::new()
                            .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                            .drag(
                                DragSlot::horizontal()
                                    .on_update(move |_, _| inner.set(inner.get() + 1)),
                            )
                            .child(SizedBox::new(100.0, 100.0)),
                    ),
            ),
        Size::new(100.0, 100.0),
    );
    finger().press(&mut t, LogicalPoint::new(50.0, 20.0));
    for y in [40.0, 60.0, 80.0] {
        t.pump_for(Duration::from_millis(20));
        finger().move_to(&mut t, LogicalPoint::new(50.0, y));
    }
    finger().release(&mut t);
    assert_eq!(
        (inner_updates.get() > 0, outer_updates.get()),
        (true, 0),
        "the inner drag owns a motion along its own horizontal axis"
    );
    t.expect_finding(AuditRule::NoAlternative, BARE);
    t.finish();
}

/// A smart zoom goes to the innermost detector under the pointer that asks
/// for it, in that detector's space, and only there; outside the inner one it
/// reaches the outer one.
#[test]
pub(crate) fn a_smart_zoom_reaches_only_the_innermost_detector_under_it() {
    use flui_foundation::geometry::Offset;
    use flui_foundation::geometry::Point;
    use flui_interaction::gesture::{SmartZoomDetails, SmartZoomSource};
    use flui_interaction::pointer::HitTestBehavior;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, SmartZoomEvent,
    };
    use flui_widgets::{Padding, SizedBox};
    use std::{cell::RefCell, rc::Rc};

    for (name, at, inner_hit, outer_hit) in [
        (
            "over the inner detector",
            Offset::new(40.0, 50.0),
            true,
            false,
        ),
        (
            "over the outer one only",
            Offset::new(10.0, 10.0),
            false,
            true,
        ),
    ] {
        let inner = Rc::new(RefCell::new(Vec::<SmartZoomDetails>::new()));
        let outer = Rc::new(RefCell::new(Vec::<SmartZoomDetails>::new()));
        let (inner_log, outer_log) = (inner.clone(), outer.clone());
        let mut t = in_window(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_smart_zoom(move |_, details| outer_log.borrow_mut().push(details))
                .child(
                    Padding::all(25.0).child(
                        GestureDetector::new()
                            .behavior(HitTestBehavior::Opaque)
                            .on_smart_zoom(move |_, details| inner_log.borrow_mut().push(details))
                            .child(SizedBox::new(50.0, 50.0)),
                    ),
                ),
            100,
            100,
        );
        t.platform()
            .pointer(PointerEvent::SmartZoom(SmartZoomEvent::new(
                PointerSource::new(
                    PointerId::try_from(1_u64).expect("nonzero trackpad"),
                    PointerKind::Mouse,
                ),
                EventTime::from_nanos(0),
                PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite position"),
            )));

        let (inner, outer) = (inner.borrow(), outer.borrow());
        assert_eq!(
            inner.len(),
            usize::from(inner_hit),
            "{name}: inner {inner:?}"
        );
        assert_eq!(
            outer.len(),
            usize::from(outer_hit),
            "{name}: outer {outer:?}"
        );
        let details = inner
            .first()
            .or(outer.first())
            .expect("one detector zoomed");
        assert_eq!(details.source, SmartZoomSource::Platform, "{name}");
        assert_eq!(details.global_position, at, "{name}");
        let origin = if inner_hit {
            Offset::new(25.0, 25.0)
        } else {
            Offset::ZERO
        };
        assert_eq!(
            details.local_position,
            at - origin,
            "{name}: local to its detector"
        );
        t.finish();
    }
}

/// Reads the gesture policy where it is mounted, at its first build and at
/// each change of the scope above it.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct PolicyReader {
    seen: std::rc::Rc<std::cell::RefCell<Vec<flui_interaction::gesture::VelocityEstimator>>>,
}

struct PolicyReaderState {
    seen: std::rc::Rc<std::cell::RefCell<Vec<flui_interaction::gesture::VelocityEstimator>>>,
}

impl PolicyReaderState {
    fn read(&self, ctx: &dyn flui_view::LifecycleContext) {
        let policy = flui_view::environment::GesturePolicy::of(ctx);
        self.seen.borrow_mut().push(
            policy
                .settings()
                .snapshot_for(flui_interaction::events::PointerKind::Touch)
                .velocity_estimator(),
        );
    }
}

impl flui_view::StatefulView for PolicyReader {
    type State = PolicyReaderState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        let state = PolicyReaderState {
            seen: std::rc::Rc::clone(&self.seen),
        };
        state.read(ctx);
        state
    }
}

impl flui_view::ViewState<PolicyReader> for PolicyReaderState {
    fn did_change_dependencies(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        self.read(ctx);
    }

    fn build(&self, _: &PolicyReader, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        ColoredBox::new(Color::RED)
    }
}

/// A scope that authors no settings publishes the policy of the scope above
/// it, and publishes the new one when that scope's settings change. A
/// rebuild that changes nothing reaches no consumer.
#[test]
pub(crate) fn a_scope_without_settings_follows_the_scope_above() {
    use std::{cell::RefCell, rc::Rc};

    use crate::gesture_settings::SettingsScope;
    use flui_interaction::gesture::{GestureSettings, VelocityEstimator};

    let seen = Rc::new(RefCell::new(Vec::<VelocityEstimator>::new()));
    let tree = |estimator| {
        SettingsScope::new(
            GestureSettings::default().with_velocity_estimator(estimator),
            SettingsScope::inheriting(PolicyReader {
                seen: Rc::clone(&seen),
            }),
        )
    };
    let mut t = in_window(tree(VelocityEstimator::LeastSquares), 100, 100);
    assert_eq!(seen.borrow().as_slice(), [VelocityEstimator::LeastSquares]);

    t.replace_root(tree(VelocityEstimator::LeastSquares));
    assert_eq!(
        seen.borrow().len(),
        1,
        "equal settings are the same policy to a consumer"
    );

    t.replace_root(tree(VelocityEstimator::Impulse));
    assert_eq!(
        seen.borrow().as_slice(),
        [VelocityEstimator::LeastSquares, VelocityEstimator::Impulse]
    );
    t.finish();
}
