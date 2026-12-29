//! `VisibilityObserver` mounted as an application mounts it: it reports the
//! fraction of its child the clips above it leave in the window, once after
//! the first frame and after each frame that moves the fraction across one of
//! its thresholds. The clip and transform its leader watch reads are pinned by
//! `flui-rendering`'s `leader_watch` tests.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Matrix4, Rect};
use flui_foundation::panic::catch;
use flui_objects::CrossAxisAlignment;
use flui_painting::Alignment;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Align, ClipRect, Column, CustomScrollView, ObservedVisibility, Offstage, Padding,
    PinnedHeaderSliver, Row, ScrollController, ScrollView, SingleChildScrollView, SizedBox,
    SliverToBoxAdapter, Transform, VisibilityObserver, VisibilityThresholds,
    VisibilityThresholdsError,
};

/// What one observer reported, in order.
type Reports = Rc<RefCell<Vec<ObservedVisibility>>>;

/// A callback that appends each report to `reports`.
fn recording(reports: &Reports) -> impl Fn(&mut EventContext<'_>, ObservedVisibility) + 'static {
    let reports = Rc::clone(reports);
    move |_ctx, visibility| reports.borrow_mut().push(visibility)
}

/// The fractions of `reports`, in order.
fn fractions(reports: &Reports) -> Vec<f64> {
    reports
        .borrow()
        .iter()
        .map(|visibility| visibility.fraction)
        .collect()
}

/// Whether `a` and `b` agree to a billionth of a pixel on every edge.
fn close(a: Rect, b: Rect) -> bool {
    [
        (a.left(), b.left()),
        (a.top(), b.top()),
        (a.right(), b.right()),
        (a.bottom(), b.bottom()),
    ]
    .iter()
    .all(|(x, y)| (x - y).abs() < 1e-9)
}

fn thresholds(list: &[f64]) -> VisibilityThresholds {
    VisibilityThresholds::try_new(list).expect("a valid list")
}

/// A scroll view 200 by 100 at the window's top-left corner over `rows`
/// (boxes 200 wide), scrolled by `controller`.
fn list(controller: &ScrollController, rows: Vec<BoxedView>) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(
            SizedBox::new(200.0, 100.0).child(
                CustomScrollView::new(
                    rows.into_iter()
                        .map(|row| SliverToBoxAdapter::new().child(row).boxed())
                        .collect::<Vec<BoxedView>>(),
                )
                .controller(controller.clone()),
            ),
        )
        .boxed()
}

/// A row 40 tall under an 80 tall one in a viewport 100 tall: half of it
/// shows, then all of it, then a quarter, each fraction reported with the
/// part of the row the viewport leaves.
#[test]
fn a_visibility_observer_reports_the_fraction_a_viewport_leaves() {
    let reports = Reports::default();
    let controller = ScrollController::new();
    let mut t = Tester::mount(list(
        &controller,
        vec![
            SizedBox::new(200.0, 80.0).boxed(),
            Align::new(Alignment::TOP_LEFT)
                .child(
                    VisibilityObserver::new(recording(&reports), SizedBox::new(100.0, 40.0))
                        .thresholds(thresholds(&[0.0, 0.25, 0.5, 0.75, 1.0])),
                )
                .boxed(),
            SizedBox::new(200.0, 2000.0).boxed(),
        ],
    ));
    assert_eq!(fractions(&reports), [0.5], "the first frame");
    let first = reports.borrow()[0];
    assert!(
        close(first.visible_rect, Rect::from_ltrb(0.0, 80.0, 100.0, 100.0)),
        "{:?}",
        first.visible_rect
    );

    controller.jump_to(70.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&reports), [0.5, 1.0], "scrolled whole into view");
    let whole = reports.borrow()[1];
    assert!(
        close(whole.visible_rect, Rect::from_ltrb(0.0, 10.0, 100.0, 50.0)),
        "{:?}",
        whole.visible_rect
    );

    controller.jump_to(110.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&reports), [0.5, 1.0, 0.25], "scrolled mostly out");
    let quarter = reports.borrow()[2];
    assert!(
        close(quarter.visible_rect, Rect::from_ltrb(0.0, 0.0, 100.0, 10.0)),
        "{:?}",
        quarter.visible_rect
    );
    t.finish();
}

/// With the threshold one half, a scroll that moves the row in every frame
/// reports only the frames that take its fraction across one half: none of
/// the frames that keep it on one side, and none that move it about while
/// nothing of it shows.
#[test]
fn a_visibility_observer_reports_only_when_a_threshold_is_crossed() {
    let reports = Reports::default();
    let controller = ScrollController::new();
    let mut t = Tester::mount(list(
        &controller,
        vec![
            SizedBox::new(200.0, 80.0).boxed(),
            VisibilityObserver::new(recording(&reports), SizedBox::new(200.0, 40.0))
                .thresholds(thresholds(&[0.5]))
                .boxed(),
            SizedBox::new(200.0, 2000.0).boxed(),
        ],
    ));
    assert_eq!(fractions(&reports), [0.5], "the first frame");
    // 0.75, 1, 1, 0.5 (past the threshold, as the first frame), 0.25 (crossed),
    // 0 and the row out of the viewport (not past it, as the frame before).
    for offset in [10.0, 20.0, 45.0, 100.0, 110.0, 120.0, 200.0] {
        controller.jump_to(offset).expect("not during a build");
        t.pump();
    }
    assert_eq!(fractions(&reports), [0.5, 0.25]);

    controller.jump_to(0.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&reports), [0.5, 0.25, 0.5], "back past one half");
    t.pump();
    assert_eq!(reports.borrow().len(), 3, "a steady frame reports nothing");
    t.finish();
}

