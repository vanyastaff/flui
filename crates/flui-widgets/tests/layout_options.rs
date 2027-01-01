//! Wiring of the box layout widgets with no suite of their own (`ListBody`, `Flow`,
//! `IntrinsicWidth`, `SizedOverflowBox`, `OverflowBox`, `Baseline` and
//! `CustomSingleChildLayout`): each option a widget takes reaches its render object and
//! places the leaves where that render object's rule puts them. The rules themselves are
//! pinned by the render objects' tables in `flui-objects`
//! (`tests/harness/layout_geometry.rs`); a row here sets one option to a value that
//! differs from its default and reads where the leaves land.

use std::any::Any;

use crate::common::boxes_under_fixture;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Matrix4, Offset, Size};
use flui_objects::{OverflowBoxFit, RenderBaseline, RenderFlow};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::typography::TextBaseline;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{FlowDelegate, FlowPaintingContext, SingleChildLayoutDelegate};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::ViewExt;
use flui_widgets::{
    Baseline, CustomSingleChildLayout, Directionality, Flow, IntrinsicWidth, ListBody, OverflowBox,
    SizedBox, SizedOverflowBox,
};

/// Each leaf's window rectangle `(x, y, width, height)`, in tree order, through every
/// layout offset and paint transform above it.
fn leaf_rects(fixture: Constrain) -> Vec<(f64, f64, f64, f64)> {
    let mut t = Tester::mount(fixture);
    let rects: Vec<(f64, f64, f64, f64)> = boxes_under_fixture(&mut t)
        .into_iter()
        .map(|leaf| {
            let size = leaf.size.expect("the leaf is laid out");
            let to_window = leaf.to_window.expect("the leaf is laid out");
            let (x0, y0) = to_window.transform_point(0.0, 0.0);
            let (x1, y1) = to_window.transform_point(size.width, size.height);
            (x0, y0, x1 - x0, y1 - y0)
        })
        .collect();
    t.finish();
    rects
}

