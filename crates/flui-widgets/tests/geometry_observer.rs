//! `GeometryObserver` mounted as an application mounts it: it reports its
//! child's size and its top-left corner in the window once after the first
//! frame and after each frame that changed either, from the post-frame lane,
//! and runs nothing in a frame that moved nothing. The leader watch it is
//! built on is pinned by `flui-rendering`'s `leader_watch` tests.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::motion_tracks::Untold;
use flui_animation::{MotionOverride, curves};
use flui_foundation::geometry::{Matrix4, Point, Size};
use flui_foundation::panic::catch;
use flui_objects::CrossAxisAlignment;
use flui_painting::Alignment;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, ViewExt};
use flui_widgets::{
    Align, AnimatedOpacity, Column, CustomScrollView, GeometryObserver, MotionBuilder,
    ObservedGeometry, Offstage, Padding, Row, ScrollController, ScrollView, SizedBox,
    SliverToBoxAdapter, Transform,
};

/// What one observer reported, in order.
type Reports = Rc<RefCell<Vec<ObservedGeometry>>>;

/// A callback that appends each report to `reports`.
fn recording(reports: &Reports) -> impl Fn(&mut EventContext<'_>, ObservedGeometry) + 'static {
    let reports = Rc::clone(reports);
    move |_ctx, geometry| reports.borrow_mut().push(geometry)
}

/// The sizes and corners of `reports`, for an assertion on both.
fn placements(reports: &Reports) -> Vec<(Size, Option<Point>)> {
    reports
        .borrow()
        .iter()
        .map(|geometry| (geometry.size, geometry.origin))
        .collect()
}

fn square(side: f64) -> Size {
    Size::new(side, side)
}

/// A box whose side the test drives through a signal, so a change rebuilds
/// it alone and lays out what it moves.
#[derive(Clone, StatefulView)]
struct Square {
    side: SharedSignal<f64>,
}

struct SquareState {
    side: Signal<f64>,
}

impl StatefulView for Square {
    type State = SquareState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SquareState {
            side: self.side.bind(ctx),
        }
    }
}

impl ViewState<Square> for SquareState {
    fn build(&self, _view: &Square, ctx: &dyn BuildContext) -> impl IntoView {
        let side = self.side.get(ctx);
        SizedBox::new(side, side)
    }
}

/// `child` at 10 from the window's top-left corner.
fn at_ten(child: impl IntoView) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(Padding::all(10.0).child(child))
        .boxed()
}

/// The first frame reports once; a frame that resizes the child reports the
/// new size once, and the frames after it nothing.
#[test]
fn a_geometry_observer_reports_a_size_change_once() {
    let reports = Reports::default();
    let side = SharedSignal::new(20.0);
    let mut t = Tester::mount(at_ten(GeometryObserver::new(
        recording(&reports),
        Square { side: side.clone() },
    )));
    let corner = Some(Point::new(10.0, 10.0));
    assert_eq!(
        placements(&reports),
        [(square(20.0), corner)],
        "the first frame"
    );
    t.pump();
    t.pump();
    assert_eq!(reports.borrow().len(), 1, "steady frames report nothing");

    side.set(30.0);
    t.pump();
    assert_eq!(
        placements(&reports),
        [(square(20.0), corner), (square(30.0), corner)]
    );
    t.pump();
    t.pump();
    assert_eq!(reports.borrow().len(), 2, "the resize is reported once");
    t.finish();
}