/// Two rows side by side, 40 below the bottom of a scroll view that paints
/// its whole column. The one observed with a margin of 40 at the bottom
/// reports half of it shown in the first frame, while the one observed
/// without a margin reports nothing shown; a scroll of 30 shows a quarter of
/// the rows, which the plain observer reports, and the one with the margin,
/// already past its threshold, does not.
#[test]
fn a_visibility_observer_with_a_margin_reports_before_its_subtree_shows() {
    let ahead = Reports::default();
    let plain = Reports::default();
    let controller = ScrollController::new();
    let mut t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            SizedBox::new(200.0, 100.0).child(
                SingleChildScrollView::new()
                    .child(Column::new((
                        SizedBox::new(200.0, 120.0),
                        Row::new((
                            VisibilityObserver::new(recording(&ahead), SizedBox::new(50.0, 40.0))
                                .margin(EdgeInsets::new(0.0, 0.0, 40.0, 0.0)),
                            VisibilityObserver::new(recording(&plain), SizedBox::new(50.0, 40.0)),
                        )),
                        SizedBox::new(200.0, 2000.0),
                    )))
                    .controller(controller.clone()),
            ),
        ),
    );
    assert_eq!(fractions(&ahead), [0.5], "the margin reaches half the row");
    let reached = ahead.borrow()[0];
    assert!(
        close(
            reached.visible_rect,
            Rect::from_ltrb(0.0, 120.0, 50.0, 140.0)
        ),
        "{:?}",
        reached.visible_rect
    );
    assert_eq!(fractions(&plain), [0.0], "nothing of the row shows");
    assert_eq!(plain.borrow()[0].visible_rect, Rect::ZERO);

    controller.jump_to(30.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&plain), [0.0, 0.25], "a quarter shows");
    assert_eq!(fractions(&ahead), [0.5], "already past its threshold");
    t.finish();
}

/// A shown child reports all of it, taken offstage it reports zero and an
/// empty rect, and put back it reports all of it again.
#[test]
fn a_visibility_observer_reports_zero_for_an_offstage_subtree() {
    let reports = Reports::default();
    let view = |offstage: bool| {
        Align::new(Alignment::TOP_LEFT).child(Offstage::new().offstage(offstage).child(
            VisibilityObserver::new(recording(&reports), SizedBox::new(20.0, 20.0)),
        ))
    };
    let mut t = Tester::mount(view(false));
    assert_eq!(fractions(&reports), [1.0]);

    t.replace_root(view(true));
    t.pump();
    assert_eq!(fractions(&reports), [1.0, 0.0], "offstage");
    let offstage = reports.borrow()[1];
    assert_eq!(offstage.visible_rect, Rect::ZERO);

    t.replace_root(view(false));
    t.pump();
    assert_eq!(fractions(&reports), [1.0, 0.0, 1.0], "shown again");
    t.finish();
}

/// A square 40 on a side, turned by an eighth of a turn about its centre at
/// (110, 50), under a clip 100 wide: the rectangle that covers the turned
/// square runs from 110 - 20√2 to 110 + 20√2, and the clip leaves the part
/// left of 100. The fraction is that of the covering rectangle, 0.323, not of
/// the turned square, whose corner left of 100 is 0.209 of it.
#[test]
fn a_visibility_observer_under_a_rotation_reports_its_bounding_fraction() {
    let reports = Reports::default();
    let mut t = Tester::mount(Align::new(Alignment::TOP_LEFT).child(ClipRect::new().child(
        SizedBox::new(100.0, 100.0).child(Align::new(Alignment::TOP_LEFT).child(
            Transform::translate(90.0, 30.0).child(
                Transform::rotation(std::f64::consts::FRAC_PI_4).child(VisibilityObserver::new(
                    recording(&reports),
                    SizedBox::new(40.0, 40.0),
                )),
            ),
        )),
    )));
    let half_diagonal = 20.0 * std::f64::consts::SQRT_2;
    let covering = 2.0 * half_diagonal;
    let expected = (100.0 - (110.0 - half_diagonal)) / covering;
    let reported = *reports.borrow().first().expect("the first frame reports");
    assert!(
        (reported.fraction - expected).abs() < 1e-9,
        "the covering rectangle's fraction {expected}, reported {}",
        reported.fraction
    );
    assert!(
        close(
            reported.visible_rect,
            Rect::from_ltrb(
                110.0 - half_diagonal,
                50.0 - half_diagonal,
                100.0,
                50.0 + half_diagonal
            )
        ),
        "{:?}",
        reported.visible_rect
    );
    t.pump();
    assert_eq!(reports.borrow().len(), 1);
    t.finish();
}

/// A row scrolled under a pinned header 40 tall: the header paints over
/// three quarters of it, which the clip leaves, so the fraction stays whole;
/// scrolled on until only its last 10 pixels are inside the viewport, all of
/// them under the header, it reports a quarter. The fraction says what is
/// not clipped away, never what is seen.
#[test]
fn a_visibility_observer_under_a_pinned_header_counts_what_the_header_paints_over() {
    let reports = Reports::default();
    let controller = ScrollController::new();
    let mut t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            SizedBox::new(200.0, 100.0).child(
                CustomScrollView::new(vec![
                    PinnedHeaderSliver::new(SizedBox::new(200.0, 40.0)).boxed(),
                    SliverToBoxAdapter::new()
                        .child(
                            VisibilityObserver::new(
                                recording(&reports),
                                SizedBox::new(200.0, 40.0),
                            )
                            .thresholds(thresholds(&[0.0, 0.5, 1.0])),
                        )
                        .boxed(),
                    SliverToBoxAdapter::new()
                        .child(SizedBox::new(200.0, 2000.0))
                        .boxed(),
                ])
                .controller(controller.clone()),
            ),
        ),
    );
    assert_eq!(fractions(&reports), [1.0], "below the header");

    controller.jump_to(30.0).expect("not during a build");
    t.pump();
    assert_eq!(
        fractions(&reports),
        [1.0],
        "the header paints over three quarters, which the clip leaves"
    );

    controller.jump_to(70.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&reports), [1.0, 0.25]);
    let under = reports.borrow()[1];
    assert!(
        close(under.visible_rect, Rect::from_ltrb(0.0, 0.0, 200.0, 10.0)),
        "{:?}",
        under.visible_rect
    );
    t.finish();
}

/// A list of thresholds is refused when it is empty, too long, or holds a
/// value outside `0.0 ..= 1.0`; a valid one, `MAX_LEN` long at most, is kept
/// ascending, each once.
#[test]
fn visibility_thresholds_refuse_an_invalid_list() {
    assert_eq!(
        VisibilityThresholds::try_new(&[]),
        Err(VisibilityThresholdsError::Empty)
    );
    let long = vec![0.5; VisibilityThresholds::MAX_LEN + 1];
    assert_eq!(
        VisibilityThresholds::try_new(&long),
        Err(VisibilityThresholdsError::TooMany {
            len: VisibilityThresholds::MAX_LEN + 1
        })
    );
    for threshold in [-0.1, 1.5, f64::INFINITY] {
        assert_eq!(
            VisibilityThresholds::try_new(&[0.0, threshold]),
            Err(VisibilityThresholdsError::OutOfRange { threshold })
        );
    }
    assert!(matches!(
        VisibilityThresholds::try_new(&[f64::NAN]),
        Err(VisibilityThresholdsError::OutOfRange { threshold }) if threshold.is_nan()
    ));
    assert_eq!(
        thresholds(&[1.0, 0.0, 0.5, 1.0]),
        thresholds(&[0.0, 0.5, 1.0]),
        "kept ascending, each once"
    );
    assert_eq!(VisibilityThresholds::default(), thresholds(&[0.0]));
    let full: Vec<f64> = (0..VisibilityThresholds::MAX_LEN)
        .map(|index| f64::from(u32::try_from(index).expect("a short list")) / 64.0)
        .collect();
    assert!(
        VisibilityThresholds::try_new(&full).is_ok(),
        "a list of exactly MAX_LEN is taken"
    );
}

