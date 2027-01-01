//! Wiring of the single-child layout widgets: each option a widget takes reaches its
//! render object and places the child where that render object's rule puts it. The
//! rules themselves are pinned by the render objects' tables in `flui-objects`
//! (`tests/harness/layout_geometry.rs`); a row here sets one option to a value that
//! differs from its default and reads where the leaf lands.

use crate::common::boxes_under_fixture;
use flui_foundation::geometry::{Axis, EdgeInsets, Offset, Size};
use flui_objects::{RenderFractionalTranslation, RenderTransform};
use flui_painting::{Alignment, BoxFit};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::IntoView;
use flui_widgets::{
    Align, AspectRatio, Center, ConstrainedBox, FittedBox, FractionalTranslation,
    FractionallySizedBox, LimitedBox, Padding, RotatedBox, SizedBox, Transform, UnconstrainedBox,
};

/// `view` under tight 100 × 100 constraints.
fn tight(view: impl IntoView) -> Constrain {
    Constrain::tight(Size::new(100.0, 100.0)).child(view)
}

/// `view` under loose 100 × 100 constraints.
fn loose(view: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(100.0, 100.0)).child(view)
}

/// The 40 × 20 leaf every row places.
fn leaf() -> SizedBox {
    SizedBox::new(40.0, 20.0)
}

/// Where the innermost box's top-left and bottom-right corners are painted in the
/// window, through every layout offset and paint transform above it.
fn leaf_corners(fixture: Constrain) -> [(f64, f64); 2] {
    let mut t = Tester::mount(fixture);
    let leaf = boxes_under_fixture(&mut t)
        .pop()
        .expect("the view holds a leaf box");
    let size = leaf.size.expect("the leaf is laid out");
    let to_window = leaf.to_window.expect("the leaf is laid out");
    t.finish();
    [
        to_window.transform_point(0.0, 0.0),
        to_window.transform_point(size.width, size.height),
    ]
}