/// A scroll moves the child's corner in the window and leaves its size, and
/// the observer reports the new corner; so does a transform above it. The
/// corner is in logical pixels on a window of two device pixels each.
#[test]
fn a_geometry_observer_reports_a_scroll_that_moves_it() {
    let reports = Reports::default();
    let controller = ScrollController::new();
    let view = |shift: f64| {
        Transform::translate(shift, 0.0).child(
            CustomScrollView::new(vec![
                SliverToBoxAdapter::new()
                    .child(SizedBox::new(100.0, 50.0))
                    .boxed(),
                SliverToBoxAdapter::new()
                    .child(Align::new(Alignment::TOP_LEFT).child(GeometryObserver::new(
                        recording(&reports),
                        SizedBox::new(20.0, 20.0),
                    )))
                    .boxed(),
                SliverToBoxAdapter::new()
                    .child(SizedBox::new(100.0, 2000.0))
                    .boxed(),
            ])
            .controller(controller.clone()),
        )
    };
    let mut t = Tester::mount_in(view(0.0), TestWindow::new(WindowSpec::desktop()));
    let size = Size::new(20.0, 20.0);
    assert_eq!(placements(&reports), [(size, Some(Point::new(0.0, 50.0)))]);

    controller.jump_to(15.0).expect("not during a build");
    t.pump();
    assert_eq!(
        placements(&reports).last(),
        Some(&(size, Some(Point::new(0.0, 35.0)))),
        "scrolled by 15"
    );
    assert_eq!(reports.borrow().len(), 2);

    t.replace_root(view(40.0));
    assert_eq!(
        placements(&reports).last(),
        Some(&(size, Some(Point::new(40.0, 35.0)))),
        "moved by the transform above the scroll view"
    );
    assert_eq!(reports.borrow().len(), 3);
    t.pump();
    assert_eq!(reports.borrow().len(), 3);
    t.finish();
}

/// A rebuild that changes a sibling and leaves the child where it was, and
/// frames with nothing to do, report nothing.
#[test]
fn a_geometry_observer_reports_nothing_when_nothing_changed() {
    let reports = Reports::default();
    let view = |sibling: f64| {
        Align::new(Alignment::TOP_LEFT).child(Row::new((
            GeometryObserver::new(recording(&reports), SizedBox::new(20.0, 20.0)),
            SizedBox::new(sibling, 10.0),
        )))
    };
    let mut t = Tester::mount(view(30.0));
    assert_eq!(reports.borrow().len(), 1);
    for sibling in [40.0, 50.0, 40.0] {
        t.replace_root(view(sibling));
        t.pump();
    }
    assert_eq!(
        placements(&reports),
        [(square(20.0), Some(Point::new(0.0, 0.0)))],
        "a sibling after the child resized and nothing moved"
    );
    t.finish();
}

/// An animation beside the observer runs frames that each produce and apply a
/// scene, and none of them moves the child, so the observer's callback runs in
/// none of them.
#[test]
fn an_observer_whose_subtree_does_not_move_runs_nothing_in_a_frame() {
    let reports = Reports::default();
    let view = |opacity: f64| {
        Align::new(Alignment::TOP_LEFT).child(Row::new((
            GeometryObserver::new(recording(&reports), SizedBox::new(20.0, 20.0)),
            // A fade stated as a track would make no frame at all.
            AnimatedOpacity::new(opacity)
                .curve(Untold(curves::EASE_IN_OUT))
                .child(SizedBox::new(40.0, 40.0)),
        )))
    };
    let mut t = Tester::mount(view(1.0));
    t.platform().set_motion(MotionOverride::Full);
    t.pump();
    assert_eq!(reports.borrow().len(), 1);
    t.replace_root(view(0.0));
    let mut painted = 0;
    for _ in 0..10 {
        t.pump();
        let frame = t.frame();
        let report = frame.report();
        if report.pipeline.frames_produced > 0 {
            painted += 1;
        }
    }
    assert!(
        painted >= 5,
        "premise: the fade produced scenes ({painted})"
    );
    assert_eq!(reports.borrow().len(), 1, "no frame of the fade reported");
    t.finish();
}

/// A rebuild hands the observer a new callback, and the change the rebuilt
/// frame paints reaches it, not the callback the observer was built with.
#[test]
fn a_rebuilt_observer_calls_its_new_callback() {
    let first = Reports::default();
    let second = Reports::default();
    let view = |reports: &Reports, side: f64| {
        at_ten(GeometryObserver::new(
            recording(reports),
            SizedBox::new(side, side),
        ))
    };
    let mut t = Tester::mount(view(&first, 20.0));
    assert_eq!(first.borrow().len(), 1);

    t.replace_root(view(&second, 30.0));
    assert_eq!(first.borrow().len(), 1, "the first callback hears no more");
    assert_eq!(
        placements(&second),
        [(square(30.0), Some(Point::new(10.0, 10.0)))]
    );

    t.replace_root(view(&second, 40.0));
    assert_eq!(second.borrow().len(), 2);
    assert_eq!(first.borrow().len(), 1);
    t.finish();
}