/// Boxes flush with the clip around each, at offsets and sizes whose device
/// pixels at a ratio of 1.1 or 1.3 do not divide back exactly: each reports
/// itself whole, its threshold of one passed.
///
/// Red-check: take the fraction from the edges as computed (a box reads
/// 0.9999999999999999 and its threshold of one is not passed).
/// ```diff
/// src/observe/visibility.rs
/// -        let visible = flush(visible, bounds);
/// ```
#[test]
fn a_visibility_observer_flush_with_its_clip_is_whole_at_any_ratio() {
    let boxes = [
        (7.0, 0.0, 7.0, 3.0),
        (13.7, 3.3, 10.3, 7.7),
        (33.3, 1.1, 33.3, 11.1),
        (0.7, 2.9, 101.9, 13.7),
        (51.1, 0.3, 17.3, 9.9),
        (3.3, 5.5, 77.7, 21.1),
    ];
    for ratio in [1.1, 1.3] {
        let all: Vec<Reports> = boxes.iter().map(|_| Reports::default()).collect();
        let rows: Vec<BoxedView> = boxes
            .iter()
            .zip(&all)
            .map(|(&(left, top, width, height), reports)| {
                Padding::only(left, top, 0.0, 0.0)
                    .child(
                        ClipRect::new().child(
                            VisibilityObserver::new(
                                recording(reports),
                                SizedBox::new(width, height),
                            )
                            .thresholds(thresholds(&[1.0])),
                        ),
                    )
                    .boxed()
            })
            .collect();
        let t = Tester::mount_in(
            Align::new(Alignment::TOP_LEFT)
                .child(Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Start)),
            TestWindow::new(
                WindowSpec::new(400, 300)
                    .scale(DevicePixelRatio::try_new(ratio).expect("a valid ratio")),
            ),
        );
        for (reports, row) in all.iter().zip(&boxes) {
            assert_eq!(
                fractions(reports),
                [1.0],
                "at {ratio}: the box {row:?} flush with its clip is whole"
            );
        }
        t.finish();
    }
}

