//! `VisibilityObserver` mounted as an application mounts it: it reports the
//! fraction of its child the clips above it leave in the window, once after
//! the first frame and after each frame that moves the fraction across one of
//! its thresholds. The clip and transform its leader watch reads are pinned by
//! `flui-rendering`'s `leader_watch` tests.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::{EdgeInsets, Rect};
use flui_painting::Alignment;
use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Align, ClipRect, Column, CustomScrollView, ObservedVisibility, Offstage, PinnedHeaderSliver,
    Row, ScrollController, ScrollView, SingleChildScrollView, SizedBox, SliverToBoxAdapter,
    Transform, VisibilityObserver, VisibilityThresholds, VisibilityThresholdsError,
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
/// value outside `0.0 ..= 1.0`; a valid one is kept ascending, each once.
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
        thresholds(&[1.0, 0.0, 0.5, 1.0]).as_slice(),
        [0.0, 0.5, 1.0]
    );
    assert_eq!(VisibilityThresholds::default().as_slice(), [0.0]);
}