/// A case: its name, the mounted view, and where the leaf's two corners are painted.
type Case = (&'static str, Constrain, [(f64, f64); 2]);

fn assert_rows(rows: Vec<Case>) {
    let mut failures = Vec::new();
    for (case, fixture, expected) in rows {
        let actual = leaf_corners(fixture);
        let near = actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a.0 - e.0).abs() < 1e-4 && (a.1 - e.1).abs() < 1e-4);
        if !near {
            failures.push(format!("{case}: corners {actual:?}, expected {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `Align`, `Center` and `FractionallySizedBox`: the alignment and both factors.
#[test]
pub(crate) fn aligning_widgets_hand_their_options_to_the_render_object() {
    assert_rows(vec![
        // (100 − 40, 100 − 20)
        (
            "align bottom right",
            tight(Align::new(Alignment::BOTTOM_RIGHT).child(leaf())),
            [(60.0, 80.0), (100.0, 100.0)],
        ),
        // the box is 40·2 wide and the full 100 tall: ((80 − 40)/2, (100 − 20)/2)
        (
            "align width factor",
            loose(
                Align::new(Alignment::CENTER)
                    .width_factor(2.0)
                    .child(leaf()),
            ),
            [(20.0, 40.0), (60.0, 60.0)],
        ),
        // 100 wide, 20·2 tall: ((100 − 40)/2, (40 − 20)/2)
        (
            "align height factor",
            loose(
                Align::new(Alignment::CENTER)
                    .height_factor(2.0)
                    .child(leaf()),
            ),
            [(30.0, 10.0), (70.0, 30.0)],
        ),
        (
            "center",
            tight(Center::new().child(leaf())),
            [(30.0, 40.0), (70.0, 60.0)],
        ),
        (
            "center width factor",
            loose(Center::new().width_factor(2.0).child(leaf())),
            [(20.0, 40.0), (60.0, 60.0)],
        ),
        (
            "center height factor",
            loose(Center::new().height_factor(2.0).child(leaf())),
            [(30.0, 10.0), (70.0, 30.0)],
        ),
        // the leaf is held to (100·0.5, 100·0.25), centred
        (
            "fractionally sized, both factors",
            tight(
                FractionallySizedBox::new()
                    .width_factor(0.5)
                    .height_factor(0.25)
                    .child(leaf()),
            ),
            [(25.0, 37.5), (75.0, 62.5)],
        ),
        (
            "fractionally sized, top left",
            tight(
                FractionallySizedBox::new()
                    .width_factor(0.5)
                    .height_factor(0.25)
                    .alignment(Alignment::TOP_LEFT)
                    .child(leaf()),
            ),
            [(0.0, 0.0), (50.0, 25.0)],
        ),
    ]);
}

/// `FittedBox`, `RotatedBox` and `UnconstrainedBox`: the fit, the alignment, the
/// turns and the constrained axis.
#[test]
pub(crate) fn transforming_widgets_hand_their_options_to_the_render_object() {
    assert_rows(vec![
        // contain: 40×20 scaled ×2.5 to 100×50, centred at y 25
        (
            "fitted box contain",
            tight(FittedBox::new().fit(BoxFit::Contain).child(leaf())),
            [(0.0, 25.0), (100.0, 75.0)],
        ),
        (
            "fitted box fill",
            tight(FittedBox::new().fit(BoxFit::Fill).child(leaf())),
            [(0.0, 0.0), (100.0, 100.0)],
        ),
        // unscaled, centred
        (
            "fitted box none",
            tight(FittedBox::new().fit(BoxFit::None).child(leaf())),
            [(30.0, 40.0), (70.0, 60.0)],
        ),
        (
            "fitted box contain, top left",
            tight(
                FittedBox::new()
                    .fit(BoxFit::Contain)
                    .alignment(Alignment::TOP_LEFT)
                    .child(leaf()),
            ),
            [(0.0, 0.0), (100.0, 50.0)],
        ),
        // a quarter turn: the box is 20×40 and the leaf's top-left is its top-right
        (
            "rotated box, one turn",
            loose(RotatedBox::new(1).child(leaf())),
            [(20.0, 0.0), (0.0, 40.0)],
        ),
        (
            "rotated box, two turns",
            loose(RotatedBox::new(2).child(leaf())),
            [(40.0, 20.0), (0.0, 0.0)],
        ),
        // a 150×30 leaf keeps its size and overflows, centred
        (
            "unconstrained box",
            tight(UnconstrainedBox::new().child(SizedBox::new(150.0, 30.0))),
            [(-25.0, 35.0), (125.0, 65.0)],
        ),
        // the width keeps the tight 100
        (
            "unconstrained box, horizontal axis kept",
            tight(
                UnconstrainedBox::new()
                    .constrained_axis(Axis::Horizontal)
                    .child(SizedBox::new(150.0, 30.0)),
            ),
            [(0.0, 35.0), (100.0, 65.0)],
        ),
        (
            "unconstrained box, top left",
            tight(
                UnconstrainedBox::new()
                    .alignment(Alignment::TOP_LEFT)
                    .child(SizedBox::new(150.0, 30.0)),
            ),
            [(0.0, 0.0), (150.0, 30.0)],
        ),
    ]);
}

/// `ConstrainedBox`, `LimitedBox`, `AspectRatio` and `Padding`: the constraints,
/// the limits, the ratio and each edge.
#[test]
pub(crate) fn sizing_widgets_hand_their_options_to_the_render_object() {
    let unbounded = |view| {
        Constrain::new(BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY)).child(view)
    };
    assert_rows(vec![
        (
            "constrained box",
            loose(
                ConstrainedBox::new(BoxConstraints::new(0.0, 60.0, 0.0, 40.0))
                    .child(SizedBox::new(100.0, 100.0)),
            ),
            [(0.0, 0.0), (60.0, 40.0)],
        ),
        // unbounded: the limits cap a 300×300 leaf
        (
            "limited box",
            unbounded(LimitedBox::new(50.0, 60.0).child(SizedBox::new(300.0, 300.0))),
            [(0.0, 0.0), (50.0, 60.0)],
        ),
        // 100 wide, 100/2 tall
        (
            "aspect ratio",
            loose(AspectRatio::new(2.0).child(leaf())),
            [(0.0, 0.0), (100.0, 50.0)],
        ),
        // left 4, top 1
        (
            "padding only",
            loose(Padding::only(4.0, 1.0, 2.0, 3.0).child(leaf())),
            [(4.0, 1.0), (44.0, 21.0)],
        ),
        // horizontal 10, vertical 5
        (
            "padding symmetric",
            loose(Padding::symmetric(10.0, 5.0).child(leaf())),
            [(10.0, 5.0), (50.0, 25.0)],
        ),
        (
            "padding edge insets",
            loose(Padding::new(EdgeInsets::only_right(7.0)).child(leaf())),
            [(0.0, 0.0), (40.0, 20.0)],
        ),
    ]);
}

/// `Transform` and `FractionalTranslation`: the matrix, its alignment and origin,
/// and whether hit tests follow the paint.
#[test]
pub(crate) fn painting_transforms_hand_their_options_to_the_render_object() {
    assert_rows(vec![
        (
            "translate",
            loose(Transform::translate(30.0, 10.0).child(leaf())),
            [(30.0, 10.0), (70.0, 30.0)],
        ),
        (
            "scale about the top left",
            loose(
                Transform::scale(2.0, 2.0)
                    .alignment(Alignment::TOP_LEFT)
                    .child(leaf()),
            ),
            [(0.0, 0.0), (80.0, 40.0)],
        ),
        // about the centre (20, 10): x' = 2x − 20, y' = 2y − 10
        (
            "scale about the centre",
            loose(
                Transform::scale(2.0, 2.0)
                    .alignment(Alignment::CENTER)
                    .child(leaf()),
            ),
            [(-20.0, -10.0), (60.0, 30.0)],
        ),
        // the origin adds to the alignment (centre by default, as Flutter's
        // `Transform`): the pivot is (40, 20) + (20, 10), so x' = 2x − 60, y' = 2y − 30
        (
            "scale about an origin",
            loose(
                Transform::scale(2.0, 2.0)
                    .origin(Offset::new(40.0, 20.0))
                    .child(leaf()),
            ),
            [(-60.0, -30.0), (20.0, 10.0)],
        ),
        // (40·0.5, 20·0.25)
        (
            "fractional translation",
            loose(FractionalTranslation::new(0.5, 0.25).child(leaf())),
            [(20.0, 5.0), (60.0, 25.0)],
        ),
    ]);

    for transform_hit_tests in [false, true] {
        let mut t = Tester::mount(loose(
            Transform::translate(30.0, 10.0)
                .transform_hit_tests(transform_hit_tests)
                .child(leaf()),
        ));
        let read = t
            .frame()
            .read_all::<Mounted<RenderTransform>, bool>(|node| {
                node.configuration().transform_hit_tests()
            });
        assert_eq!(
            read.into_iter()
                .map(|(_, value)| value)
                .collect::<Vec<bool>>(),
            [transform_hit_tests],
            "Transform::transform_hit_tests reaches the render object"
        );
        t.finish();

        let mut t = Tester::mount(loose(
            FractionalTranslation::new(0.5, 0.25)
                .transform_hit_tests(transform_hit_tests)
                .child(leaf()),
        ));
        let read = t
            .frame()
            .read_all::<Mounted<RenderFractionalTranslation>, bool>(|shown| {
                shown.configuration().transform_hit_tests()
            });
        assert_eq!(
            read.into_iter()
                .map(|(_, value)| value)
                .collect::<Vec<bool>>(),
            [transform_hit_tests],
            "FractionalTranslation::transform_hit_tests reaches the render object"
        );
        t.finish();
    }
}