/// A box 100 on a side at (250, 150) in a window 300 by 200 with no clip
/// above it: the window leaves a quarter of it. The window grows to 400 by
/// 300 and the box, which did not move, is reported whole.
///
/// Red-check: leave the window out of the clip, or swap its width and
/// height (the box reads nothing shown).
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/leader_watch.rs
/// -        let window = Rect::from_origin_size(Point::ZERO, window);
/// +        let _ = window;
/// +        let window = Rect::from_ltrb(-1e9, -1e9, 1e9, 1e9);
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/leader_watch.rs
/// -        let window = Rect::from_origin_size(Point::ZERO, window);
/// +        let window = Rect::from_ltwh(0.0, 0.0, window.height, window.width);
/// ```
#[test]
fn a_visibility_observer_is_cut_by_the_window_and_hears_a_resize() {
    let reports = Reports::default();
    let mut t = Tester::mount_in(
        Align::new(Alignment::TOP_LEFT).child(
            Transform::translate(250.0, 150.0).child(
                VisibilityObserver::new(recording(&reports), SizedBox::new(100.0, 100.0))
                    .thresholds(thresholds(&[0.0, 0.25, 0.5, 1.0])),
            ),
        ),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    assert_eq!(fractions(&reports), [0.25], "the window's corner");
    assert!(
        close(
            reports.borrow()[0].visible_rect,
            Rect::from_ltrb(250.0, 150.0, 300.0, 200.0)
        ),
        "{:?}",
        reports.borrow()[0].visible_rect
    );
    t.resize(400, 300, NonZeroU32::new(1).expect("one frame"));
    assert_eq!(
        fractions(&reports),
        [0.25, 1.0],
        "the window grew around it"
    );
    t.finish();
}

/// The fraction a box 40 on a side at `at` inside a clip `side` on a side at
/// `inset` from the window's corner reports in its first frame, observed
/// with `margin`.
fn first_fraction(inset: f64, side: f64, at: (f64, f64), margin: EdgeInsets) -> f64 {
    let reports = Reports::default();
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            Padding::all(inset).child(
                ClipRect::new().child(
                    SizedBox::new(side, side).child(
                        Align::new(Alignment::TOP_LEFT).child(
                            Transform::translate(at.0, at.1).child(
                                VisibilityObserver::new(
                                    recording(&reports),
                                    SizedBox::new(40.0, 40.0),
                                )
                                .margin(margin),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    );
    let first = fractions(&reports);
    t.finish();
    assert_eq!(first.len(), 1, "one report in the first frame: {first:?}");
    first[0]
}

/// A margin grows the clip on the edge it names: a box past each edge by 10
/// to 50 is half reached by a margin of 30 on that edge. A negative margin
/// shrinks the clip, past nothing to nothing; an inset that is not finite
/// counts as zero.
///
/// Red-check: flip the sign of any one edge's inset, or take an infinite
/// inset as it is.
/// ```diff
/// src/observe/visibility.rs
/// -        edge(clip.left() - margin.left),
/// +        edge(clip.left() + margin.left),
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        edge(clip.top() - margin.top),
/// +        edge(clip.top() + margin.top),
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        edge(clip.right() + margin.right),
/// +        edge(clip.right() - margin.right),
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        edge(clip.bottom() + margin.bottom),
/// +        edge(clip.bottom() - margin.bottom),
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        self.margin = margin.map(|&inset| if inset.is_finite() { inset } else { 0.0 });
/// +        self.margin = margin;
/// ```
#[test]
fn a_visibility_observer_margin_grows_each_edge() {
    let cases: [(&str, (f64, f64), EdgeInsets, f64); 8] = [
        ("right", (110.0, 30.0), EdgeInsets::only_right(30.0), 0.5),
        ("left", (-50.0, 30.0), EdgeInsets::only_left(30.0), 0.5),
        ("top", (30.0, -50.0), EdgeInsets::only_top(30.0), 0.5),
        ("bottom", (30.0, 110.0), EdgeInsets::only_bottom(30.0), 0.5),
        ("shrinks", (30.0, 30.0), EdgeInsets::all(-40.0), 0.25),
        (
            "shrinks past nothing",
            (30.0, 30.0),
            EdgeInsets::all(-60.0),
            0.0,
        ),
        (
            "infinite",
            (110.0, 30.0),
            EdgeInsets::only_right(f64::INFINITY),
            0.0,
        ),
        ("NaN", (110.0, 30.0), EdgeInsets::only_right(f64::NAN), 0.0),
    ];
    for (case, at, margin, expected) in cases {
        let fraction = first_fraction(100.0, 100.0, at, margin);
        assert!(
            (fraction - expected).abs() < 1e-9,
            "{case}: {expected}, read {fraction}"
        );
    }
}

/// Clips that leave nothing are not grown: a box at (10, 10) under a clip of
/// no area at (30, 30) reports nothing shown with a margin of 50, which
/// grown from the window's corner would reach all of it.
///
/// Red-check: grow a clip that leaves nothing.
/// ```diff
/// src/observe/visibility.rs
/// -    if clip.is_empty() {
/// +    if false {
/// ```
#[test]
fn a_visibility_observer_margin_never_grows_a_clip_that_leaves_nothing() {
    let reports = Reports::default();
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            ClipRect::new()
                .clipper(Rect::from_ltrb(30.0, 30.0, 30.0, 30.0))
                .child(
                    SizedBox::new(100.0, 100.0).child(
                        Align::new(Alignment::TOP_LEFT).child(
                            Transform::translate(10.0, 10.0).child(
                                VisibilityObserver::new(
                                    recording(&reports),
                                    SizedBox::new(40.0, 40.0),
                                )
                                .margin(EdgeInsets::all(50.0)),
                            ),
                        ),
                    ),
                ),
        ),
    );
    assert_eq!(fractions(&reports), [0.0]);
    t.finish();
}

/// A box of no area along either axis reports nothing shown in its first
/// frame, and a box under a pixel along both reports whole.
///
/// Red-check: refuse a box under a pixel, or take a box of no height (its
/// fraction is not a number).
/// ```diff
/// src/observe/visibility.rs
/// -        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
/// +        if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
/// +        if !(width.is_finite() && height.is_finite() && width > 0.0) {
/// ```
#[test]
fn a_box_of_no_area_reports_zero_and_one_under_a_pixel_whole() {
    for (size, expected) in [((0.0, 40.0), 0.0), ((40.0, 0.0), 0.0), ((0.5, 0.25), 1.0)] {
        let reports = Reports::default();
        let t = Tester::mount(
            Align::new(Alignment::TOP_LEFT).child(VisibilityObserver::new(
                recording(&reports),
                SizedBox::new(size.0, size.1),
            )),
        );
        assert_eq!(fractions(&reports), [expected], "a box of {size:?}");
        t.finish();
    }
}

/// A box under a clip a perspective puts partly behind the eye reports
/// nothing shown, never whole as if unclipped.
///
/// Red-check: read an unmappable clip as no clip (the box reports whole).
/// ```diff
/// /crates/flui-layer/src/scene/geometry/followers.rs
/// -                    let on_surface = clip_on_surface(&ctm, rect)?;
/// +                    let Some(on_surface) = clip_on_surface(&ctm, rect) else {
/// +                        continue;
/// +                    };
/// ```
#[test]
fn a_visibility_observer_under_a_clip_behind_the_eye_reports_zero() {
    let reports = Reports::default();
    // w = 1 + x / 100: at or behind the eye left of x = -100.
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.01;
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            Transform::new(perspective).child(
                ClipRect::new()
                    .clipper(Rect::from_ltrb(-200.0, 0.0, 100.0, 100.0))
                    .child(VisibilityObserver::new(
                        recording(&reports),
                        SizedBox::new(40.0, 40.0),
                    )),
            ),
        ),
    );
    assert_eq!(fractions(&reports), [0.0]);
    t.finish();
}

/// A box 60 by 20 turned by 0.3 about its own top-left corner at (100, 100)
/// under a clip 150 by 120: the fraction is that of the rect over its turned
/// corners, which a turn the other way, or the box's sides swapped, would
/// place elsewhere.
#[test]
fn a_visibility_observer_under_an_asymmetric_rotation_reports_its_bounding_fraction() {
    let reports = Reports::default();
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            ClipRect::new()
                .clipper(Rect::from_ltrb(0.0, 0.0, 150.0, 120.0))
                .child(
                    SizedBox::new(300.0, 300.0).child(Align::new(Alignment::TOP_LEFT).child(
                        Padding::only(100.0, 100.0, 0.0, 0.0).child(
                            Transform::new(Matrix4::rotation_z(0.3)).child(
                                VisibilityObserver::new(
                                    recording(&reports),
                                    SizedBox::new(60.0, 20.0),
                                ),
                            ),
                        ),
                    )),
                ),
        ),
    );
    let (sin, cos) = 0.3_f64.sin_cos();
    let bounds = Rect::from_ltrb(
        100.0 - 20.0 * sin,
        100.0,
        100.0 + 60.0 * cos,
        100.0 + 60.0 * sin + 20.0 * cos,
    );
    let visible = Rect::from_ltrb(bounds.left(), 100.0, 150.0, 120.0);
    let expected = (visible.width() / bounds.width()) * (visible.height() / bounds.height());
    let reported = *reports.borrow().first().expect("the first frame reports");
    assert!(
        (reported.fraction - expected).abs() < 1e-9,
        "the covering rectangle's fraction {expected}, reported {}",
        reported.fraction
    );
    assert!(
        close(reported.visible_rect, visible),
        "{:?}",
        reported.visible_rect
    );
    t.finish();
}

/// The observed box in `first_fraction`'s scene, 40 on a side at (30, 110)
/// under a clip 100 on a side, with `margin`, `thresholds` and `child`.
fn below_the_clip(
    reports: &Reports,
    margin: EdgeInsets,
    thresholds: VisibilityThresholds,
    child: SizedBox,
) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(
            Padding::all(100.0).child(
                ClipRect::new().child(
                    SizedBox::new(100.0, 100.0).child(
                        Align::new(Alignment::TOP_LEFT).child(
                            Transform::translate(30.0, 90.0).child(
                                VisibilityObserver::new(recording(reports), child)
                                    .margin(margin)
                                    .thresholds(thresholds),
                            ),
                        ),
                    ),
                ),
            ),
        )
        .boxed()
}