/// Builds `Square` under an observer whose callback writes `heard` when it is
/// given one: the write rebuilds the view that reads it.
#[derive(Clone, StatefulView)]
struct ObservedSquare {
    side: SharedSignal<f64>,
    heard: Option<SharedSignal<u32>>,
}

struct ObservedSquareState {
    heard: Option<Signal<u32>>,
}

impl StatefulView for ObservedSquare {
    type State = ObservedSquareState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ObservedSquareState {
            heard: self.heard.as_ref().map(|heard| heard.bind(ctx)),
        }
    }
}

impl ViewState<ObservedSquare> for ObservedSquareState {
    fn build(&self, view: &ObservedSquare, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.heard.map_or(0, |heard| heard.get(ctx));
        let heard = self.heard;
        at_ten(Column::new((
            GeometryObserver::new(
                move |ctx, _geometry| {
                    if let Some(heard) = heard {
                        heard
                            .update(ctx, |count| *count += 1)
                            .expect("written after the frame");
                    }
                },
                Square {
                    side: view.side.clone(),
                },
            ),
            SizedBox::new(f64::from(count), 1.0),
        )))
    }
}

/// The frames from a resize until the window settles, for an observer whose
/// callback writes a signal its parent reads when `writes` is set.
fn frames_after_a_resize(writes: bool) -> u64 {
    let side = SharedSignal::new(20.0);
    let mut t = Tester::mount(ObservedSquare {
        side: side.clone(),
        heard: writes.then(|| SharedSignal::new(0)),
    });
    let before = t
        .settle()
        .frame()
        .expect("a headless window counts its frames");
    side.set(30.0);
    let after = t
        .settle()
        .frame()
        .expect("a headless window counts its frames");
    t.finish();
    after - before
}

/// The frame a resize causes reports it, and a callback that changes nothing
/// asks for no frame after it; one that writes a signal asks for one.
#[test]
fn an_observer_that_changes_nothing_requests_no_frame() {
    assert_eq!(frames_after_a_resize(false), 1, "the resize's frame alone");
    assert_eq!(
        frames_after_a_resize(true),
        2,
        "control: a callback that writes causes the frame that builds it"
    );
}

/// A square of `side` under an observer whose callback grows it by 20 up to
/// 60, writing the side through the context the callback is handed.
#[derive(Clone, StatefulView)]
struct Grows {
    side: SharedSignal<f64>,
    reports: Reports,
}

struct GrowsState {
    side: Signal<f64>,
}

impl StatefulView for Grows {
    type State = GrowsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        GrowsState {
            side: self.side.bind(ctx),
        }
    }
}

impl ViewState<Grows> for GrowsState {
    fn build(&self, view: &Grows, ctx: &dyn BuildContext) -> impl IntoView {
        let side = self.side;
        let reports = Rc::clone(&view.reports);
        let width = side.get(ctx);
        GeometryObserver::new(
            move |ctx: &mut EventContext<'_>, geometry: ObservedGeometry| {
                reports.borrow_mut().push(geometry);
                if geometry.size.width < 60.0 {
                    side.set(ctx, geometry.size.width + 20.0)
                        .expect("written after the frame");
                }
            },
            SizedBox::new(width, width),
        )
    }
}

/// A callback that grows its own child by 20 up to 60: a shrink to 20 is
/// heard, then 40 and 60, each in a frame of its own one frame after the
/// size it read, and the window settles once the callback stops writing.
#[test]
fn an_observer_callback_that_resizes_its_subtree_settles() {
    let reports = Reports::default();
    let side = SharedSignal::new(60.0);
    let mut t = Tester::mount(at_ten(Grows {
        side: side.clone(),
        reports: Rc::clone(&reports),
    }));
    let widths = |reports: &Reports| -> Vec<f64> {
        reports
            .borrow()
            .iter()
            .map(|geometry| geometry.size.width)
            .collect()
    };
    assert_eq!(widths(&reports), [60.0]);
    let before = t
        .settle()
        .frame()
        .expect("a headless window counts its frames");
    side.set(20.0);
    let after = t
        .settle()
        .frame()
        .expect("a headless window counts its frames");
    assert_eq!(widths(&reports), [60.0, 20.0, 40.0, 60.0], "settled at 60");
    assert_eq!(after - before, 3, "one frame for each size, none after");
    t.finish();
}