/// A case: its name, the mounted view, and each leaf's window rectangle.
type Case = (&'static str, Constrain, Vec<(f64, f64, f64, f64)>);

fn assert_rows(rows: Vec<Case>) {
    let mut failures = Vec::new();
    for (case, fixture, expected) in rows {
        let actual = leaf_rects(fixture);
        let near = actual.len() == expected.len()
            && actual.iter().zip(&expected).all(|(a, e)| {
                (a.0 - e.0).abs() < 1e-4
                    && (a.1 - e.1).abs() < 1e-4
                    && (a.2 - e.2).abs() < 1e-4
                    && (a.3 - e.3).abs() < 1e-4
            });
        if !near {
            failures.push(format!("{case}: leaves {actual:?}, expected {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn tight(view: impl flui_view::IntoView) -> Constrain {
    Constrain::tight(Size::new(100.0, 100.0)).child(view)
}

fn loose(view: impl flui_view::IntoView) -> Constrain {
    Constrain::loose(Size::new(100.0, 100.0)).child(view)
}

/// `ListBody`'s main axis and `reverse` reach its flex: two
/// leaves 20 and 10 long stack from the top, from the bottom of their 30, from the left,
/// or from the right of their 70; right-to-left text turns the last two around.
#[test]
pub(crate) fn list_body_options_reach_its_flex() {
    let leaves = || {
        vec![
            SizedBox::new(40.0, 20.0).boxed(),
            SizedBox::new(30.0, 10.0).boxed(),
        ]
    };
    let vertical =
        |view| Constrain::new(BoxConstraints::new(0.0, 100.0, 0.0, f64::INFINITY)).child(view);
    let horizontal =
        |view| Constrain::new(BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0)).child(view);
    let horizontal_rtl = |view| {
        Constrain::new(BoxConstraints::new(0.0, f64::INFINITY, 0.0, 100.0))
            .child(Directionality::new(TextDirection::Rtl, view))
    };
    assert_rows(vec![
        (
            "vertical",
            vertical(ListBody::new(leaves())),
            vec![(0.0, 0.0, 100.0, 20.0), (0.0, 20.0, 100.0, 10.0)],
        ),
        // 30 − 20, 30 − 30
        (
            "vertical reversed",
            vertical(ListBody::new(leaves()).reverse(true)),
            vec![(0.0, 10.0, 100.0, 20.0), (0.0, 0.0, 100.0, 10.0)],
        ),
        (
            "horizontal",
            horizontal(ListBody::new(leaves()).main_axis(Axis::Horizontal)),
            vec![(0.0, 0.0, 40.0, 100.0), (40.0, 0.0, 30.0, 100.0)],
        ),
        // 70 − 40, 70 − 70
        (
            "horizontal reversed",
            horizontal(
                ListBody::new(leaves())
                    .main_axis(Axis::Horizontal)
                    .reverse(true),
            ),
            vec![(30.0, 0.0, 40.0, 100.0), (0.0, 0.0, 30.0, 100.0)],
        ),
        (
            "horizontal in right-to-left text",
            horizontal_rtl(ListBody::new(leaves()).main_axis(Axis::Horizontal)),
            vec![(30.0, 0.0, 40.0, 100.0), (0.0, 0.0, 30.0, 100.0)],
        ),
        (
            "horizontal reversed in right-to-left text",
            horizontal_rtl(
                ListBody::new(leaves())
                    .main_axis(Axis::Horizontal)
                    .reverse(true),
            ),
            vec![(0.0, 0.0, 40.0, 100.0), (40.0, 0.0, 30.0, 100.0)],
        ),
    ]);
}

/// Sizes the flow 60×30, holds each child to 10×10 and paints child `i` at `(20·i, 5)`.
#[derive(Debug)]
struct SpacedFlow;

impl FlowDelegate for SpacedFlow {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        Size::new(60.0, 30.0)
    }

    fn constraints_for_child(&self, _index: usize, _constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::tight(Size::new(10.0, 10.0))
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for index in 0..context.child_count() {
            let x = 20.0 * f64::from(u32::try_from(index).expect("a small child index"));
            context.paint_child(index, Matrix4::translation(x, 5.0, 0.0));
        }
    }

    fn should_relayout(&self, old_delegate: &dyn FlowDelegate) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>().is_none()
    }

    fn should_repaint(&self, old_delegate: &dyn FlowDelegate) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>().is_none()
    }
}

/// `Flow`'s delegate and clip behavior reach the `RenderFlow`: the leaves take the
/// delegate's constraints and land where it paints them, and the render object clips as
/// the widget says.
#[test]
pub(crate) fn flow_options_reach_the_render_flow() {
    let flow = || {
        Flow::new(
            SpacedFlow,
            vec![
                SizedBox::new(40.0, 40.0).boxed(),
                SizedBox::new(40.0, 40.0).boxed(),
            ],
        )
    };
    assert_rows(vec![(
        "delegate",
        loose(flow()),
        vec![(0.0, 5.0, 10.0, 10.0), (20.0, 5.0, 10.0, 10.0)],
    )]);
    let mut failures = Vec::new();
    for clip in [Clip::None, Clip::HardEdge, Clip::AntiAlias] {
        let mut t = Tester::mount(loose(flow().clip_behavior(clip)));
        let read: Vec<Clip> = t
            .frame()
            .read_all::<RenderFlow, Clip>(RenderFlow::clip_behavior)
            .into_iter()
            .map(|(_, clip)| clip)
            .collect();
        if read != [clip] {
            failures.push(format!("clip {clip:?}: the render flow has {read:?}"));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `IntrinsicWidth`'s steps reach the `RenderIntrinsicWidth`: a 45×25 leaf is held to
/// whole steps of its intrinsic size, `ceil(x / step) · step`.
#[test]
pub(crate) fn intrinsic_width_steps_reach_the_render_object() {
    let leaf = || SizedBox::new(45.0, 25.0);
    assert_rows(vec![
        (
            "no steps",
            loose(IntrinsicWidth::new().child(leaf())),
            vec![(0.0, 0.0, 45.0, 25.0)],
        ),
        (
            "step width 20",
            loose(IntrinsicWidth::new().step_width(20.0).child(leaf())),
            vec![(0.0, 0.0, 60.0, 25.0)],
        ),
        (
            "step height 10",
            loose(IntrinsicWidth::new().step_height(10.0).child(leaf())),
            vec![(0.0, 0.0, 45.0, 30.0)],
        ),
    ]);
}

/// `SizedOverflowBox`'s requested size and alignment reach the render object: the box
/// claims the size and the 80×20 leaf, laid out under the parent's loose 100, sits at
/// `alignment.alongOffset(size − leaf)`.
#[test]
pub(crate) fn sized_overflow_box_options_reach_the_render_object() {
    let leaf = || SizedBox::new(80.0, 20.0);
    assert_rows(vec![
        // centred in 40×40: ((40 − 80)/2, (40 − 20)/2)
        (
            "requested 40×40",
            loose(SizedOverflowBox::new(Size::new(40.0, 40.0)).child(leaf())),
            vec![(-20.0, 10.0, 80.0, 20.0)],
        ),
        // bottom right of 40×40: (40 − 80, 40 − 20)
        (
            "bottom right",
            loose(
                SizedOverflowBox::new(Size::new(40.0, 40.0))
                    .alignment(Alignment::BOTTOM_RIGHT)
                    .child(leaf()),
            ),
            vec![(-40.0, 20.0, 80.0, 20.0)],
        ),
    ]);
}

/// `OverflowBox`'s bounds, fit and alignment reach the `RenderConstrainedOverflowBox`: a
/// 150×30 leaf under the parent's loose 100 keeps its width once the maximum width is
/// 200, and the box takes the parent's maximum or defers to the leaf.
#[test]
pub(crate) fn overflow_box_options_reach_the_render_object() {
    let leaf = || SizedBox::new(150.0, 30.0);
    assert_rows(vec![
        // the leaf is held to the parent's 100; centred down: (100 − 30)/2
        (
            "defaults",
            loose(OverflowBox::new().child(leaf())),
            vec![(0.0, 35.0, 100.0, 30.0)],
        ),
        // free (100 − 150, 100 − 30), centred
        (
            "max width",
            loose(OverflowBox::new().max_width(200.0).child(leaf())),
            vec![(-25.0, 35.0, 150.0, 30.0)],
        ),
        (
            "max width, top left",
            loose(
                OverflowBox::new()
                    .max_width(200.0)
                    .alignment(Alignment::TOP_LEFT)
                    .child(leaf()),
            ),
            vec![(0.0, 0.0, 150.0, 30.0)],
        ),
        // the box is constrain(150, 30) = (100, 30): free (−50, 0)
        (
            "defer to child",
            loose(
                OverflowBox::new()
                    .max_width(200.0)
                    .fit(OverflowBoxFit::DeferToChild)
                    .child(leaf()),
            ),
            vec![(-25.0, 0.0, 150.0, 30.0)],
        ),
        // the leaf grows to the minimum width 120: free (−20, 70)
        (
            "min width",
            loose(
                OverflowBox::new()
                    .min_width(120.0)
                    .max_width(200.0)
                    .child(SizedBox::new(10.0, 30.0)),
            ),
            vec![(-10.0, 35.0, 120.0, 30.0)],
        ),
        // the leaf grows to the minimum height 60: (100 − 60)/2
        (
            "min height",
            loose(OverflowBox::new().min_height(60.0).child(leaf())),
            vec![(0.0, 20.0, 100.0, 60.0)],
        ),
        // the leaf is held to 10 tall: (100 − 10)/2
        (
            "max height",
            loose(OverflowBox::new().max_height(10.0).child(leaf())),
            vec![(0.0, 45.0, 100.0, 10.0)],
        ),
    ]);
}

/// `Baseline`'s distance and baseline kind reach the `RenderBaseline`. A 40×20 leaf has
/// no baseline of either kind, so its height stands for one and it moves to
/// `distance − 20`; the kind cannot move it, so it is read off the render object.
#[test]
pub(crate) fn baseline_options_reach_the_render_baseline() {
    let leaf = || SizedBox::new(40.0, 20.0);
    assert_rows(vec![
        (
            "alphabetic at 50",
            loose(Baseline::new(50.0, TextBaseline::Alphabetic).child(leaf())),
            vec![(0.0, 30.0, 40.0, 20.0)],
        ),
        (
            "ideographic at 35",
            loose(Baseline::new(35.0, TextBaseline::Ideographic).child(leaf())),
            vec![(0.0, 15.0, 40.0, 20.0)],
        ),
    ]);
    let mut failures = Vec::new();
    for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
        let mut t = Tester::mount(loose(Baseline::new(50.0, kind).child(leaf())));
        let read: Vec<TextBaseline> = t
            .frame()
            .read_all::<Mounted<RenderBaseline>, TextBaseline>(|shown| {
                shown.configuration().baseline()
            })
            .into_iter()
            .map(|(_, kind)| kind)
            .collect();
        if read != [kind] {
            failures.push(format!("kind {kind:?}: the render baseline has {read:?}"));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Asks for 80×60, holds the child to 20×10 and puts it at the bottom right.
#[derive(Debug)]
struct BottomRightDelegate;

impl SingleChildLayoutDelegate for BottomRightDelegate {
    fn size(&self, _constraints: BoxConstraints) -> Size {
        Size::new(80.0, 60.0)
    }

    fn constraints_for_child(&self, _constraints: BoxConstraints) -> BoxConstraints {
        BoxConstraints::tight(Size::new(20.0, 10.0))
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        Offset::new(
            size.width - child_size.width,
            size.height - child_size.height,
        )
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>().is_none()
    }
}

/// `CustomSingleChildLayout`'s delegate reaches the render object: the leaf takes its
/// constraints and lands at `(80 − 20, 60 − 10)`.
#[test]
pub(crate) fn custom_single_child_layout_delegate_reaches_the_render_object() {
    assert_rows(vec![(
        "delegate",
        tight(flui_widgets::Align::new(Alignment::TOP_LEFT).child(
            CustomSingleChildLayout::new(BottomRightDelegate).child(SizedBox::new(5.0, 5.0)),
        )),
        vec![(60.0, 50.0, 20.0, 10.0)],
    )]);
}