/// A rebuild that grows the margin of an observer whose box stays put is
/// read after that frame: the box, a quarter shown, is reported half
/// reached once the margin reaches 10 past the clip.
///
/// Red-check: keep the margin without reading the box again (no report
/// until the box moves, which it never does).
/// ```diff
/// src/observe/visibility.rs
/// -                    outbox.call(move || observation.queue_report());
/// +                    let _ = observation;
/// ```
#[test]
fn a_rebuilt_margin_is_read_for_a_box_that_stays() {
    let reports = Reports::default();
    let quarters = thresholds(&[0.0, 0.25, 0.5, 0.75, 1.0]);
    let mut t = Tester::mount(below_the_clip(
        &reports,
        EdgeInsets::ZERO,
        quarters.clone(),
        SizedBox::new(40.0, 40.0),
    ));
    assert_eq!(fractions(&reports), [0.25]);
    t.replace_root(below_the_clip(
        &reports,
        EdgeInsets::only_bottom(10.0),
        quarters,
        SizedBox::new(40.0, 40.0),
    ));
    t.pump();
    assert_eq!(fractions(&reports), [0.25, 0.5], "the margin reaches half");
    t.pump();
    assert_eq!(reports.borrow().len(), 2, "a steady frame reports nothing");
    t.replace_root(below_the_clip(
        &reports,
        EdgeInsets::only_bottom(20.0),
        thresholds(&[0.0, 0.25, 0.5, 0.75, 1.0]),
        SizedBox::new(40.0, 40.0),
    ));
    t.pump();
    assert_eq!(
        fractions(&reports),
        [0.25, 0.5, 0.75],
        "a second rebuilt margin is read too"
    );
    t.finish();
}

/// A box scrolled from half shown to nine tenths shown crosses none of the
/// observer's thresholds and reports nothing; a rebuild whose thresholds
/// put the two on different sides reports nine tenths after that frame. A
/// rebuild with another callback reports to it, and the first hears no more.
///
/// Red-check: keep the old thresholds' side, or call the first callback.
/// ```diff
/// src/observe/visibility.rs
/// -                configuration.thresholds = new_view.thresholds.clone();
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -                outbox.release(std::mem::replace(&mut configuration.on_change, latest));
/// +                outbox.release(latest);
/// ```
#[test]
fn a_rebuilt_observer_reports_its_latest_thresholds_to_its_latest_callback() {
    let first = Reports::default();
    let latest = Reports::default();
    let controller = ScrollController::new();
    let view = |reports: &Reports, levels: &[f64]| {
        list(
            &controller,
            vec![
                SizedBox::new(200.0, 80.0).boxed(),
                VisibilityObserver::new(recording(reports), SizedBox::new(200.0, 40.0))
                    .thresholds(thresholds(levels))
                    .boxed(),
                SizedBox::new(200.0, 2000.0).boxed(),
            ],
        )
    };
    let mut t = Tester::mount(view(&first, &[0.0]));
    assert_eq!(fractions(&first), [0.5]);
    controller.jump_to(16.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&first), [0.5], "no threshold crossed");

    t.replace_root(view(&first, &[0.0, 0.75]));
    t.pump();
    let reported = fractions(&first);
    assert_eq!(
        reported.len(),
        2,
        "the new thresholds are crossed: {reported:?}"
    );
    assert!((reported[1] - 0.9).abs() < 1e-9, "{reported:?}");

    t.replace_root(view(&latest, &[0.0, 0.75]));
    t.pump();
    controller.jump_to(200.0).expect("not during a build");
    t.pump();
    assert_eq!(fractions(&latest), [0.0], "the latest callback hears it");
    assert_eq!(first.borrow().len(), 2, "the first hears no more");
    t.finish();
}

/// A rebuild with another child observes it: a box a quarter shown replaced
/// by one a fourth as tall is reported whole.
///
/// Red-check: keep the first child.
/// ```diff
/// src/observe/visibility.rs
/// -        self.child = new_view.child.clone();
/// ```
#[test]
fn a_rebuilt_observer_observes_its_new_child() {
    let reports = Reports::default();
    let ends = thresholds(&[0.0, 1.0]);
    let mut t = Tester::mount(below_the_clip(
        &reports,
        EdgeInsets::ZERO,
        ends.clone(),
        SizedBox::new(40.0, 40.0),
    ));
    assert_eq!(fractions(&reports), [0.25]);
    t.replace_root(below_the_clip(
        &reports,
        EdgeInsets::ZERO,
        ends,
        SizedBox::new(40.0, 10.0),
    ));
    t.pump();
    assert_eq!(fractions(&reports), [0.25, 1.0]);
    t.finish();
}