/// Two observers of boxes whose sides the test drives, the first of which
/// panics while `panics` is set; the reports of each.
struct TwoObservers {
    tester: Tester,
    sides: [SharedSignal<f64>; 2],
    panics: Rc<Cell<bool>>,
    first: Reports,
    second: Reports,
}

fn two_observers() -> TwoObservers {
    let sides = [SharedSignal::new(20.0), SharedSignal::new(20.0)];
    let panics = Rc::new(Cell::new(false));
    let first = Reports::default();
    let second = Reports::default();
    let failing = {
        let first = Rc::clone(&first);
        let panics = Rc::clone(&panics);
        move |_ctx: &mut EventContext<'_>, geometry: ObservedGeometry| {
            first.borrow_mut().push(geometry);
            assert!(!panics.get(), "observer failure");
        }
    };
    let tester = Tester::mount(at_ten(
        Column::new((
            GeometryObserver::new(
                failing,
                Square {
                    side: sides[0].clone(),
                },
            ),
            GeometryObserver::new(
                recording(&second),
                Square {
                    side: sides[1].clone(),
                },
            ),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start),
    ));
    TwoObservers {
        tester,
        sides,
        panics,
        first,
        second,
    }
}

fn sizes(reports: &Reports) -> Vec<Size> {
    reports
        .borrow()
        .iter()
        .map(|geometry| geometry.size)
        .collect()
}

/// Resizes both boxes to `side` in a frame whose first report panics; the
/// frame raises that panic.
fn resize_into_a_panic(two: &mut TwoObservers, side: f64) {
    two.panics.set(true);
    for each in &two.sides {
        each.set(side);
    }
    let raised = catch(|| two.tester.pump()).expect_err("the callback's panic is resumed");
    assert!(
        format!("{raised:?}").contains("observer failure"),
        "the frame raised the callback's panic: {raised:?}"
    );
    two.panics.set(false);
}

/// The first observer's callback panics in a frame that resizes both. The
/// panic stops that frame's post-frame lane, so the second's report waits
/// for the frame the lane asks for, which delivers it without the first's
/// again.
#[test]
fn a_panicking_observer_leaves_the_others_reporting() {
    let mut two = two_observers();
    assert_eq!(
        (sizes(&two.first), sizes(&two.second)),
        (vec![square(20.0)], vec![square(20.0)])
    );
    resize_into_a_panic(&mut two, 30.0);
    assert_eq!(
        sizes(&two.first),
        [square(20.0), square(30.0)],
        "premise: the first was called"
    );
    assert_eq!(
        sizes(&two.second),
        [square(20.0)],
        "the panic stopped the frame's deliveries"
    );
    two.tester.pump();
    assert_eq!(
        sizes(&two.second),
        [square(20.0), square(30.0)],
        "the second heard the resize in the next frame"
    );
    assert_eq!(sizes(&two.first), [square(20.0), square(30.0)]);
    two.tester
        .finish_unchecked("a frame of the test raised a panic on purpose");
}

/// After its callback panicked, an observer reports its next change, and the
/// change it panicked on is not delivered again.
#[test]
fn an_observer_that_panicked_reports_its_next_change() {
    let mut two = two_observers();
    resize_into_a_panic(&mut two, 30.0);
    two.tester.settle();
    two.tester.pump();
    assert_eq!(
        sizes(&two.first),
        [square(20.0), square(30.0)],
        "the panicked change is not repeated"
    );
    for each in &two.sides {
        each.set(40.0);
    }
    two.tester.pump();
    assert_eq!(
        sizes(&two.first),
        [square(20.0), square(30.0), square(40.0)]
    );
    assert_eq!(
        sizes(&two.second),
        [square(20.0), square(30.0), square(40.0)]
    );
    two.tester
        .finish_unchecked("a frame of the test raised a panic on purpose");
}