/// Counts its drops: held by a callback, it shows when the callback's
/// captures are released.
struct Dropped(Rc<Cell<u32>>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// An observer removed in the frame that would have shown its box runs no
/// callback then or later, and its callback's captures are released.
#[test]
fn a_disposed_visibility_observer_runs_no_callback() {
    let reports = Reports::default();
    let drops = Rc::new(Cell::new(0));
    let view = |shown: bool, top: f64| {
        let observer = shown.then(|| {
            let held = Dropped(Rc::clone(&drops));
            let reports = Rc::clone(&reports);
            VisibilityObserver::new(
                move |_ctx, visibility| {
                    let _held = &held;
                    reports.borrow_mut().push(visibility);
                },
                SizedBox::new(20.0, 20.0),
            )
            .boxed()
        });
        Align::new(Alignment::TOP_LEFT).child(ClipRect::new().child(
            SizedBox::new(100.0, 100.0).child(Column::new((
                SizedBox::new(10.0, top).boxed(),
                observer.unwrap_or_else(|| SizedBox::shrink().boxed()),
            ))),
        ))
    };
    let mut t = Tester::mount(view(true, 90.0));
    assert_eq!(fractions(&reports), [0.5]);
    let held_while_shown = drops.get();

    t.replace_root(view(false, 0.0));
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

/// Two observers of rows side by side in a list, the first of which panics
/// while `panics` is set; the reports of each.
struct TwoObservers {
    tester: Tester,
    controller: ScrollController,
    panics: Rc<Cell<bool>>,
    first: Reports,
    second: Reports,
}

fn two_observers() -> TwoObservers {
    let panics = Rc::new(Cell::new(false));
    let first = Reports::default();
    let second = Reports::default();
    let failing = {
        let first = Rc::clone(&first);
        let panics = Rc::clone(&panics);
        move |_ctx: &mut EventContext<'_>, visibility: ObservedVisibility| {
            first.borrow_mut().push(visibility);
            assert!(!panics.get(), "observer failure");
        }
    };
    let controller = ScrollController::new();
    let tester = Tester::mount(list(
        &controller,
        vec![
            SizedBox::new(200.0, 80.0).boxed(),
            Row::new((
                VisibilityObserver::new(failing, SizedBox::new(100.0, 40.0))
                    .thresholds(thresholds(&[0.5])),
                VisibilityObserver::new(recording(&second), SizedBox::new(100.0, 40.0))
                    .thresholds(thresholds(&[0.5])),
            ))
            .boxed(),
            SizedBox::new(200.0, 2000.0).boxed(),
        ],
    ));
    TwoObservers {
        tester,
        controller,
        panics,
        first,
        second,
    }
}

/// The first observer's callback panics in the frame that scrolls both
/// rows across one half: the frame raises it, the second's report runs in
/// the next frame, the change the first panicked on is not delivered again,
/// and the next crossing reaches both.
#[test]
fn a_visibility_observer_that_panicked_reports_its_next_crossing() {
    let mut two = two_observers();
    assert_eq!(
        (fractions(&two.first), fractions(&two.second)),
        (vec![0.5], vec![0.5])
    );
    two.panics.set(true);
    two.controller.jump_to(110.0).expect("not during a build");
    let raised = catch(|| two.tester.pump()).expect_err("the callback's panic is resumed");
    assert!(
        format!("{raised:?}").contains("observer failure"),
        "the frame raised the callback's panic: {raised:?}"
    );
    two.panics.set(false);
    assert_eq!(
        fractions(&two.first),
        [0.5, 0.25],
        "premise: the first was called"
    );
    two.tester.pump();
    assert_eq!(
        fractions(&two.second),
        [0.5, 0.25],
        "the second's report ran"
    );
    two.tester.pump();
    assert_eq!(
        fractions(&two.first),
        [0.5, 0.25],
        "the change it panicked on is not repeated"
    );

    two.controller.jump_to(0.0).expect("not during a build");
    two.tester.pump();
    assert_eq!(fractions(&two.first), [0.5, 0.25, 0.5]);
    assert_eq!(fractions(&two.second), [0.5, 0.25, 0.5]);
    two.tester
        .finish_unchecked("a frame of the test raised a panic on purpose");
}

/// An observer whose callback writes the fraction it hears to
/// a signal its parent reads, and the values each build read.
#[derive(Clone, StatefulView)]
struct Writes {
    shown: SharedSignal<f64>,
    built: Rc<RefCell<Vec<f64>>>,
    controller: ScrollController,
}

struct WritesState {
    shown: Signal<f64>,
}

impl StatefulView for Writes {
    type State = WritesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WritesState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Writes> for WritesState {
    fn build(&self, view: &Writes, ctx: &dyn BuildContext) -> impl IntoView {
        view.built.borrow_mut().push(self.shown.get(ctx));
        let shown = self.shown;
        list(
            &view.controller,
            vec![
                SizedBox::new(200.0, 80.0).boxed(),
                VisibilityObserver::new(
                    move |ctx, visibility| {
                        shown
                            .set(ctx, visibility.fraction)
                            .expect("written after the frame");
                    },
                    SizedBox::new(200.0, 40.0),
                )
                .thresholds(thresholds(&[0.0, 1.0]))
                .boxed(),
                SizedBox::new(200.0, 2000.0).boxed(),
            ],
        )
    }
}

/// A callback writes a signal its parent reads: the write is built in the
/// next frame.
#[test]
fn a_visibility_observer_callback_writes_a_signal() {
    let shown = SharedSignal::new(0.0_f64);
    let built = Rc::new(RefCell::new(Vec::new()));
    let controller = ScrollController::new();
    let mut t = Tester::mount(Writes {
        shown: shown.clone(),
        built: Rc::clone(&built),
        controller: controller.clone(),
    });
    t.settle();
    assert_eq!(shown.value(), 0.5);
    assert_eq!(built.borrow().last(), Some(&0.5), "built with the write");

    controller.jump_to(70.0).expect("not during a build");
    t.settle();
    assert_eq!(shown.value(), 1.0);
    assert_eq!(built.borrow().last(), Some(&1.0));
    t.finish();
}

/// The first report of a box of `size` at `at` under a clip of `clip` from
/// the window's corner, at one device pixel per logical pixel, where every
/// edge reaches the window exactly.
fn first_report(clip: Rect, at: (f64, f64), size: (f64, f64)) -> ObservedVisibility {
    let reports = Reports::default();
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(
            ClipRect::new().clipper(clip).child(
                SizedBox::new(300.0, 300.0).child(
                    Align::new(Alignment::TOP_LEFT).child(
                        Transform::translate(at.0, at.1).child(
                            VisibilityObserver::new(
                                recording(&reports),
                                SizedBox::new(size.0, size.1),
                            )
                            .thresholds(thresholds(&[0.0, 1.0])),
                        ),
                    ),
                ),
            ),
        ),
    );
    let first = reports.borrow().clone();
    t.finish();
    let [report] = first.as_slice() else {
        panic!("one report in the first frame: {first:?}");
    };
    *report
}

/// An edge of the clip within a billionth of a pixel (or of its place, past
/// one pixel) of the box's own edge is that edge: inside it, the box reads
/// whole; past its far edge, the box reads nothing, `Rect::ZERO`, as it does
/// when the two only touch. An edge farther off cuts the box. Each pair
/// stands on the bound a mutation of the tolerance moves: exactly a
/// billionth from zero, a billionth and a fifth at half a pixel, and a pair
/// a billionth of the larger place apart but more than a billionth of the
/// smaller.
///
/// Red-check: compare with `<`, scale the tolerance by the smaller place or
/// by none below a pixel, or move an edge onto the near side alone (a box
/// that meets its clip within rounding reads a sliver).
/// ```diff
/// src/observe/visibility.rs
/// -        (edge - bound).abs() <= FLUSH * edge.abs().max(bound.abs()).max(1.0)
/// +        (edge - bound).abs() < FLUSH * edge.abs().max(bound.abs()).max(1.0)
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        (edge - bound).abs() <= FLUSH * edge.abs().max(bound.abs()).max(1.0)
/// +        (edge - bound).abs() <= FLUSH * edge.abs().min(bound.abs()).max(1.0)
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        (edge - bound).abs() <= FLUSH * edge.abs().max(bound.abs()).max(1.0)
/// +        (edge - bound).abs() <= FLUSH * edge.abs().max(bound.abs())
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        } else if near(edge, opposite) {
/// +        } else if false {
/// ```
#[test]
fn a_clip_edge_within_rounding_of_the_box_is_its_edge() {
    let whole = |visibility: ObservedVisibility| visibility.fraction == 1.0;
    let cut =
        |visibility: ObservedVisibility| visibility.fraction > 0.0 && visibility.fraction < 1.0;
    let nothing = |visibility: ObservedVisibility| {
        visibility.fraction == 0.0 && visibility.visible_rect == Rect::ZERO
    };
    type Case = (
        &'static str,
        Rect,
        (f64, f64),
        (f64, f64),
        fn(ObservedVisibility) -> bool,
    );
    let cases: [Case; 9] = [
        (
            "a billionth inside, at zero",
            Rect::from_ltrb(1e-9, 0.0, 300.0, 300.0),
            (0.0, 0.0),
            (40.0, 40.0),
            whole,
        ),
        (
            "two billionths inside, at zero",
            Rect::from_ltrb(2e-9, 0.0, 300.0, 300.0),
            (0.0, 0.0),
            (40.0, 40.0),
            cut,
        ),
        (
            "1.2 billionths inside, at half a pixel",
            Rect::from_ltrb(0.5 + 1.2e-9, 0.0, 300.0, 300.0),
            (0.5, 0.0),
            (40.0, 40.0),
            cut,
        ),
        (
            "a billionth of the larger place inside",
            Rect::from_ltrb(0.0, 0.0, 170.004_824_274_427_76, 300.0),
            (130.004_824_444_432_6, 0.0),
            (40.0, 40.0),
            whole,
        ),
        (
            "touching below",
            Rect::from_ltrb(0.0, 0.0, 300.0, 40.0),
            (0.0, 40.0),
            (40.0, 40.0),
            nothing,
        ),
        (
            "a billionth over, below",
            Rect::from_ltrb(0.0, 0.0, 300.0, 40.0),
            (0.0, 40.0 - 1e-9),
            (40.0, 40.0),
            nothing,
        ),
        (
            "a ten-millionth over, below",
            Rect::from_ltrb(0.0, 0.0, 300.0, 40.0),
            (0.0, 40.0 - 1e-7),
            (40.0, 40.0),
            cut,
        ),
        (
            "a billionth over, beside",
            Rect::from_ltrb(0.0, 0.0, 40.0, 300.0),
            (40.0 - 1e-9, 0.0),
            (40.0, 40.0),
            nothing,
        ),
        (
            "a billionth over, above",
            Rect::from_ltrb(0.0, 40.0, 300.0, 300.0),
            (0.0, 1e-9),
            (40.0, 40.0),
            nothing,
        ),
    ];
    for (case, clip, at, size, expected) in cases {
        let report = first_report(clip, at, size);
        assert!(expected(report), "{case}: {report:?}");
    }
}

/// An observer that starts offstage is never painted: a rebuild with a new
/// margin, which reads its child again after that frame, reports nothing.
/// Shown, it reports.
///
/// Red-check: read a child no frame has painted as one that left (a rebuild
/// reports zero before the first paint).
/// ```diff
/// src/observe/visibility.rs
/// -            if geometry.is_none() && last.is_none() {
/// +            if false {
/// ```
#[test]
fn an_observer_never_painted_reports_nothing_when_rebuilt() {
    let reports = Reports::default();
    let view = |offstage: bool, margin: f64| {
        Align::new(Alignment::TOP_LEFT).child(
            Offstage::new().offstage(offstage).child(
                VisibilityObserver::new(recording(&reports), SizedBox::new(20.0, 20.0))
                    .margin(EdgeInsets::all(margin)),
            ),
        )
    };
    let mut t = Tester::mount(view(true, 0.0));
    assert!(reports.borrow().is_empty(), "never painted");
    t.replace_root(view(true, 10.0));
    t.pump();
    assert!(
        reports.borrow().is_empty(),
        "a rebuilt margin reads a child never painted as nothing: {:?}",
        fractions(&reports)
    );
    t.replace_root(view(false, 10.0));
    t.pump();
    assert_eq!(fractions(&reports), [1.0], "painted, it reports");
    t.finish();
}

/// A box under a perspective whose `w` depends on both coordinates, with
/// every corner in front of the eye, is bounded by the rect over its
/// corners each divided by its own `w`, at one device pixel per logical
/// pixel and at a ratio of one and a half.
///
/// Red-check: read an entry of the matrix in another's place, multiply by
/// `w`, or flip a sign.
/// ```diff
/// src/observe/visibility.rs
/// -        let px = (m[0] * x + m[4] * y + m[12]) / w;
/// +        let px = (m[0] * x + m[1] * y + m[12]) / w;
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        let px = (m[0] * x + m[4] * y + m[12]) / w;
/// +        let px = (m[0] * x + m[4] * y + m[12]) * w;
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        let px = (m[0] * x + m[4] * y + m[12]) / w;
/// +        let px = (m[0] * x + m[4] * y - m[12]) / w;
/// ```
#[test]
fn a_visibility_observer_under_a_perspective_is_bounded_by_its_projected_corners() {
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[0] = 1.5;
    perspective.m[1] = 0.2;
    perspective.m[3] = 0.002;
    perspective.m[4] = 0.3;
    perspective.m[5] = 0.8;
    perspective.m[7] = 0.004;
    perspective.m[12] = 70.0;
    perspective.m[13] = 50.0;
    perspective.m[15] = 1.25;
    let corners = [(0.0, 0.0), (60.0, 0.0), (0.0, 30.0), (60.0, 30.0)]
        .map(|(x, y)| perspective.transform_point(x, y));
    let expected = Rect::from_ltrb(
        corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min),
        corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min),
        corners
            .iter()
            .map(|c| c.0)
            .fold(f64::NEG_INFINITY, f64::max),
        corners
            .iter()
            .map(|c| c.1)
            .fold(f64::NEG_INFINITY, f64::max),
    );
    for ratio in [1.0, 1.5] {
        let reports = Reports::default();
        let t = Tester::mount_in(
            Align::new(Alignment::TOP_LEFT).child(Transform::new(perspective).child(
                VisibilityObserver::new(recording(&reports), SizedBox::new(60.0, 30.0)),
            )),
            TestWindow::new(
                WindowSpec::new(400, 300)
                    .scale(DevicePixelRatio::try_new(ratio).expect("a valid ratio")),
            ),
        );
        let reported = *reports.borrow().first().expect("the first frame reports");
        t.finish();
        assert!(
            reported.fraction == 1.0 && close(reported.visible_rect, expected),
            "at {ratio}: the box covers {expected:?}, read {reported:?}"
        );
    }
}

/// A box with a corner behind the eye of a perspective reports nothing
/// shown, never the rect over its corners as they divide: the corners in
/// front of the eye stand at (300, 100) and (300, 140), those behind it
/// reflected past them.
///
/// Red-check: let a corner behind the eye through (the box reads part of
/// it shown).
/// ```diff
/// src/observe/visibility.rs
/// -        if !w.is_finite() || w <= 0.0 {
/// +        if !w.is_finite() {
/// ```
#[test]
fn a_visibility_observer_with_a_corner_behind_the_eye_reports_zero() {
    // w = 1 - x / 100: behind the eye right of x = 100.
    let mut behind = Matrix4::translation(300.0, 100.0, 0.0);
    behind.m[3] = -0.01;
    let reports = Reports::default();
    let t = Tester::mount(
        Align::new(Alignment::TOP_LEFT).child(Transform::new(behind).child(
            VisibilityObserver::new(recording(&reports), SizedBox::new(200.0, 40.0)),
        )),
    );
    assert_eq!(fractions(&reports), [0.0]);
    t.finish();
}

/// The margin grows what the window leaves past the window's own edge: a box
/// 10 below a window 300 by 200, with no other clip, is half reached by a
/// margin of 30 below.
///
/// Red-check: cut the grown clip by the clip it grew from, here the window.
/// ```diff
/// src/observe/visibility.rs
/// +    let grown = grown.intersect(&clip).unwrap_or(Rect::ZERO);
///      (grown.left() < grown.right() && grown.top() < grown.bottom()).then_some(grown)
/// ```
#[test]
fn a_visibility_observer_margin_reaches_past_the_window() {
    let reports = Reports::default();
    let t = Tester::mount_in(
        Align::new(Alignment::TOP_LEFT).child(
            Transform::translate(0.0, 210.0).child(
                VisibilityObserver::new(recording(&reports), SizedBox::new(40.0, 40.0))
                    .margin(EdgeInsets::only_bottom(30.0))
                    .thresholds(thresholds(&[0.0, 0.5])),
            ),
        ),
        TestWindow::new(WindowSpec::new(300, 200)),
    );
    assert_eq!(fractions(&reports), [0.5]);
    t.finish();
}