/// Counts its drops: held by a callback, it shows when the callback's
/// captures are released.
struct Dropped(Rc<Cell<u32>>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// An observer removed in the frame that would have moved its child runs no
/// callback in that frame or later, and its callback's captures are released.
#[test]
fn a_disposed_observer_runs_no_callback() {
    let reports = Reports::default();
    let drops = Rc::new(Cell::new(0));
    let view = |shown: bool, top: f64| {
        let observer = shown.then(|| {
            let held = Dropped(Rc::clone(&drops));
            let reports = Rc::clone(&reports);
            GeometryObserver::new(
                move |_ctx, geometry| {
                    let _held = &held;
                    reports.borrow_mut().push(geometry);
                },
                SizedBox::new(20.0, 20.0),
            )
            .boxed()
        });
        Align::new(Alignment::TOP_LEFT).child(Column::new((
            SizedBox::new(10.0, top).boxed(),
            observer.unwrap_or_else(|| SizedBox::shrink().boxed()),
        )))
    };
    let mut t = Tester::mount(view(true, 0.0));
    assert_eq!(reports.borrow().len(), 1);
    let held_while_shown = drops.get();

    t.replace_root(view(false, 30.0));
    t.pump();
    assert_eq!(
        reports.borrow().len(),
        1,
        "the removed observer reported nothing"
    );
    assert!(
        drops.get() > held_while_shown,
        "the callback's captures were released with the state"
    );
    t.finish();
}

/// Holds an observer under a global key, so the observer moves with it when
/// the holder changes parents, and counts the states it creates in `created`.
#[derive(Clone, StatefulView)]
struct KeyedObserver {
    #[view(key)]
    key: GlobalKey<KeyedObserverState>,
    observer: GeometryObserver,
    created: Rc<Cell<u32>>,
}

struct KeyedObserverState;

impl StatefulView for KeyedObserver {
    type State = KeyedObserverState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.created.set(self.created.get() + 1);
        KeyedObserverState
    }
}

impl ViewState<KeyedObserver> for KeyedObserverState {
    fn build(&self, view: &KeyedObserver, _ctx: &dyn BuildContext) -> impl IntoView {
        view.observer.clone()
    }
}

/// An observer moved to another parent by a global key keeps its state and
/// reports where it lands; one taken offstage reports nothing, and when it is
/// painted again it reports, at the place it left too.
#[test]
fn a_geometry_observer_reports_where_its_moved_or_shown_subtree_lands() {
    let reports = Reports::default();
    let key = GlobalKey::<KeyedObserverState>::new();
    let created = Rc::new(Cell::new(0));
    let keyed_observer = KeyedObserver {
        key,
        observer: GeometryObserver::new(recording(&reports), SizedBox::new(20.0, 20.0)),
        created: Rc::clone(&created),
    };
    let view = |right: bool, offstage: bool| {
        let held = Offstage::new()
            .offstage(offstage)
            .child(keyed_observer.clone());
        let (left, right) = if right {
            (SizedBox::shrink().boxed(), held.boxed())
        } else {
            (held.boxed(), SizedBox::shrink().boxed())
        };
        Align::new(Alignment::TOP_LEFT).child(Row::new((
            SizedBox::new(30.0, 30.0).child(Align::new(Alignment::TOP_LEFT).child(left)),
            SizedBox::new(30.0, 30.0).child(Align::new(Alignment::TOP_LEFT).child(right)),
        )))
    };
    let mut t = Tester::mount(view(false, false));
    let size = square(20.0);
    assert_eq!(placements(&reports), [(size, Some(Point::new(0.0, 0.0)))]);

    t.replace_root(view(true, false));
    assert_eq!(
        placements(&reports).last(),
        Some(&(size, Some(Point::new(30.0, 0.0)))),
        "moved to the right-hand parent"
    );
    assert_eq!(reports.borrow().len(), 2);
    assert_eq!(
        created.get(),
        1,
        "the move took the holder's state, and the observer's under it"
    );

    t.replace_root(view(true, true));
    t.pump();
    assert_eq!(reports.borrow().len(), 2, "offstage reports nothing");
    t.replace_root(view(true, false));
    assert_eq!(
        placements(&reports).last(),
        Some(&(size, Some(Point::new(30.0, 0.0)))),
        "painted again where it left"
    );
    assert_eq!(reports.borrow().len(), 3);
    t.finish();
}

/// Under a scale the observer reports the child's laid-out size and the
/// corner the scale moved. Under a perspective that puts the child's corner
/// behind the eye it reports the laid-out size and no corner, since the
/// corner has no place in the window.
#[test]
fn an_observer_under_a_transform_reports_its_laid_out_size() {
    // `w = 1 - x / 10`: negative at the child's corner, 20 to the right.
    let behind_the_eye = Matrix4::new(
        1.0, 0.0, 0.0, -0.1, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    );
    for (name, transform, corner) in [
        (
            "scaled by 1.5 about the centre of the 40 by 20 it pads",
            Transform::scale(1.5, 1.5),
            Some(Point::new(30.0, 5.0)),
        ),
        (
            "its corner behind the eye",
            Transform::new(behind_the_eye),
            None,
        ),
    ] {
        let reports = Reports::default();
        let t = Tester::mount(at_ten(transform.child(
            Padding::only(20.0, 0.0, 0.0, 0.0).child(GeometryObserver::new(
                recording(&reports),
                SizedBox::new(20.0, 20.0),
            )),
        )));
        assert_eq!(placements(&reports), [(square(20.0), corner)], "{name}");
        t.finish();
    }
}

/// A report a panic put off to the next frame runs in that frame, which
/// moved the second observer's child back where its last report put it: the
/// callback hears nothing, and the next change is reported.
#[test]
fn a_deferred_report_of_a_child_moved_back_runs_nothing() {
    let mut two = two_observers();
    resize_into_a_panic(&mut two, 30.0);
    for each in &two.sides {
        each.set(20.0);
    }
    two.tester.pump();
    assert_eq!(
        sizes(&two.first),
        [square(20.0), square(30.0), square(20.0)],
        "premise: the frame moved both back"
    );
    assert_eq!(
        sizes(&two.second),
        [square(20.0)],
        "the deferred report found the geometry the callback heard last"
    );
    two.sides[1].set(40.0);
    two.tester.pump();
    assert_eq!(sizes(&two.second), [square(20.0), square(40.0)]);
    two.tester
        .finish_unchecked("a frame of the test raised a panic on purpose");
}

/// A window hidden and shown again keeps the scene it last drew, so its
/// return reports nothing when nothing changed meanwhile, and the resize it
/// missed while hidden when one did.
#[test]
fn a_hidden_window_shown_again_reports_only_what_changed() {
    let reports = Reports::default();
    let side = SharedSignal::new(20.0);
    let mut t = Tester::mount(at_ten(GeometryObserver::new(
        recording(&reports),
        Square { side: side.clone() },
    )));
    assert_eq!(reports.borrow().len(), 1);

    t.platform().set_window_visible(false);
    t.pump();
    t.platform().set_window_visible(true);
    t.settle();
    assert_eq!(reports.borrow().len(), 1, "shown again where it was");

    t.platform().set_window_visible(false);
    side.set(30.0);
    t.pump();
    assert_eq!(
        t.frame().report().pipeline.frames_produced,
        0,
        "premise: a hidden window draws no frame"
    );
    assert_eq!(reports.borrow().len(), 1, "hidden: nothing painted");
    t.platform().set_window_visible(true);
    t.settle();
    assert_eq!(
        placements(&reports),
        [
            (square(20.0), Some(Point::new(10.0, 10.0))),
            (square(30.0), Some(Point::new(10.0, 10.0))),
        ],
        "the resize missed while hidden"
    );
    t.finish();
}

/// A transform that scales its child to nothing paints no subtree, so no
/// leader enters the scene and the observer reports neither a size nor a
/// corner.
#[test]
fn an_observer_under_a_transform_that_scales_to_nothing_reports_nothing() {
    let reports = Reports::default();
    let t = Tester::mount(at_ten(Transform::scale(0.0, 0.0).child(
        Padding::only(20.0, 0.0, 0.0, 0.0).child(GeometryObserver::new(
            recording(&reports),
            SizedBox::new(20.0, 20.0),
        )),
    )));
    assert_eq!(placements(&reports), []);
    t.finish();
}