/// The length of the post-frame lane each build reads, in order: built
/// as an observer's child, after the observer took its rebuild, it shows
/// whether that rebuild queued a report.
#[derive(Clone, StatefulView)]
struct LaneLength {
    read: Rc<RefCell<Vec<usize>>>,
}

struct LaneLengthState {
    lane: Option<flui_scheduler::PostFrameHandle>,
}

impl StatefulView for LaneLength {
    type State = LaneLengthState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        LaneLengthState {
            lane: ctx.post_frame_handle(),
        }
    }
}

impl ViewState<LaneLength> for LaneLengthState {
    fn build(&self, view: &LaneLength, _ctx: &dyn BuildContext) -> impl IntoView {
        let lane = self
            .lane
            .as_ref()
            .expect("a mounted view has a post-frame lane");
        view.read.borrow_mut().push(lane.pending_len());
        SizedBox::new(40.0, 40.0)
    }
}

/// A margin that is not finite counts as zero, and a rebuild with it again
/// is no change of margin: it queues no report, while a rebuild with
/// another margin queues one. A box that meets its clip is not reached by
/// it.
///
/// Red-check: hold the margin as given (a NaN never equals itself, so each
/// rebuild queues a report), or take a margin that is not finite as a
/// pixel.
/// ```diff
/// src/observe/visibility.rs
/// -        self.margin = margin.map(|&inset| if inset.is_finite() { inset } else { 0.0 });
/// +        self.margin = margin;
/// ```
/// ```diff
/// src/observe/visibility.rs
/// -        self.margin = margin.map(|&inset| if inset.is_finite() { inset } else { 0.0 });
/// +        self.margin = margin.map(|&inset| if inset.is_finite() { inset } else { 1.0 });
/// ```
#[test]
fn a_margin_that_is_not_finite_is_zero_and_no_change_on_a_rebuild() {
    let reports = Reports::default();
    let read = Rc::new(RefCell::new(Vec::new()));
    let view = |margin: EdgeInsets| {
        Align::new(Alignment::TOP_LEFT).child(
            ClipRect::new()
                .clipper(Rect::from_ltrb(0.0, 0.0, 100.0, 40.0))
                .child(
                    SizedBox::new(100.0, 100.0).child(
                        Align::new(Alignment::TOP_LEFT).child(
                            Transform::translate(0.0, 40.0).child(
                                VisibilityObserver::new(
                                    recording(&reports),
                                    LaneLength {
                                        read: Rc::clone(&read),
                                    },
                                )
                                .margin(margin),
                            ),
                        ),
                    ),
                ),
        )
    };
    let not_finite = EdgeInsets::new(f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::NAN);
    let mut t = Tester::mount(view(not_finite));
    assert_eq!(fractions(&reports), [0.0], "the margin is zero");
    for _ in 0..2 {
        t.replace_root(view(not_finite));
        t.pump();
    }
    t.replace_root(view(EdgeInsets::only_top(5.0)));
    t.pump();
    let read = read.borrow().clone();
    let [.., again, last, changed] = read.as_slice() else {
        panic!("a reading per build: {read:?}");
    };
    assert_eq!(
        again, last,
        "a rebuild with the same margin queues nothing: {read:?}"
    );
    assert_eq!(
        *changed,
        last + 1,
        "another margin queues one report: {read:?}"
    );
    t.finish();
}

/// An observer's `Debug` names it, its thresholds and its margin.
#[test]
fn a_visibility_observer_debugs_its_configuration() {
    let observer = VisibilityObserver::new(|_ctx, _visibility| {}, SizedBox::new(1.0, 1.0))
        .margin(EdgeInsets::all(2.0));
    let shown = format!("{observer:?}");
    assert!(
        shown.starts_with("VisibilityObserver {")
            && shown.contains("thresholds: VisibilityThresholds([0.0])")
            && shown.contains("margin: "),
        "{shown}"
    );
}