/// A scale-factor change that leaves a child stationary reports nothing, while
/// a logical move canceled in device pixels (x = 20 at scale 1 to x = 10 at
/// scale 2) is reported in logical pixels.
#[test]
fn a_scale_factor_change_reports_a_logical_move_and_not_a_stationary_child() {
    use flui_foundation::geometry::DevicePixelRatio;

    let reports = Reports::default();
    let left = SharedSignal::new(20.0);
    let mut t = Tester::mount(Align::new(Alignment::TOP_LEFT).child(Row::new(vec![
        Square { side: left.clone() }.boxed(),
        GeometryObserver::new(recording(&reports), SizedBox::new(20.0, 20.0)).boxed(),
    ])));
    assert_eq!(
        placements(&reports),
        [(square(20.0), Some(Point::new(20.0, 0.0)))]
    );

    // Scale 1 -> 2 with no logical move: stationary child is not reported.
    t.platform()
        .set_scale_factor(DevicePixelRatio::try_new(2.0).expect("valid dpr"));
    t.settle();
    assert_eq!(
        placements(&reports),
        [(square(20.0), Some(Point::new(20.0, 0.0)))],
        "stationary child reports nothing on scale change"
    );

    // Reset to scale 1 (still stationary).
    t.platform().set_scale_factor(DevicePixelRatio::ONE);
    t.settle();
    assert_eq!(placements(&reports).len(), 1);

    // Move x = 20 -> 10 while scaling 1 -> 2: device x stays 20, logical x
    // changes to 10 and must be reported.
    left.set(10.0);
    t.platform()
        .set_scale_factor(DevicePixelRatio::try_new(2.0).expect("valid dpr"));
    t.settle();
    assert_eq!(
        placements(&reports),
        [
            (square(20.0), Some(Point::new(20.0, 0.0))),
            (square(20.0), Some(Point::new(10.0, 0.0))),
        ],
        "logical move canceled in device pixels is reported"
    );
    t.finish();
}

/// A child that goes offstage in a frame whose earlier post-frame callback
/// panics, and returns onstage at its former place before the deferred
/// delivery runs, still reports its return.
#[test]
fn an_offstage_round_trip_spanned_by_a_deferred_delivery_reports_the_return() {
    #[derive(Clone, StatefulView)]
    struct Gate {
        offstage: SharedSignal<bool>,
        child: BoxedView,
    }

    struct GateState {
        offstage: Signal<bool>,
    }

    impl StatefulView for Gate {
        type State = GateState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            GateState {
                offstage: self.offstage.bind(ctx),
            }
        }
    }

    impl ViewState<Gate> for GateState {
        fn build(&self, view: &Gate, ctx: &dyn BuildContext) -> impl IntoView {
            Offstage::new()
                .offstage(self.offstage.get(ctx))
                .child(view.child.clone())
        }
    }

    let first_side = SharedSignal::new(20.0);
    let offstage = SharedSignal::new(false);
    let panics = Rc::new(Cell::new(false));
    let second = Reports::default();
    let failing = {
        let panics = Rc::clone(&panics);
        move |_ctx: &mut EventContext<'_>, _geometry: ObservedGeometry| {
            assert!(!panics.get(), "observer failure");
        }
    };
    let mut t = Tester::mount(at_ten(
        Column::new((
            GeometryObserver::new(
                failing,
                Square {
                    side: first_side.clone(),
                },
            ),
            Gate {
                offstage: offstage.clone(),
                child: GeometryObserver::new(recording(&second), SizedBox::new(20.0, 20.0)).boxed(),
            },
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start),
    ));
    assert_eq!(second.borrow().len(), 1, "initial report");

    // Frame 1: first observer panics in the post-frame lane while second goes
    // offstage, deferring second's removal delivery to the next frame.
    panics.set(true);
    first_side.set(30.0);
    offstage.set(true);
    let raised = catch(|| t.pump()).expect_err("first observer panics");
    assert!(
        format!("{raised:?}").contains("observer failure"),
        "{raised:?}"
    );
    panics.set(false);
    assert_eq!(second.borrow().len(), 1, "deferred by panic");

    // Before frame 2 paints, restore first_side and bring second back onstage
    // at its exact former place.
    first_side.set(20.0);
    offstage.set(false);
    t.settle();
    assert_eq!(
        second.borrow().len(),
        2,
        "return from offstage is reported even when a deferred delivery spanned the round trip"
    );
    t.finish_unchecked("a frame of the test raised a panic on purpose");
}
